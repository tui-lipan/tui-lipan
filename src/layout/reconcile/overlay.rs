use super::element::{ElementReconcile, reconcile_element};
use super::state::{OverlayState, ReconcileCtx};
use crate::core::component::FocusContext;
use crate::core::element::Element;
use crate::core::node::{NodeId, NodeKind, NodeTree, OverlayAnimationSource, OverlayRoot};
use crate::layout::axis::{Axis, requested_main_axis};
use crate::layout::measure::min_size_within;
use crate::overlay::{
    DismissPolicy, OverlayEntry, OverlayLayer, OverlayPlacement, Portal, ToastPlacement,
};
use crate::style::{LayoutConstraints, Length, Padding, Rect};
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

/// The overlay's own caps, resolved against the screen. The content's caps are left to measuring,
/// which resolves them against the same screen.
fn resolved_overlay_measure_max(
    overlay_constraints: Option<&LayoutConstraints>,
    bounds: Rect,
) -> (Option<u16>, Option<u16>) {
    let cap = |max: Option<Length>, available: u16| max.and_then(|l| l.resolve_as_max(available));
    (
        cap(overlay_constraints.and_then(|c| c.max_w), bounds.w),
        cap(overlay_constraints.and_then(|c| c.max_h), bounds.h),
    )
}

fn resolve_overlay_size(
    content: &Element,
    bounds: Rect,
    overlay_constraints: Option<&LayoutConstraints>,
) -> (u16, u16) {
    // In bounded overlay contexts (e.g. modal max_height), measure against the
    // effective max bounds so Auto children size within the real available area
    // instead of growing unconstrained and being clipped afterward.
    let (measure_max_w, measure_max_h) = resolved_overlay_measure_max(overlay_constraints, bounds);
    let (measured_w, _) =
        min_size_within(content, measure_max_w, measure_max_h, bounds.w, bounds.h);
    let requested_w = requested_main_axis(content, Axis::Horizontal, None);
    let requested_h = requested_main_axis(content, Axis::Vertical, None);

    let constraints = content.layout_constraints();

    // Resolve and clamp the final width first. A fixed/percent-width overlay whose
    // requested width exceeds the viewport is clamped down to `bounds.w`, so the
    // width the content actually renders at is only known after clamping.
    let mut width = requested_w.resolve(bounds.w, measured_w);
    width = constraints.clamp_width(width, bounds.w).min(bounds.w);
    if let Some(overlay_constraints) = overlay_constraints {
        width = overlay_constraints
            .clamp_width(width, bounds.w)
            .min(bounds.w);
    }

    // Measure height against the final width, not the requested one. Content whose
    // height depends on its wrap width (a `Flow`, wrapped `Text`) grows taller as it
    // narrows; measuring it at the pre-clamp width would under-count rows and the
    // overlay would clip its own content instead of growing to fit.
    let height_measure_max_w = Some(measure_max_w.map_or(width, |max_w| max_w.min(width)));
    let (_, measured_h) = min_size_within(
        content,
        height_measure_max_w,
        measure_max_h,
        bounds.w,
        bounds.h,
    );

    let mut height = requested_h.resolve(bounds.h, measured_h);
    height = constraints.clamp_height(height, bounds.h).min(bounds.h);
    if let Some(overlay_constraints) = overlay_constraints {
        height = overlay_constraints
            .clamp_height(height, bounds.h)
            .min(bounds.h);
    }

    (width, height)
}

pub(crate) fn resolve_center_rect(
    content: &Element,
    bounds: Rect,
    overlay_constraints: Option<&LayoutConstraints>,
) -> Rect {
    let (width, height) = resolve_overlay_size(content, bounds, overlay_constraints);
    let x = bounds
        .x
        .saturating_add((bounds.w.saturating_sub(width) / 2) as i16);
    let y = bounds
        .y
        .saturating_add((bounds.h.saturating_sub(height) / 2) as i16);
    Rect {
        x,
        y,
        w: width,
        h: height,
    }
}

