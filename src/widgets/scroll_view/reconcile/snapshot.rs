use std::collections::{HashMap, HashSet};

use crate::core::component::FocusContext;
use crate::core::element::{Element, ElementKind, Key};
use crate::core::node::{NodeId, NodeTree};
use crate::layout::reconcile::{ElementReconcile, OverlayState, ReconcileCtx, reconcile_element};
use crate::layout::stack::{ScrollContentLayout, ScrollRect, position_scroll_content_rects};
use crate::style::Rect;
use crate::widgets::containers::reconcile::stack_reuse_plan;
use crate::widgets::scroll_view::node::OffscreenDocSelection;
use crate::widgets::scroll_view::node::ScrollViewportSnapshot;
use crate::widgets::{
    ScrollChildExitDirection, ScrollChildVisibility, ScrollExitedChild, ScrollMetrics,
    ScrollViewportEvent, ScrollVisibleChild,
};

pub(crate) fn recompute_scroll_content_height_with_reconciled_roots(
    children: &[Element],
    content_layout: &mut ScrollContentLayout,
    visible_indices: &[usize],
    visible_rects: &[Rect],
    reconciled_ids: &[NodeId],
    tree: &NodeTree,
    props_gap: u16,
) -> bool {
    // The width and child order are already final. Patch only unclipped
    // heights that actually changed, reusing the existing rectangle buffer.
    let mut changed = false;
    for ((&idx, visible), &id) in visible_indices
        .iter()
        .zip(visible_rects)
        .zip(reconciled_ids)
    {
        if let Some(rect) = content_layout.rects.get_mut(idx)
            && visible.h >= rect.h
            && tree.is_valid(id)
            && rect.h != tree.node(id).rect.h
        {
            rect.h = tree.node(id).rect.h;
            changed = true;
        }
    }
    if changed {
        content_layout.content_height =
            position_scroll_content_rects(children, &mut content_layout.rects, props_gap);
    }
    changed
}

pub(crate) struct ScrollVisibleCollectCtx {
    pub virtualize: bool,
    pub inner: Rect,
    pub viewport_w: u16,
    pub top_indicator: bool,
    pub bottom_indicator: bool,
    pub effective_offset: usize,
    pub h_offset: usize,
    pub overscan_rows: u16,
}

pub(crate) fn collect_visible_scroll_children(
    children: &[Element],
    content_layout: &ScrollContentLayout,
    ctx: ScrollVisibleCollectCtx,
) -> (Vec<usize>, Vec<Rect>) {
    let ScrollVisibleCollectCtx {
        virtualize,
        inner,
        viewport_w,
        top_indicator,
        bottom_indicator,
        effective_offset,
        h_offset,
        overscan_rows,
    } = ctx;
    let mut visible_viewport = Rect {
        w: viewport_w,
        ..inner
    };
    if top_indicator {
        visible_viewport.y = visible_viewport.y.saturating_add(1);
        visible_viewport.h = visible_viewport.h.saturating_sub(1);
    }
    if bottom_indicator {
        visible_viewport.h = visible_viewport.h.saturating_sub(1);
    }

    let range_start = effective_offset;
    let range_end = range_start.saturating_add(usize::from(visible_viewport.h));
    let mount_start = range_start.saturating_sub(usize::from(overscan_rows));
    let mount_end = range_end.saturating_add(usize::from(overscan_rows));
    let mut visible_indices = Vec::new();
    let mut visible_rects = Vec::with_capacity(if virtualize {
        children.len().min(mount_end - mount_start)
    } else {
        children.len()
    });

    for (i, r) in content_layout.rects.iter().enumerate() {
        if r.w == 0 {
            continue;
        }
        // Keep collapsed drag sources mounted so their floating preview retains its NodeId.
        let mount = if r.h == 0 {
            children.get(i).is_some_and(contains_drag_source)
        } else {
            !virtualize || (r.y.saturating_add(usize::from(r.h)) > mount_start && r.y < mount_end)
        };
        if mount {
            visible_indices.push(i);

            let x = inner.x.saturating_add(r.x).saturating_sub(h_offset as i16);
            let y = screen_y(r.y, range_start, visible_viewport.y);

            visible_rects.push(Rect {
                x,
                y,
                w: r.w,
                h: r.h,
            });
        }
    }

    (visible_indices, visible_rects)
}

// Convert only after subtracting the logical offset. Retained children
// far outside the viewport stay offscreen instead of wrapping back into view.
fn screen_y(row: usize, offset: usize, origin: i16) -> i16 {
    (row as i64 - offset as i64 + i64::from(origin)).clamp(i64::from(i16::MIN), i64::from(i16::MAX))
        as i16
}

fn contains_drag_source(el: &Element) -> bool {
    matches!(el.kind, ElementKind::DragSource(_))
        || el.kind.children().into_iter().any(contains_drag_source)
}

fn same_scroll_child_identity(a: &ScrollVisibleChild, b: &ScrollVisibleChild) -> bool {
    match (a.key.as_ref(), b.key.as_ref()) {
        (Some(a_key), Some(b_key)) => a_key == b_key,
        (None, None) => a.index == b.index,
        _ => false,
    }
}

