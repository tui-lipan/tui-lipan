use crate::animation::Transition;
use crate::core::component::FocusContext;
use crate::core::element::Element;
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::measure::min_size_with_constraints;
use crate::layout::reconcile::{
    OverlayState, ReconcileCtx, SingleChildReconcile, reconcile_single_child,
};
use crate::style::{Length, Rect};

use super::{Animated, AnimatedNode};

pub(crate) fn reconcile_animated(
    tree: &mut NodeTree,
    epoch: u32,
    id: NodeId,
    animated: &Animated,
    rect: Rect,
    focus: Option<&FocusContext>,
    overlay_state: &mut OverlayState,
) -> NodeId {
    let motion = tree.motion;
    let mut child_rect = rect;
    let (old_children, height_animating) = {
        let node = tree.node_mut(id);
        let mounted = matches!(node.kind, NodeKind::Animated(_));
        // A fresh wrapper told where its predecessor was drawn moves on from there.
        let (old_rect, was_animated) = match animated.motion_from {
            Some(from) if !mounted => (from, true),
            _ => (node.rect, mounted),
        };

        if !mounted {
            node.kind = NodeKind::from(animated.clone());
        }
        let NodeKind::Animated(next) = &mut node.kind else {
            unreachable!("the wrapper was just mounted");
        };

        next.visibility =
            animated
                .visibility
                .as_ref()
                .filter(|_| motion.full())
                .map(|(visible, recipe)| {
                    let mut state = next.visibility.take().unwrap_or_else(|| {
                        crate::animation::VisibilityAnimationState::for_visibility(
                            recipe.clone(),
                            *visible,
                        )
                    });
                    state.set_visible(*visible, recipe);
                    state
                });
        next.collapse_visibility = animated.collapse_visibility;
        next.visibility_layout = animated
            .visibility_layout
            .as_ref()
            .map(super::VisibilityLayoutHandle::shared);
        if let (Some(layout), Some((visible, _))) = (&next.visibility_layout, &animated.visibility)
        {
            layout.set_progress(
                next.visibility
                    .as_ref()
                    .map_or(f32::from(*visible), |s| s.progress()),
            );
        }

        // Reuse the zero-duration completion paths, including callbacks. A collapse must
        // finish its opacity change before the height callback can remove the content.
        let fade = motion.fade(animated.transition);
        let mut opacity = motion.fade(animated.opacity_transition.unwrap_or(animated.transition));
        if !motion.full() && animated.height == Some(Length::Px(0)) {
            opacity.duration = std::time::Duration::ZERO;
        }
        retarget_opacity(next, animated, opacity);
        retarget_foreground(next, animated, fade);
        retarget_background(next, animated, fade);

        next.transition_easing = animated.transition.easing;
        next.transition_duration = if motion.full() {
            animated.transition.duration
        } else {
            std::time::Duration::ZERO
        };
        next.opacity_fg_only = animated.opacity_fg_only;
        next.opacity_target = animated.opacity_target;
        next.position_transition = animated.position_transition;
        next.size_transition = animated.size_transition;
        next.promote_surface = animated.promote_surface;
        next.surface_offset = animated.surface_offset;
        next.surface_size_delta = animated.surface_size_delta;
        next.surface_chrome = animated.surface_chrome;
        next.surface_see_through = animated.surface_see_through;
        next.caret_rest_offset = animated.caret_rest_offset;
        next.auto_exit = animated.auto_exit.filter(|_| motion.full());

        next.on_height_transition_end = animated
            .on_height_transition_end
            .as_ref()
            .filter(|_| !animated.exit_only || animated.height == Some(Length::Px(0)))
            .cloned();
        retarget_height(next, animated, rect, overlay_state);

        next.on_opacity_transition_end = animated.on_opacity_transition_end.clone();
        next.on_position_transition_end = animated.on_position_transition_end.clone();

        if overlay_state.resized && !next.exit_owned.position {
            // A resize moves everything at once, so a glide from the old layout trails behind
            // the new one, the more so the faster the resizes come.
            let was_position_animating =
                next.x_position_anim.is_some() || next.y_position_anim.is_some();
            settle_position(next, was_position_animating);
            clear_size_transition(next);
        } else {
            retarget_position(next, animated, was_animated, old_rect, rect);
            retarget_size(next, animated, was_animated, old_rect, rect);
        }

        let raw_visible = next.current_visible_height(rect.h);
        let visible_h = if rect.h == 0 {
            raw_visible
        } else {
            raw_visible.min(rect.h)
        };
        child_rect.w = next
            .size_layout_w
            .map_or(child_rect.w, |w| child_rect.w.max(w));
        child_rect.h = next.size_layout_h.map_or(visible_h, |h| visible_h.max(h));
        let height_animating = next.height_anim.is_some();

        let mut assigned = rect;
        assigned.h = visible_h;
        node.rect = assigned;
        (std::mem::take(&mut node.children), height_animating)
    };

    if reconcile_visibility_content(
        tree,
        id,
        animated,
        &old_children,
        &mut child_rect,
        overlay_state,
        epoch,
    ) {
        return id;
    }

    // Only the animating branch needs an owned element, because only it rewrites a constraint.
    // Cloning in the settled branch too deep-copied the whole animated subtree every frame, which
    // for a host that wraps each of its panes in an `Animated` was the largest single source of
    // allocation in the pass.
    let clamped_child;
    let child_for_reconcile: &Element = if height_animating {
        clamped_child = animated
            .child
            .as_ref()
            .clone()
            .max_height(Length::Px(child_rect.h));
        &clamped_child
    } else {
        animated.child.as_ref()
    };

    let animated_clip = match &tree.node(id).kind {
        NodeKind::Animated(node) if node.size_is_animating() => {
            let assigned = tree.node(id).rect;
            let (vw, vh) = node.visual_size_cells((assigned.w, assigned.h));
            Rect {
                w: vw,
                h: vh,
                ..assigned
            }
        }
        _ => tree.node(id).rect,
    };
    let prev_local_host_bounds = overlay_state.push_local_host_clip(animated_clip);
    let new_children = reconcile_single_child(
        &mut ReconcileCtx {
            tree,
            epoch,
            focus,
            overlay_state,
        },
        SingleChildReconcile {
            parent_id: id,
            child: Some(child_for_reconcile),
            rect: child_rect,
            old_children,
        },
    );
    overlay_state.local_host_bounds = prev_local_host_bounds;

    tree.node_mut(id).children = new_children;
    #[cfg(debug_assertions)]
    crate::widgets::containers::exit_retention::warn_if_auto_exit_inert(tree, id);
    id
}