pub(crate) fn resolve_stacked_rect(
    content: &Element,
    bounds: Rect,
    placement: ToastPlacement,
    margin: Padding,
    offset: u16,
    overlay_constraints: Option<&LayoutConstraints>,
) -> Rect {
    let (width, height) = resolve_overlay_size(content, bounds, overlay_constraints);

    let base_x = match placement {
        ToastPlacement::TopStart | ToastPlacement::BottomStart => {
            bounds.x.saturating_add(margin.left as i16)
        }
        ToastPlacement::TopCenter | ToastPlacement::BottomCenter => bounds
            .x
            .saturating_add((bounds.w.saturating_sub(width) / 2) as i16),
        ToastPlacement::TopEnd | ToastPlacement::BottomEnd => bounds
            .x
            .saturating_add(bounds.w.saturating_sub(width).saturating_sub(margin.right) as i16),
    };

    let base_y = match placement {
        ToastPlacement::TopStart | ToastPlacement::TopCenter | ToastPlacement::TopEnd => bounds
            .y
            .saturating_add(margin.top.saturating_add(offset) as i16),
        ToastPlacement::BottomStart | ToastPlacement::BottomCenter | ToastPlacement::BottomEnd => {
            bounds.y.saturating_add(
                bounds
                    .h
                    .saturating_sub(height)
                    .saturating_sub(margin.bottom.saturating_add(offset)) as i16,
            )
        }
    };

    Rect {
        x: base_x,
        y: base_y,
        w: width,
        h: height,
    }
}

pub(crate) fn reconcile_portal(
    tree: &mut NodeTree,
    epoch: u32,
    id: NodeId,
    portal: &Portal,
    constraints: &LayoutConstraints,
    focus: Option<&FocusContext>,
    overlay_state: &mut OverlayState,
) -> NodeId {
    let recipe = portal.animation.as_ref().filter(|_| tree.motion.full());
    let old_children = {
        let node = tree.node_mut(id);
        let animation = match (&node.kind, recipe) {
            (NodeKind::Portal(existing), Some(recipe)) => {
                let mut state = existing.animation.clone().unwrap_or_else(|| {
                    crate::animation::VisibilityAnimationState::new(recipe.clone())
                });
                state.reconcile(recipe);
                Some(state)
            }
            (_, Some(recipe)) => Some(crate::animation::VisibilityAnimationState::new(
                recipe.clone(),
            )),
            (_, None) => None,
        };
        node.rect = Rect::default();
        node.kind = NodeKind::Portal(crate::overlay::PortalNode {
            content: Box::new(NodeId::INVALID),
            presentation: portal.into(),
            animation,
        });
        std::mem::take(&mut node.children)
    };

    let reuse_child = old_children.first().copied();
    let reserve_height = match &portal.placement {
        OverlayPlacement::Center { reserve_height } => *reserve_height,
        OverlayPlacement::Stacked { .. } => None,
    };
    let mut content_rect = match &portal.placement {
        OverlayPlacement::Center { .. } => resolve_center_rect(
            portal.content.as_ref(),
            overlay_state.bounds,
            Some(constraints),
        ),
        OverlayPlacement::Stacked {
            placement, margin, ..
        } => resolve_stacked_rect(
            portal.content.as_ref(),
            overlay_state.bounds,
            *placement,
            *margin,
            0,
            Some(constraints),
        ),
    };
    let bounds = overlay_state.bounds;
    content_rect.w = constraints
        .clamp_width(content_rect.w, bounds.w)
        .min(bounds.w);
    content_rect.h = constraints
        .clamp_height(content_rect.h, bounds.h)
        .min(bounds.h);
    // Re-center after clamping so the modal stays centered when capped.
    content_rect.x = bounds
        .x
        .saturating_add((bounds.w.saturating_sub(content_rect.w) / 2) as i16);
    // When `reserve_height` is set, center as if the content occupied that full height, then
    // top-align the content within the reserved band. This keeps the top edge fixed as the
    // content grows and shrinks, instead of the whole overlay drifting toward the vertical
    // center. The band positions only: content taller than it keeps the same top edge and
    // extends past the band's bottom, bounded by `max_height` (already clamped above).
    let reserved_h = reserve_height
        .and_then(|l| l.resolve_as_max(bounds.h))
        .map(|band| band.min(bounds.h))
        .unwrap_or(content_rect.h);
    content_rect.y = bounds
        .y
        .saturating_add((bounds.h.saturating_sub(reserved_h) / 2) as i16);

    let prev_constraint_avail = overlay_state.constraint_avail.replace((bounds.w, bounds.h));
    let prev_local_host_bounds = overlay_state.reset_local_host_bounds();
    let content_id = reconcile_element(
        &mut ReconcileCtx {
            tree,
            epoch,
            focus,
            overlay_state,
        },
        ElementReconcile {
            reuse: reuse_child,
            parent: Some(id),
            el: portal.content.as_ref(),
            rect: content_rect,
        },
    );
    overlay_state.local_host_bounds = prev_local_host_bounds;
    overlay_state.constraint_avail = prev_constraint_avail;

    let node = tree.node_mut(id);
    node.children = vec![content_id];
    if let NodeKind::Portal(portal_node) = &mut node.kind {
        *portal_node.content = content_id;
    }

    tree.note_kind_set(id);

    id
}