pub(crate) struct ScrollSnapshotBuildCtx {
    pub effective_offset: usize,
    pub visible_rows: usize,
    pub viewport_w: u16,
    pub content_height: usize,
    pub max_offset: usize,
    pub top_indicator: bool,
    pub bottom_indicator: bool,
    pub bottom_count: usize,
}

pub(crate) fn build_scroll_viewport_snapshot(
    children: &[Element],
    content_layout: &ScrollContentLayout,
    visible_indices: &[usize],
    ctx: ScrollSnapshotBuildCtx,
) -> ScrollViewportSnapshot {
    let ScrollSnapshotBuildCtx {
        effective_offset,
        visible_rows,
        viewport_w,
        content_height,
        max_offset,
        top_indicator,
        bottom_indicator,
        bottom_count,
    } = ctx;
    let viewport_h = visible_rows.min(u16::MAX as usize) as u16;
    let mut visible = Vec::with_capacity(visible_indices.len());

    for &idx in visible_indices {
        let Some(content_rect) = content_layout.rects.get(idx).copied() else {
            continue;
        };
        if content_rect.w == 0 || content_rect.h == 0 {
            continue;
        }

        let viewport_y = screen_y(content_rect.y, effective_offset, 0);
        let viewport_rect = Rect {
            x: content_rect.x,
            y: viewport_y,
            w: content_rect.w,
            h: content_rect.h,
        };
        let viewport_bounds = Rect {
            x: 0,
            y: 0,
            w: viewport_w,
            h: viewport_h,
        };
        let visible_rect = viewport_rect.intersection(&viewport_bounds);
        if visible_rect.is_empty() {
            continue;
        }

        let child_top = i32::from(viewport_y);
        let child_bottom = child_top.saturating_add(i32::from(content_rect.h));
        let clipped_above = 0i32
            .saturating_sub(child_top)
            .max(0)
            .min(i32::from(content_rect.h)) as u16;
        let clipped_below = child_bottom
            .saturating_sub(i32::from(viewport_h))
            .max(0)
            .min(i32::from(content_rect.h)) as u16;
        let visible_height = visible_rect.h;
        let visibility = if visible_rect == viewport_rect {
            ScrollChildVisibility::FullyVisible
        } else {
            ScrollChildVisibility::PartiallyVisible
        };

        visible.push(ScrollVisibleChild {
            index: idx,
            key: children.get(idx).and_then(|child| child.key.clone()),
            content_rect: Rect {
                y: content_rect.y.min(i16::MAX as usize) as i16,
                ..viewport_rect
            },
            viewport_rect,
            visible_rect,
            visible_height,
            clipped_above,
            clipped_below,
            visibility,
        });
    }

    ScrollViewportSnapshot {
        offset: effective_offset,
        metrics: ScrollMetrics {
            len: content_height,
            visible: visible_rows,
            max_offset,
        },
        viewport_width: viewport_w,
        children_len: children.len(),
        first_visible_index: visible.first().map(|child| child.index),
        last_visible_index: visible.last().map(|child| child.index),
        visible,
        top_indicator,
        bottom_indicator,
        bottom_count,
    }
}

fn find_current_child_rect_by_identity(
    children: &[Element],
    rects: &[ScrollRect],
    child: &ScrollVisibleChild,
) -> Option<ScrollRect> {
    if let Some(key) = child.key.as_ref() {
        children
            .iter()
            .position(|candidate| candidate.key.as_ref() == Some(key))
            .and_then(|idx| rects.get(idx).copied())
    } else {
        rects.get(child.index).copied()
    }
}

fn classify_exited_scroll_child(
    sv: &crate::ScrollView,
    content_layout: &ScrollContentLayout,
    effective_offset: usize,
    visible_rows: usize,
    child: &ScrollVisibleChild,
) -> ScrollChildExitDirection {
    let Some(rect) =
        find_current_child_rect_by_identity(&sv.children, &content_layout.rects, child)
    else {
        if let Some(window) = &sv.window
            && let Some(key) = &child.key
            && let Some(index) = window.source.find(key, child.index)
        {
            if index < window.range.start {
                return ScrollChildExitDirection::Above;
            }
            if index >= window.range.end {
                return ScrollChildExitDirection::Below;
            }
        }
        return ScrollChildExitDirection::Removed;
    };
    if rect.w == 0 || rect.h == 0 {
        return ScrollChildExitDirection::Removed;
    }

    let viewport_start = effective_offset;
    let viewport_end = viewport_start.saturating_add(visible_rows);
    let child_top = rect.y;
    let child_bottom = child_top.saturating_add(usize::from(rect.h));
    if child_bottom <= viewport_start {
        ScrollChildExitDirection::Above
    } else if child_top >= viewport_end {
        ScrollChildExitDirection::Below
    } else {
        ScrollChildExitDirection::Removed
    }
}