fn retarget_opacity(
    next: &mut AnimatedNode,
    animated: &Animated,
    transition: crate::TransitionConfig,
) {
    let target_opacity = animated.opacity.clamp(0.0, 1.0);
    if (next.target_opacity - target_opacity).abs() > f32::EPSILON {
        next.target_opacity = target_opacity;
        if transition.duration.is_zero() {
            next.opacity = target_opacity;
            next.opacity_anim = None;
            if let Some(cb) = &animated.on_opacity_transition_end {
                cb.emit(());
            }
        } else {
            next.opacity_anim = Some(Transition::new(
                next.opacity,
                target_opacity,
                transition.duration,
                transition.easing,
            ));
        }
    }
}

fn retarget_foreground(
    next: &mut AnimatedNode,
    animated: &Animated,
    fade: crate::TransitionConfig,
) {
    if next.target_fg != animated.fg {
        next.target_fg = animated.fg;
        match next.target_fg {
            Some(target) if !fade.duration.is_zero() => {
                let start = next.current_fg.unwrap_or(crate::style::Color::Reset);
                next.fg_anim = Some(Transition::new(start, target, fade.duration, fade.easing));
            }
            Some(target) => {
                next.current_fg = Some(target);
                next.fg_anim = None;
            }
            None => {
                // Clearing explicit override should settle immediately to inherited child color.
                next.current_fg = None;
                next.fg_anim = None;
            }
        }
    }
}