pub(crate) fn reconcile_overlay_entries(ctx: &mut ReconcileCtx<'_>, overlays: &[OverlayEntry]) {
    let ReconcileCtx {
        tree,
        epoch,
        focus,
        overlay_state,
    } = ctx;
    let epoch = *epoch;
    let focus = *focus;
    if overlays.is_empty() || !overlay_state.allow_root_overlays {
        return;
    }

    let mut stacked_offsets: HashMap<ToastPlacement, u16> = HashMap::new();
    let mut stacked_entries: Vec<&OverlayEntry> = overlays
        .iter()
        .filter(|entry| matches!(entry.placement, OverlayPlacement::Stacked { .. }))
        .collect();
    stacked_entries.sort_by_key(|entry| Reverse(entry.order));

    let mut offset_by_id = HashMap::new();
    for entry in stacked_entries {
        let OverlayPlacement::Stacked { placement, gap, .. } = entry.placement else {
            continue;
        };
        let offset = stacked_offsets.entry(placement).or_insert(0);
        offset_by_id.insert(entry.id, *offset);
        let (_, height) = resolve_overlay_size(&entry.content, overlay_state.bounds, None);
        *offset = offset.saturating_add(height).saturating_add(gap);
    }

    for entry in overlays {
        let rect = match entry.placement {
            OverlayPlacement::Center { .. } => {
                resolve_center_rect(&entry.content, overlay_state.bounds, None)
            }
            OverlayPlacement::Stacked {
                placement, margin, ..
            } => {
                let offset = offset_by_id.get(&entry.id).copied().unwrap_or(0);
                resolve_stacked_rect(
                    &entry.content,
                    overlay_state.bounds,
                    placement,
                    margin,
                    offset,
                    None,
                )
            }
        };

        let reuse = overlay_state
            .previous_entry_roots
            .iter()
            .find(|(overlay_id, _)| *overlay_id == entry.id)
            .map(|&(_, root)| root);
        crate::widgets::internal::prepare_visibility_reflow(tree, &entry.content, reuse);
        overlay_state.sized_root = true;
        let overlay_bounds = overlay_state.bounds;
        let prev_constraint_avail = overlay_state
            .constraint_avail
            .replace((overlay_bounds.w, overlay_bounds.h));
        let prev_local_host_bounds = overlay_state.reset_local_host_bounds();
        let id = reconcile_element(
            &mut ReconcileCtx {
                tree,
                epoch,
                focus,
                overlay_state,
            },
            ElementReconcile {
                reuse,
                parent: None,
                el: &entry.content,
                rect,
            },
        );
        overlay_state.local_host_bounds = prev_local_host_bounds;
        overlay_state.constraint_avail = prev_constraint_avail;
        overlay_state.sized_root = false;

        let copy_text = if entry.pending_dismiss {
            None
        } else {
            entry.copy_text.clone()
        };
        let copy_zone =
            copy_text
                .as_ref()
                .zip(entry.copy_zone_right_padding)
                .map(|(_, right_padding)| {
                    crate::widgets::toast::copy_zone_with_right_padding(rect, right_padding)
                });

        overlay_state.roots.push(OverlayRoot {
            id,
            overlay_id: Some(entry.id),
            layer: entry.layer,
            order: entry.order,
            dismiss_policy: if entry.pending_dismiss {
                DismissPolicy::None
            } else {
                entry.dismiss_policy
            },
            on_dismiss: entry.on_dismiss.clone(),
            on_click: if entry.pending_dismiss {
                None
            } else {
                entry.on_click.clone()
            },
            backdrop: entry.backdrop,
            backdrop_spotlight: entry.backdrop_spotlight.clone(),
            chrome: entry.chrome,
            opacity: entry.opacity(),
            animation: tree.motion.full().then(|| {
                OverlayAnimationSource::Snapshot(entry.animation.clone(), entry.animation_context())
            }),
            captures_focus: if entry.pending_dismiss {
                false
            } else {
                entry.captures_focus
            },
            auto_focus: entry.auto_focus,
            captures_pointer: entry.captures_pointer,
            copy_text,
            copy_zone,
            copy_feedback_active: entry.copy_feedback_active(),
            required_viewport_bottom: 0,
        });
    }
}