pub(crate) fn build_scroll_viewport_event(
    snapshot: &ScrollViewportSnapshot,
    previous: Option<&ScrollViewportSnapshot>,
    sv: &crate::ScrollView,
    content_layout: &ScrollContentLayout,
) -> ScrollViewportEvent {
    let entered = snapshot
        .visible
        .iter()
        .filter(|child| {
            previous.is_none_or(|prev| {
                !prev
                    .visible
                    .iter()
                    .any(|old| same_scroll_child_identity(old, child))
            })
        })
        .cloned()
        .collect();

    let exited = previous
        .map(|prev| {
            prev.visible
                .iter()
                .filter(|old| {
                    !snapshot
                        .visible
                        .iter()
                        .any(|child| same_scroll_child_identity(old, child))
                })
                .map(|old| ScrollExitedChild {
                    child: old.clone(),
                    direction: classify_exited_scroll_child(
                        sv,
                        content_layout,
                        snapshot.offset,
                        snapshot.metrics.visible,
                        old,
                    ),
                })
                .collect()
        })
        .unwrap_or_default();

    ScrollViewportEvent {
        offset: snapshot.offset,
        metrics: snapshot.metrics,
        viewport_width: snapshot.viewport_width,
        children_len: snapshot.children_len,
        first_visible_index: snapshot.first_visible_index,
        last_visible_index: snapshot.last_visible_index,
        visible: snapshot.visible.clone(),
        entered,
        exited,
        top_indicator: snapshot.top_indicator,
        bottom_indicator: snapshot.bottom_indicator,
        bottom_count: snapshot.bottom_count,
    }
}

pub(crate) fn take_visible_doc_restores(
    children: &[Element],
    visible_indices: &[usize],
    offscreen_doc_selections: &mut HashMap<Key, OffscreenDocSelection>,
    visible_doc_restores: &mut HashMap<Key, OffscreenDocSelection>,
) -> HashSet<Key> {
    let visible_child_keys: HashSet<Key> = visible_indices
        .iter()
        .filter_map(|&idx| children.get(idx).and_then(|child| child.key.clone()))
        .collect();
    for key in &visible_child_keys {
        if let Some(saved) = offscreen_doc_selections.remove(key) {
            visible_doc_restores.insert(key.clone(), saved);
        }
    }
    visible_child_keys
}

pub(crate) struct ScrollVisibleReconcileCtx<'a> {
    pub epoch: u32,
    pub parent_id: NodeId,
    pub viewport_w: u16,
    pub viewport_h: u16,
    pub old_children: Vec<NodeId>,
    pub focused_position: Option<(usize, NodeId)>,
    pub visible_doc_restores: &'a mut HashMap<Key, OffscreenDocSelection>,
    pub focus: Option<&'a FocusContext>,
    pub overlay_state: &'a mut OverlayState,
}

pub(crate) fn reconcile_visible_scroll_children(
    tree: &mut NodeTree,
    children: &[Element],
    visible_indices: &[usize],
    visible_rects: &[Rect],
    ctx: ScrollVisibleReconcileCtx<'_>,
) -> Vec<NodeId> {
    let ScrollVisibleReconcileCtx {
        epoch,
        parent_id,
        viewport_w,
        viewport_h,
        old_children,
        focused_position,
        visible_doc_restores,
        focus,
        overlay_state,
    } = ctx;
    let visible_children: Vec<_> = visible_indices.iter().map(|&i| &children[i]).collect();
    let mut plan = stack_reuse_plan(tree, &old_children, &visible_children);
    // Unkeyed eager rows normally reuse by window slot. The focused row
    // must follow its content index as the window slides underneath it.
    if let Some((index, row)) = focused_position {
        for (slot, &i) in plan.iter_mut().zip(visible_indices) {
            if *slot == Some(row) {
                *slot = None;
            }
            if i == index && crate::layout::tag::can_reuse(tree.node(row), &children[i]) {
                *slot = Some(row);
            }
        }
    }

    let prev_constraint_avail = overlay_state
        .constraint_avail
        .replace((viewport_w, viewport_h));
    let mut new_children = Vec::with_capacity(visible_children.len());
    for ((child, reuse_id), child_rect) in
        visible_children.iter().zip(plan).zip(visible_rects.iter())
    {
        let restore_docs = child
            .key
            .as_ref()
            .and_then(|key| visible_doc_restores.remove(key))
            .map(|saved| saved.docs);
        let has_restore_docs = restore_docs.is_some();
        if let Some(docs) = restore_docs {
            tree.push_offscreen_doc_restore(docs);
        }
        let child_id = reconcile_element(
            &mut ReconcileCtx {
                tree,
                epoch,
                focus,
                overlay_state,
            },
            ElementReconcile {
                reuse: reuse_id,
                parent: Some(parent_id),
                el: child,
                rect: *child_rect,
            },
        );
        if has_restore_docs {
            tree.pop_offscreen_doc_restore();
        }
        new_children.push(child_id);
    }
    overlay_state.constraint_avail = prev_constraint_avail;

    new_children
}