fn retarget_background(
    next: &mut AnimatedNode,
    animated: &Animated,
    fade: crate::TransitionConfig,
) {
    if next.target_bg != animated.bg {
        next.target_bg = animated.bg;
        match next.target_bg {
            Some(target) if !fade.duration.is_zero() => {
                let start = next.current_bg.unwrap_or(crate::style::Color::Reset);
                next.bg_anim = Some(Transition::new(start, target, fade.duration, fade.easing));
            }
            Some(target) => {
                next.current_bg = Some(target);
                next.bg_anim = None;
            }
            None => {
                // Clearing explicit override should settle immediately to inherited child color.
                next.current_bg = None;
                next.bg_anim = None;
            }
        }
    }
}

fn retarget_height(
    next: &mut AnimatedNode,
    animated: &Animated,
    rect: Rect,
    overlay_state: &OverlayState,
) {
    let next_target_height = height_target(animated, rect, overlay_state);

    if let Some(target_height) = next_target_height {
        if next.target_height != Some(target_height) {
            let current_height = next
                .height_anim
                .as_ref()
                .map(|transition| transition.current().round().max(0.0) as u16)
                .or(next.prev_height)
                .or(next.target_height)
                .unwrap_or(rect.h);
            next.target_height = Some(target_height);
            if next.transition_duration.is_zero() {
                next.prev_height = Some(target_height);
                next.height_anim = None;
                if let Some(cb) = &next.on_height_transition_end {
                    cb.emit(());
                }
            } else {
                next.prev_height = Some(current_height);
                next.height_anim = Some(Transition::new(
                    current_height as f32,
                    target_height as f32,
                    next.transition_duration,
                    animated.transition.easing,
                ));
            }
        } else if next.prev_height.is_none() {
            next.prev_height = Some(target_height);
        }
    } else {
        next.height_anim = None;
        next.prev_height = None;
        next.target_height = None;
    }
}

fn retarget_position(
    next: &mut AnimatedNode,
    animated: &Animated,
    was_animated: bool,
    old_rect: Rect,
    rect: Rect,
) {
    let position_changed = old_rect.x != rect.x || old_rect.y != rect.y;
    if !animated.position_transition {
        settle_position(next, false);
    } else if next.transition_duration.is_zero() {
        settle_position(
            next,
            was_animated && (position_changed || next.position_is_animating()),
        );
    } else if was_animated && position_changed {
        let current_visual_x = old_rect.x as f32 + next.current_x_offset;
        let current_visual_y = old_rect.y as f32 + next.current_y_offset;
        let start_x_offset = current_visual_x - rect.x as f32;
        let start_y_offset = current_visual_y - rect.y as f32;

        if start_x_offset.abs() > 0.001 || start_y_offset.abs() > 0.001 {
            next.current_x_offset = start_x_offset;
            next.current_y_offset = start_y_offset;
            next.x_position_anim = Some(Transition::new(
                start_x_offset,
                0.0,
                next.transition_duration,
                animated.transition.easing,
            ));
            next.y_position_anim = Some(Transition::new(
                start_y_offset,
                0.0,
                next.transition_duration,
                animated.transition.easing,
            ));
        } else {
            let was_position_animating =
                next.x_position_anim.is_some() || next.y_position_anim.is_some();
            settle_position(next, was_position_animating);
        }
    }
}

fn retarget_size(
    next: &mut AnimatedNode,
    animated: &Animated,
    was_animated: bool,
    old_rect: Rect,
    rect: Rect,
) {
    let size_changed = old_rect.w != rect.w || old_rect.h != rect.h;
    if !animated.size_transition || next.transition_duration.is_zero() {
        clear_size_transition(next);
    } else if was_animated && size_changed {
        let start_w = next.current_size_w.unwrap_or(f32::from(old_rect.w));
        let start_h = next.current_size_h.unwrap_or(f32::from(old_rect.h));
        let dw = (start_w - f32::from(rect.w)).abs();
        let dh = (start_h - f32::from(rect.h)).abs();
        if dw <= 0.001 && dh <= 0.001 {
            clear_size_transition(next);
        } else {
            if dw > 0.001 {
                next.current_size_w = Some(start_w);
                next.size_w_anim = Some(Transition::new(
                    start_w,
                    f32::from(rect.w),
                    next.transition_duration,
                    animated.transition.easing,
                ));
                let start_w_cells = start_w.ceil().clamp(0.0, f32::from(u16::MAX)) as u16;
                next.size_layout_w = Some(rect.w.max(start_w_cells));
            } else {
                next.current_size_w = None;
                next.size_w_anim = None;
                next.size_layout_w = None;
            }
            if dh > 0.001 {
                next.current_size_h = Some(start_h);
                next.size_h_anim = Some(Transition::new(
                    start_h,
                    f32::from(rect.h),
                    next.transition_duration,
                    animated.transition.easing,
                ));
                let start_h_cells = start_h.ceil().clamp(0.0, f32::from(u16::MAX)) as u16;
                next.size_layout_h = Some(rect.h.max(start_h_cells));
            } else {
                next.current_size_h = None;
                next.size_h_anim = None;
                next.size_layout_h = None;
            }
        }
    }
}

