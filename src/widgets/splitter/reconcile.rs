use crate::core::node::{NodeId, NodeKind};
use crate::layout::reconcile::{
    ElementReconcile, ReconcileCtx, reconcile_element, resolve_rect_with_auto,
};
use crate::style::{LayoutConstraints, Rect};
use crate::widgets::containers::reconcile::stack_reuse_plan;

use super::layout::{layout_splitter, measure_splitter};
use super::{Splitter, SplitterNode, resolve_weights};

pub(crate) struct SplitterReconcile<'a> {
    pub parent: NodeId,
    pub old_children: Vec<NodeId>,
    pub splitter: &'a Splitter,
    pub bounds: Rect,
    pub constraints: &'a LayoutConstraints,
}

pub(crate) fn reconcile_splitter(
    ctx: &mut ReconcileCtx<'_>,
    args: SplitterReconcile<'_>,
) -> Vec<NodeId> {
    let SplitterReconcile {
        parent,
        mut old_children,
        splitter,
        bounds,
        constraints,
    } = args;
    let plan = stack_reuse_plan(ctx.tree, &old_children, &splitter.children);

    old_children.clear();

    let resolved_max_w = constraints.max_w.and_then(|l| l.resolve_as_max(bounds.w));
    let resolved_max_h = constraints.max_h.and_then(|l| l.resolve_as_max(bounds.h));
    let (w, h) = measure_splitter(splitter, resolved_max_w, resolved_max_h);
    let rect = resolve_rect_with_auto(bounds, constraints, splitter.width, splitter.height, w, h);

    let len = splitter.children.len();
    let mut weights_nonce = splitter.weights_nonce;
    let (weights, active_handle) = match &ctx.tree.node(parent).kind {
        NodeKind::Splitter(existing) => {
            let override_weights = existing.active_handle.is_none()
                && splitter.weights_nonce > existing.weights_nonce
                && splitter.weights.len() == len;
            // Normalizing retained weights again can change which pane wins a
            // rounding tie, even when the bounds and builder are unchanged.
            let weights = if existing.weights.len() == len && !override_weights {
                // Keep the override pending until the first layout after release.
                if existing.active_handle.is_some() {
                    weights_nonce = existing.weights_nonce;
                }
                existing.weights.clone()
            } else {
                resolve_weights(&splitter.weights, len)
            };
            (weights, existing.active_handle)
        }
        _ => (resolve_weights(&splitter.weights, len), None),
    };
    let mut selected_handle = 0;
    let reset_weights = splitter.focusable.then(|| {
        if let NodeKind::Splitter(existing) = &ctx.tree.node(parent).kind {
            selected_handle = existing.selected_handle.min(len.saturating_sub(2));
            if let Some(seed) = &existing.reset_weights
                && seed.len() == len
                && existing.weights_nonce == weights_nonce
            {
                return seed.clone();
            }
        }
        weights.as_slice().into()
    });
    let layout = layout_splitter(splitter, &weights, rect);

    let mut splitter_clip = rect;
    if matches!(splitter.handle_mode, super::SplitterHandleMode::Border) {
        splitter_clip.x = splitter_clip.x.saturating_sub(1);
        splitter_clip.w = splitter_clip.w.saturating_add(1);
        splitter_clip.y = splitter_clip.y.saturating_sub(1);
        splitter_clip.h = splitter_clip.h.saturating_add(1);
    }
    let prev_local_host_bounds = ctx.overlay_state.push_local_host_clip(splitter_clip);
    for (child, (reuse_id, child_rect)) in splitter
        .children
        .iter()
        .zip(plan.into_iter().zip(layout.pane_rects.iter().copied()))
    {
        let child_id = reconcile_element(
            ctx,
            ElementReconcile {
                reuse: reuse_id,
                parent: Some(parent),
                el: child,
                rect: child_rect,
            },
        );
        old_children.push(child_id);
    }
    ctx.overlay_state.local_host_bounds = prev_local_host_bounds;

    let node = ctx.tree.node_mut(parent);
    node.rect = rect;
    node.kind = NodeKind::Splitter(SplitterNode {
        focusable: splitter.focusable,
        tab_stop: splitter.tab_stop,
        on_focus: splitter.on_focus.clone(),
        on_blur: splitter.on_blur.clone(),
        selected_handle,
        reset_weights,
        orientation: splitter.orientation,
        weights,
        weights_nonce,
        split_id: splitter.split_id.clone(),
        on_resize_live: splitter.on_resize_live.clone(),
        on_resize: splitter.on_resize.clone(),
        min_size: splitter.min_size,
        pane_limits: splitter.pane_limits.clone(),
        handle_mode: splitter.handle_mode,
        handle_symbol: splitter.handle_symbol,
        handle_style: splitter.handle_style,
        handle_hover_style: splitter.handle_hover_style,
        handle_active_style: splitter.handle_active_style,
        handle_pointer_shape: splitter.handle_pointer_shape,
        handle_active_pointer_shape: splitter.handle_active_pointer_shape,
        handle_rects: layout.handle_rects,
        pane_sizes: layout.pane_sizes,
        active_handle,
    });

    old_children
}