pub(crate) fn collect_popover_overlay_roots(tree: &mut NodeTree, overlay_state: &mut OverlayState) {
    let popovers: Vec<_> = tree
        .iter()
        .filter(|node| matches!(node.kind, NodeKind::Popover(_)))
        .map(|node| node.id)
        .collect();
    let mut seen = HashSet::new();
    for id in popovers {
        if inside_drag_preview(tree, id) {
            continue;
        }
        collect_popover_overlay_root(tree, overlay_state, id, &mut seen);
    }
}

fn active_root_popover(
    node: &crate::core::node::Node,
) -> Option<crate::widgets::internal::PopoverNode> {
    let NodeKind::Popover(popover) = &node.kind else {
        return None;
    };
    if node.inert
        || node.portal_suppressed
        || (!popover.open
            && popover
                .animation
                .as_ref()
                .is_none_or(|state| state.exit_finished()))
        || popover.scope != crate::overlay::OverlayScope::RootPortal
    {
        return None;
    }
    Some(popover.clone())
}

fn collect_popover_overlay_root(
    tree: &mut NodeTree,
    overlay_state: &mut OverlayState,
    id: NodeId,
    seen: &mut HashSet<NodeId>,
) {
    let Some(popover_node) = active_root_popover(tree.node(id)) else {
        return;
    };
    let content_id = *popover_node.content;
    if !tree.is_valid(content_id) || !seen.insert(content_id) {
        return;
    }
    if !trigger_visible(tree, *popover_node.trigger, overlay_state.bounds) {
        suppress_portal_subtree(tree, content_id);
        return;
    }
    let order = overlay_state.next_order();
    overlay_state.roots.push(OverlayRoot {
        id: content_id,
        overlay_id: None,
        layer: OverlayLayer::Popover,
        order,
        dismiss_policy: if popover_node.open && popover_node.on_close.is_some() {
            if popover_node.close_on_escape {
                DismissPolicy::ClickOutsideOrEscape
            } else {
                DismissPolicy::ClickOutsidePassthroughEscape
            }
        } else {
            DismissPolicy::None
        },
        on_dismiss: popover_node
            .open
            .then(|| popover_node.on_close.clone())
            .flatten(),
        on_click: None,
        backdrop: None,
        backdrop_spotlight: Vec::new(),
        chrome: popover_node.chrome,
        opacity: 1.0,
        animation: popover_node
            .animation
            .as_ref()
            .map(|_| OverlayAnimationSource::Node(id)),
        captures_focus: popover_node.open && popover_node.capture_focus,
        auto_focus: popover_node.open && popover_node.auto_focus,
        captures_pointer: if popover_node.open && popover_node.capture_pointer {
            crate::overlay::PointerCapture::RectOnly
        } else {
            crate::overlay::PointerCapture::None
        },
        copy_text: None,
        copy_zone: None,
        copy_feedback_active: false,
        required_viewport_bottom: popover_node.desired_bottom,
    });
}

fn trigger_visible(tree: &NodeTree, trigger: NodeId, bounds: Rect) -> bool {
    let mut visible = tree.node(trigger).rect;
    let mut child = trigger;
    while let Some(parent) = tree.node(child).parent {
        let node = tree.node(parent);
        if crosses_root_portal_boundary(node, child) {
            break;
        }
        if let NodeKind::ScrollView(scroll) = &node.kind {
            visible = visible.intersection(&scroll.content_viewport_rect(node.rect));
            if visible.is_empty() {
                return false;
            }
        }
        child = parent;
    }
    !visible.intersection(&bounds).is_empty()
}