fn clear_size_transition(next: &mut AnimatedNode) {
    next.current_size_w = None;
    next.current_size_h = None;
    next.size_w_anim = None;
    next.size_h_anim = None;
    next.size_layout_w = None;
    next.size_layout_h = None;
}

fn reconcile_visibility_content(
    tree: &mut NodeTree,
    id: NodeId,
    animated: &Animated,
    old_children: &[NodeId],
    child_rect: &mut Rect,
    overlay_state: &OverlayState,
    epoch: u32,
) -> bool {
    if let Some((visible, _)) = &animated.visibility {
        let closed = !tree.motion.full()
            || matches!(&tree.node(id).kind, NodeKind::Animated(node)
            if node.visibility.as_ref().is_some_and(|state| state.exit_finished()));
        if !visible {
            if !closed && let Some(child) = old_children.first().copied() {
                let rect = tree.node(child).rect;
                crate::widgets::containers::exit_retention::adopt_exiting(
                    tree, child, id, rect, epoch,
                );
                tree.node_mut(id).children = vec![child];
            } else {
                tree.node_mut(id).children.clear();
            }
            tree.note_kind_set(id);
            return true;
        }
        if let Some(child) = old_children.first().copied() {
            crate::widgets::containers::exit_retention::revive(tree, child);
        }
        if animated.collapse_visibility {
            let viewport = overlay_state.bounds;
            child_rect.h = measure_animated_child(
                animated.child.as_ref(),
                overlay_state,
                Some(child_rect.w),
                Some(viewport.h),
                child_rect.w,
                viewport.h,
            )
            .1;
        }
        if let Some(layout) = &animated.visibility_layout {
            layout.set_natural_size((child_rect.w, child_rect.h));
        }
    }

    false
}

fn measure_animated_child(
    child: &Element,
    overlay_state: &OverlayState,
    max_w: Option<u16>,
    max_h: Option<u16>,
    fallback_avail_w: u16,
    fallback_avail_h: u16,
) -> (u16, u16) {
    let mut constraints = child.layout_constraints();
    if let Some(outer) = overlay_state.wrapper_constraints {
        constraints = constraints.merge_effective(outer);
    }
    let (avail_w, avail_h) = overlay_state
        .constraint_avail
        .unwrap_or((fallback_avail_w, fallback_avail_h));
    min_size_with_constraints(child, constraints, max_w, max_h, avail_w, avail_h)
}

fn height_target(animated: &Animated, rect: Rect, overlay_state: &OverlayState) -> Option<u16> {
    let (_, natural_h) = measure_animated_child(
        animated.child.as_ref(),
        overlay_state,
        Some(rect.w),
        None,
        rect.w,
        u16::MAX,
    );
    animated.height.map(|height| match height {
        Length::Auto => natural_h,
        Length::Px(px) => px,
        Length::Percent(percent) => Length::Percent(percent).resolve(rect.h, natural_h),
        Length::Flex(_) => rect.h,
    })
}

fn settle_position(next: &mut AnimatedNode, notify: bool) {
    next.current_x_offset = 0.0;
    next.current_y_offset = 0.0;
    next.x_position_anim = None;
    next.y_position_anim = None;
    if notify && let Some(cb) = &next.on_position_transition_end {
        cb.emit(());
    }
}