fn inside_drag_preview(tree: &NodeTree, mut id: NodeId) -> bool {
    loop {
        let Some(parent) = tree.node(id).parent else {
            return false;
        };
        if !tree.is_valid(parent) {
            return false;
        }
        if tree.node(parent).kind.drag_preview_child() == Some(id) {
            return true;
        }
        id = parent;
    }
}

fn crosses_root_portal_boundary(node: &crate::core::node::Node, child: NodeId) -> bool {
    node.kind.root_portal_content() == Some(child)
}

fn suppress_portal_subtree(tree: &mut NodeTree, id: NodeId) {
    let mut pending = vec![id];
    while let Some(id) = pending.pop() {
        let node = tree.node_mut(id);
        node.portal_suppressed = true;
        pending.extend(node.children.iter().copied());
    }
}

/// Publish live and retained portals in tree order, preserving their layering during exit.
pub(crate) fn collect_portal_overlay_roots(tree: &NodeTree, overlay_state: &mut OverlayState) {
    if !overlay_state.allow_root_overlays {
        return;
    }
    // Managed overlay entries are independent roots. Include their descendants too, so a
    // declarative modal nested in a managed overlay retains the same portal behavior.
    let mut pending: Vec<_> = overlay_state
        .roots
        .iter()
        .rev()
        .map(|root| root.id)
        .collect();
    pending.push(tree.root);
    let mut visited = HashSet::new();
    while let Some(id) = pending.pop() {
        if !tree.is_valid(id) || !visited.insert(id) || inside_drag_preview(tree, id) {
            continue;
        }
        let node = tree.node(id);
        pending.extend(
            node.children
                .iter()
                .rev()
                .copied()
                .filter(|child| node.kind.drag_preview_child() != Some(*child)),
        );
        let NodeKind::Portal(portal) = &node.kind else {
            continue;
        };
        let closing = portal
            .animation
            .as_ref()
            .is_some_and(|animation| animation.is_closing());
        if node.portal_suppressed || (node.inert && !closing) || !tree.is_valid(*portal.content) {
            continue;
        }
        let presentation = &portal.presentation;
        let order = overlay_state.next_order();
        overlay_state.roots.push(OverlayRoot {
            id: *portal.content,
            overlay_id: None,
            layer: presentation.layer,
            order,
            dismiss_policy: if closing {
                DismissPolicy::None
            } else {
                presentation.dismiss_policy
            },
            on_dismiss: if closing {
                None
            } else {
                presentation.on_close.clone()
            },
            on_click: None,
            backdrop: presentation.backdrop,
            backdrop_spotlight: presentation.backdrop_spotlight.clone(),
            chrome: presentation.chrome,
            opacity: 1.0,
            animation: portal
                .animation
                .as_ref()
                .map(|_| OverlayAnimationSource::Node(node.id)),
            captures_focus: !closing && presentation.captures_focus,
            auto_focus: !closing && presentation.auto_focus,
            captures_pointer: if closing {
                crate::overlay::PointerCapture::None
            } else {
                presentation.captures_pointer
            },
            copy_text: None,
            copy_zone: None,
            copy_feedback_active: false,
            required_viewport_bottom: 0,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::element::IntoElement;
    use crate::style::Length;
    use crate::style::Theme;
    use crate::widgets::{Animated, EffectScope, Flow, Frame, Text, ThemeProvider};

    /// Helper: create an element with a known minimum size by setting
    /// min_width / min_height constraints on a zero-content text node.
    fn sized_element(w: u16, h: u16) -> Element {
        Text::default()
            .min_width(Length::Px(w))
            .min_height(Length::Px(h))
    }

    #[test]
    fn center_rect_places_content_in_middle_of_bounds() {
        // Even-sized bounds: 80x24 container, 20x6 content → centered at (30, 9)
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        let content = sized_element(20, 6);
        let r = resolve_center_rect(&content, bounds, None);
        assert_eq!(r.w, 20);
        assert_eq!(r.h, 6);
        assert_eq!(r.x, 30); // (80 - 20) / 2
        assert_eq!(r.y, 9); // (24 - 6) / 2

        // Odd remainder: 81x25 container, 20x6 content → floors the offset
        let bounds_odd = Rect {
            x: 0,
            y: 0,
            w: 81,
            h: 25,
        };
        let r2 = resolve_center_rect(&content, bounds_odd, None);
        assert_eq!(r2.w, 20);
        assert_eq!(r2.h, 6);
        assert_eq!(r2.x, 30); // (81 - 20) / 2 = 30 (integer division)
        assert_eq!(r2.y, 9); // (25 - 6) / 2 = 9

        // Non-zero origin: bounds offset at (5, 3)
        let bounds_offset = Rect {
            x: 5,
            y: 3,
            w: 80,
            h: 24,
        };
        let r3 = resolve_center_rect(&content, bounds_offset, None);
        assert_eq!(r3.x, 35); // 5 + 30
        assert_eq!(r3.y, 12); // 3 + 9
    }

    #[test]
    fn stacked_rect_positions_by_placement() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        let content = sized_element(20, 3);

        // TopStart: 1 cell from left edge, 1+offset cells from top
        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::TopStart,
            Padding::BORDER,
            0,
            None,
        );
        assert_eq!(r.x, 1);
        assert_eq!(r.y, 1);
        assert_eq!(r.w, 20);
        assert_eq!(r.h, 3);

        // BottomEnd: right-aligned with 1-cell margin, bottom-aligned
        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::BottomEnd,
            Padding::BORDER,
            0,
            None,
        );
        // x = 0 + (80 - 20 - 1) = 59
        assert_eq!(r.x, 59);
        // y = 0 + (24 - 3 - 1) = 20
        assert_eq!(r.y, 20);

        // TopCenter: horizontally centered, top with 1-cell margin
        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::TopCenter,
            Padding::BORDER,
            0,
            None,
        );
        assert_eq!(r.x, 30); // (80 - 20) / 2
        assert_eq!(r.y, 1);

        // With offset=5: TopStart shifts down by 5 extra rows
        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::TopStart,
            Padding::BORDER,
            5,
            None,
        );
        assert_eq!(r.y, 6); // 1 + 5

        // BottomCenter with offset=4: shifts up from bottom
        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::BottomCenter,
            Padding::BORDER,
            4,
            None,
        );
        assert_eq!(r.x, 30);
        // y = 0 + (24 - 3 - (1+4)) = 16
        assert_eq!(r.y, 16);
    }

    #[test]
    fn stacked_rect_respects_configured_margin() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };
        let content = sized_element(20, 3);
        let margin = Padding::from((2, 4, 3, 5));

        let r = resolve_stacked_rect(&content, bounds, ToastPlacement::TopStart, margin, 0, None);
        assert_eq!(r.x, 5);
        assert_eq!(r.y, 2);

        let r = resolve_stacked_rect(&content, bounds, ToastPlacement::BottomEnd, margin, 0, None);
        assert_eq!(r.x, 56);
        assert_eq!(r.y, 18);

        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::BottomCenter,
            margin,
            4,
            None,
        );
        assert_eq!(r.x, 30);
        assert_eq!(r.y, 14);
    }

    #[test]
    fn content_larger_than_bounds_is_clamped() {
        // Content wants 100x50, but bounds are only 40x10
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let content = sized_element(100, 50);

        // Center: clamped to 40x10, placed at origin (no room to offset)
        let r = resolve_center_rect(&content, bounds, None);
        assert_eq!(r.w, 40);
        assert_eq!(r.h, 10);
        assert_eq!(r.x, 0);
        assert_eq!(r.y, 0);

        // Stacked TopStart: clamped size, positioned at 1-cell margin
        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::TopStart,
            Padding::BORDER,
            0,
            None,
        );
        assert_eq!(r.w, 40);
        assert_eq!(r.h, 10);
        assert_eq!(r.x, 1);
        assert_eq!(r.y, 1);
    }

    #[test]
    fn zero_size_bounds_produces_zero_rect() {
        let bounds = Rect {
            x: 5,
            y: 10,
            w: 0,
            h: 0,
        };
        let content = sized_element(20, 6);

        let r = resolve_center_rect(&content, bounds, None);
        assert_eq!(r.w, 0);
        assert_eq!(r.h, 0);
        // Position should be at the bounds origin (no space to center)
        assert_eq!(r.x, 5);
        assert_eq!(r.y, 10);

        let r = resolve_stacked_rect(
            &content,
            bounds,
            ToastPlacement::BottomEnd,
            Padding::BORDER,
            0,
            None,
        );
        assert_eq!(r.w, 0);
        assert_eq!(r.h, 0);
    }

    #[test]
    fn center_rect_respects_percent_length_requests() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 24,
        };

        let content: Element = Frame::new()
            .border(true)
            .padding(1)
            .width(Length::Percent(50))
            .height(Length::Percent(50))
            .child(Text::new("x"))
            .into();

        let rect = resolve_center_rect(&content, bounds, None);
        assert_eq!(rect.w, 40);
        assert_eq!(rect.h, 12);
        assert_eq!(rect.x, 20);
        assert_eq!(rect.y, 6);
    }

    #[test]
    fn center_rect_respects_overlay_max_height_during_measurement() {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };

        let content: Element = Frame::new()
            .border(false)
            .height(Length::Auto)
            .child(Text::new("a\nb\nc\nd\ne\nf"))
            .into();
        let overlay_constraints = LayoutConstraints::default().max_height(Length::Percent(50));

        let rect = resolve_center_rect(&content, bounds, Some(&overlay_constraints));
        assert_eq!(rect.h, 5);
    }

    #[test]
    fn center_rect_remeasures_wrapping_height_at_clamped_width() {
        // A fixed-width modal wider than the viewport is clamped down to `bounds.w`.
        // Its wrapping `Flow` footer fits on a single row at the requested width but
        // wraps to four rows once the width is clamped. The overlay height must be
        // measured against the clamped width so it grows to show every row, instead of
        // sizing itself for the unwrapped footer and clipping its own content.
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 40,
        };

        let footer = Flow::new()
            .gap(1)
            .row_gap(0)
            .child(sized_element(12, 1))
            .child(sized_element(12, 1))
            .child(sized_element(12, 1))
            .child(sized_element(12, 1));

        let content: Element = Frame::new()
            .border(true)
            .width(Length::Px(60))
            .height(Length::Auto)
            .child(footer)
            .into();

        let rect = resolve_center_rect(&content, bounds, None);

        // Width is clamped to the viewport.
        assert_eq!(rect.w, 20);
        // Inner width 18 fits one 12-wide chip per row → 4 footer rows plus the top and
        // bottom border = 6. Measuring at the requested 60-wide frame would report a
        // single footer row and size the overlay to 3, clipping the other three rows.
        assert_eq!(rect.h, 6);
    }

    /// A bordered frame capped at half the screen, holding four 8-wide chips that wrap two per
    /// row at the 18 inner columns of a 20-wide frame.
    fn half_screen_chips() -> Element {
        let content: Element = Frame::new()
            .border(true)
            .height(Length::Auto)
            .child(
                Flow::new()
                    .gap(1)
                    .row_gap(0)
                    .child(sized_element(8, 1))
                    .child(sized_element(8, 1))
                    .child(sized_element(8, 1))
                    .child(sized_element(8, 1)),
            )
            .into();
        content
            .min_width(Length::Px(0))
            .max_width(Length::Percent(50))
    }

    const FORTY_BY_TWENTY: Rect = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 20,
    };

    #[test]
    fn center_rect_keeps_a_percentage_frame_width_over_wider_content() {
        let content: Element = Frame::new()
            .width(Length::Percent(50))
            .child(sized_element(60, 1))
            .into();

        assert_eq!(resolve_center_rect(&content, FORTY_BY_TWENTY, None).w, 20);
    }

    #[test]
    fn center_rect_resolves_a_percentage_cap_once() {
        // The content's 50% cap resolves against the screen, giving 20. Measuring the content
        // within that 20 must not resolve its 50% again and squeeze it to 10.
        let rect = resolve_center_rect(&half_screen_chips(), FORTY_BY_TWENTY, None);

        assert_eq!(rect.w, 20);
        // Two rows of chips plus the border.
        assert_eq!(rect.h, 4);
    }

    #[test]
    fn center_rect_resolves_a_wrapped_percentage_cap_against_the_screen() {
        // A wrapper measures as its child, so the child's cap still resolves against the screen
        // rather than against the width the first pass settled on.
        let wrapped: [Element; 3] = [
            Animated::new(half_screen_chips()).into(),
            ThemeProvider::new(Theme::default())
                .child(half_screen_chips())
                .into(),
            EffectScope::new().child(half_screen_chips()).into(),
        ];
        for content in wrapped {
            let rect = resolve_center_rect(&content, FORTY_BY_TWENTY, None);

            assert_eq!((rect.w, rect.h), (20, 4));
        }
    }
}
