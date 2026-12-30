//! Drag handling for sliders, progress bars, text areas, and inputs.

use std::sync::Arc;

use crate::callback::Callback;
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::style::ScrollbarVariant;
use crate::widgets::document_view::node::VisualLineKind;
use crate::widgets::{
    DragLeaveEvent, DragOverEvent, DragPayload, DragReorderMode, DraggableTabBar,
    DraggableTabDragEndEvent, DraggableTabDragPayload, DraggableTabDragStartEvent,
    DraggableTabReorderEvent, DraggableTabTransferEvent, DropEvent, InputEvent, ProgressEvent,
    TabsEvent,
};

use super::*;
#[allow(clippy::type_complexity)]
pub(crate) fn handle_slider_drag(
    tree: &NodeTree,
    x: f64,
    y: u16,
    id: NodeId,
    require_track_y: bool,
) -> Option<(f64, Option<Callback<f64>>, Option<Callback<f64>>)> {
    if !tree.is_valid(id) {
        return None;
    }

    let node = tree.node(id);
    match &node.kind {
        NodeKind::Slider(slider) => {
            if slider.disabled {
                return None;
            }
            let track = crate::app::input::geometry::slider_track_geometry(slider, node.rect)?;

            if require_track_y && y as i16 != track.track_y {
                return None;
            }

            let rel_x = x - f64::from(track.track_x);
            let track_len = track.track_w.saturating_sub(1);
            let fraction = if track_len == 0 {
                0.0
            } else {
                (rel_x / f64::from(track_len)).clamp(0.0, 1.0)
            };

            let raw_value = slider.min + fraction * (slider.max - slider.min);
            let steps = ((raw_value - slider.min) / slider.step).round();
            let new_value = (slider.min + steps * slider.step).clamp(slider.min, slider.max);

            Some((new_value, slider.on_change.clone(), slider.on_click.clone()))
        }
        _ => None,
    }
}

/// Handle progress bar drag at the given x position.
pub(crate) fn handle_progress_drag(
    tree: &NodeTree,
    x: f64,
    id: NodeId,
) -> Option<(f64, Option<Callback<ProgressEvent>>)> {
    if !tree.is_valid(id) {
        return None;
    }

    let node = tree.node(id);
    match &node.kind {
        NodeKind::ProgressBar(progress) => {
            let p_value = crate::app::input::geometry::progress_value_at_x(progress, node.rect, x)?;
            Some((p_value, progress.on_change.clone()))
        }
        _ => None,
    }
}

/// Result of processing a pointer move during an active [`DraggableTabBar`] drag.
pub(crate) struct DraggableTabBarDragStep {
    pub drag: DraggableTabBarDrag,
    pub event: Option<DraggableTabDragEvent>,
    pub dirty: bool,
}

fn draggable_tab_drag_payload(drag: &DraggableTabBarDrag) -> Arc<dyn DragPayload> {
    Arc::new(DraggableTabDragPayload {
        bar_id: drag.bar_id.clone(),
        index: drag.current_index,
    })
}

/// Lifecycle callbacks stay with the bar that started the drag.
///
/// A live transfer updates the payload's bar and index, but `on_drag_end` must
/// still reach the component that received `on_drag_start`. The source bar's
/// latest view wins when it still exists, so a re-render refreshes the closure.
fn latest_on_drag_end(
    tree: &NodeTree,
    drag: &DraggableTabBarDrag,
) -> Option<Callback<DraggableTabDragEndEvent>> {
    if tree.is_valid(drag.source_id)
        && let NodeKind::DraggableTabBar(bar) = &tree.node(drag.source_id).kind
        && let Some(cb) = &bar.on_drag_end
    {
        return Some(cb.clone());
    }
    drag.on_drag_end.clone()
}

fn refresh_source_drag_lifecycle(tree: &NodeTree, drag: &mut DraggableTabBarDrag) {
    if tree.is_valid(drag.source_id)
        && let NodeKind::DraggableTabBar(bar) = &tree.node(drag.source_id).kind
    {
        if let Some(cb) = &bar.on_drag_start {
            drag.on_drag_start = Some(cb.clone());
        }
        if let Some(cb) = &bar.on_drag_end {
            drag.on_drag_end = Some(cb.clone());
        }
    }
}

fn resolve_draggable_tab_drop_target(
    tree: &NodeTree,
    x: u16,
    y: u16,
    drag_group: Option<&Arc<str>>,
    payload: &dyn DragPayload,
) -> Option<NodeId> {
    let hit = tree.hit_test(x as i16, y as i16)?;
    if matches!(tree.node(hit).kind, NodeKind::DraggableTabBar(_)) {
        return None;
    }
    let target_id = nearest_ancestor_drop_target(tree, hit)?;
    drag_drop_target_is_compatible(tree, target_id, drag_group, payload).then_some(target_id)
}

/// Handle draggable tab bar drag updates.
pub(crate) fn handle_draggable_tab_bar_drag(
    tree: &mut NodeTree,
    x: u16,
    y: u16,
    mut drag: DraggableTabBarDrag,
) -> Option<DraggableTabBarDragStep> {
    if !tree.is_valid(drag.id) {
        return None;
    }

    let (disabled, tabs_empty, reorderable, latest_on_transfer) = {
        let node = tree.node(drag.id);
        let NodeKind::DraggableTabBar(bar) = &node.kind else {
            return None;
        };
        (
            bar.disabled,
            bar.tabs.is_empty(),
            bar.tabs
                .get(drag.current_index)
                .is_some_and(crate::widgets::draggable_tab_bar::is_reorderable_tab),
            bar.on_transfer.clone(),
        )
    };

    if disabled || tabs_empty || !reorderable {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty: false,
        });
    }

    // Transfer follows the bar that currently holds the tab. Lifecycle callbacks
    // stay with the bar that started the drag, refreshed from its latest view.
    drag.on_transfer = latest_on_transfer.or(drag.on_transfer);
    refresh_source_drag_lifecycle(tree, &mut drag);

    let distance = x.abs_diff(drag.start_x).max(y.abs_diff(drag.start_y));
    if !drag.started && distance < drag.threshold {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty: false,
        });
    }
    let mut dirty = false;
    if !drag.started {
        drag.preview_snapshot_anchor =
            compute_tab_snapshot_anchor(tree, drag.source_id, drag.source_index);
        drag.started = true;
        dirty = true;
        if let Some(cb) = &drag.on_drag_start {
            cb.emit(DraggableTabDragStartEvent {
                bar_id: drag.bar_id.clone(),
                index: drag.current_index,
            });
        }
    }

    // Compatible DropTarget widgets accept tab drags sharing the same drag group.
    let payload = draggable_tab_drag_payload(&drag);
    let new_drop_hover =
        resolve_draggable_tab_drop_target(tree, x, y, drag.drag_group.as_ref(), payload.as_ref());
    if new_drop_hover != drag.hovered_drop_target {
        if let Some(old) = drag.hovered_drop_target {
            set_drop_target_highlighted(tree, old, false);
            emit_drop_target_leave(tree, old, &payload);
        }
        if let Some(new_id) = new_drop_hover {
            set_drop_target_highlighted(tree, new_id, true);
        }
        drag.hovered_drop_target = new_drop_hover;
        dirty = true;
    }
    if let Some(target_id) = new_drop_hover {
        if tree.is_valid(target_id)
            && let NodeKind::DropTarget(target) = &tree.node(target_id).kind
            && let Some(cb) = &target.on_drag_over
        {
            let rect = tree.node(target_id).rect;
            let (local_x, local_y) = rect.local_point(x, y);
            cb.emit(DragOverEvent {
                keyboard_insertion: None,
                x,
                y,
                local_x,
                local_y,
                local_width: rect.w,
                local_height: rect.h,
                payload,
            });
            dirty = true;
        }
        if drag.reorder_mode == DragReorderMode::OnDrop {
            drag.pending_id = drag.id;
            drag.pending_bar_id = drag.bar_id.clone();
            drag.pending_index = drag.current_index;
            drag.pending_on_change = None;
        }
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    }

    let NodeKind::DraggableTabBar(bar) = &tree.node(drag.id).kind else {
        return None;
    };

    let (target_id, over_body) = tree
        .tab_drop_target(x as i16, y as i16)
        .unwrap_or((drag.id, false));
    if over_body && target_id == drag.id {
        if drag.reorder_mode == DragReorderMode::OnDrop {
            drag.pending_id = drag.id;
            drag.pending_bar_id = drag.bar_id.clone();
            drag.pending_index = drag.current_index;
            drag.pending_on_change = None;
        }
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    }

    if !tree.is_valid(target_id) {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    }

    let target_node = tree.node(target_id);
    let NodeKind::DraggableTabBar(target_bar) = &target_node.kind else {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    };
    if target_bar.disabled {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    }
    let target_inner = target_node
        .rect
        .inner(target_bar.border, target_bar.padding);
    if target_inner.w == 0 || target_inner.h == 0 {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    }

    let y_dist = ((y as i16) - target_inner.y).unsigned_abs();
    let y_tolerance = target_inner.h.max(1) + 2;
    if !over_body && y_dist >= y_tolerance {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    }

    let max_col = target_inner.w.saturating_sub(1);
    let rel = (x as i32).saturating_sub(target_inner.x as i32);
    let view_col = rel.clamp(0, max_col as i32) as usize;
    let target_disp_opts = target_bar.display_options();
    let target_vp_opts = target_bar.viewport_options(target_inner.w as usize);
    let can_transfer = target_id != drag.id
        && drag.on_transfer.is_some()
        && drag.drag_group.is_some()
        && drag.drag_group == target_bar.drag_group
        && drag.bar_id.is_some()
        && target_bar.bar_id.is_some();

    if !can_transfer
        && DraggableTabBar::global_col_from_view_col(
            &target_bar.tabs,
            &target_disp_opts,
            &target_vp_opts,
            view_col,
        )
        .is_none()
    {
        return Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        });
    }

    if can_transfer {
        let incoming_id = match &tree.node(drag.id).kind {
            NodeKind::DraggableTabBar(bar) => bar.tabs.get(drag.current_index)?.id.clone(),
            _ => None,
        };
        let selection = target_bar.incoming_selection(incoming_id);
        let to_index = crate::widgets::draggable_tab_bar::transfer_insertion_index(
            &target_bar.tabs,
            &target_disp_opts,
            &target_vp_opts,
            view_col,
            over_body,
        );

        match drag.reorder_mode {
            DragReorderMode::Live => {
                let from_bar = drag
                    .bar_id
                    .clone()
                    .expect("can_transfer guarantees source bar_id");
                let to_bar = target_bar
                    .bar_id
                    .clone()
                    .expect("can_transfer guarantees target bar_id");
                let event = DraggableTabTransferEvent {
                    from_bar,
                    to_bar,
                    from: drag.current_index,
                    to: to_index,
                };
                let on_transfer = drag
                    .on_transfer
                    .clone()
                    .expect("can_transfer guarantees source on_transfer");

                drag.id = target_id;
                drag.bar_id = target_bar.bar_id.clone();
                drag.current_index = to_index;
                drag.pending_id = target_id;
                drag.pending_bar_id = target_bar.bar_id.clone();
                drag.pending_index = to_index;
                drag.pending_on_change = selection.clone();
                drag.on_transfer = target_bar.on_transfer.clone().or(drag.on_transfer);

                Some(DraggableTabBarDragStep {
                    drag,
                    event: Some(DraggableTabDragEvent::Transfer {
                        event,
                        on_transfer,
                        on_change: selection,
                    }),
                    dirty: true,
                })
            }
            DragReorderMode::OnDrop => {
                drag.pending_id = target_id;
                drag.pending_bar_id = target_bar.bar_id.clone();
                drag.pending_index = to_index;
                drag.pending_on_change = selection;
                Some(DraggableTabBarDragStep {
                    drag,
                    event: None,
                    dirty,
                })
            }
        }
    } else if target_id == drag.id {
        match drag.reorder_mode {
            DragReorderMode::Live => {
                // Without `on_reorder` the application never moves the tab, so the
                // payload index has to stay on the tab the application still has.
                if bar.on_reorder.is_none() {
                    return Some(DraggableTabBarDragStep {
                        drag,
                        event: None,
                        dirty,
                    });
                }
                let bar_disp_opts = bar.display_options();
                let bar_vp_opts = bar.viewport_options(target_inner.w as usize);
                let target = DraggableTabBar::adjacent_reorder_target_at_view_col(
                    &bar.tabs,
                    &bar_disp_opts,
                    &bar_vp_opts,
                    drag.current_index,
                    view_col,
                )
                .unwrap_or(drag.current_index);

                if target != drag.current_index {
                    let event = DraggableTabReorderEvent {
                        from: drag.current_index,
                        to: target,
                    };
                    drag.current_index = target;
                    drag.pending_id = drag.id;
                    drag.pending_bar_id = drag.bar_id.clone();
                    drag.pending_index = target;
                    Some(DraggableTabBarDragStep {
                        drag,
                        event: Some(DraggableTabDragEvent::Reorder(event)),
                        dirty: true,
                    })
                } else {
                    Some(DraggableTabBarDragStep {
                        drag,
                        event: None,
                        dirty,
                    })
                }
            }
            DragReorderMode::OnDrop => {
                let bar_disp_opts_ondrop = bar.display_options();
                let bar_vp_opts_ondrop = bar.viewport_options(target_inner.w as usize);
                if bar.on_reorder.is_some()
                    && let Some(target) =
                        crate::widgets::draggable_tab_bar::reorder_target_at_view_col_with_options(
                            &bar.tabs,
                            &bar_disp_opts_ondrop,
                            &bar_vp_opts_ondrop,
                            view_col,
                            drag.current_index,
                        )
                {
                    drag.pending_id = drag.id;
                    drag.pending_bar_id = drag.bar_id.clone();
                    drag.pending_index = target;
                }
                Some(DraggableTabBarDragStep {
                    drag,
                    event: None,
                    dirty,
                })
            }
        }
    } else {
        Some(DraggableTabBarDragStep {
            drag,
            event: None,
            dirty,
        })
    }
}

/// Compute the buffer-space rect of a single tab for snapshot preview.
fn compute_tab_snapshot_anchor(
    tree: &NodeTree,
    bar_id: NodeId,
    tab_index: usize,
) -> Option<crate::style::Rect> {
    if !tree.is_valid(bar_id) {
        return None;
    }
    let node = tree.node(bar_id);
    let NodeKind::DraggableTabBar(bar) = &node.kind else {
        return None;
    };
    // A bar that turned its drag preview off draws no floating copy of the dragged tab.
    if !bar.drag_preview {
        return None;
    }
    let inner = node.rect.inner(bar.border, bar.padding);
    if inner.w == 0 || inner.h == 0 {
        return None;
    }
    let disp_opts = bar.display_options();
    let vp_opts = bar.viewport_options(inner.w as usize);
    let layout = DraggableTabBar::viewport_layout(&bar.tabs, &disp_opts, &vp_opts);
    let vis = layout.visible_tabs.iter().find(|v| v.index == tab_index)?;
    let w = vis.end.saturating_sub(vis.start);
    if w == 0 {
        return None;
    }
    Some(crate::style::Rect {
        x: inner
            .x
            .saturating_add(vis.start.min(i16::MAX as usize) as i16),
        y: inner.y,
        w: w.min(u16::MAX as usize) as u16,
        h: inner.h.max(1),
    })
}

/// Synchronize `DraggableTabBarNode::pending_swap` on `tree` with an active tab drag, returning
/// whether the previewed swap changed.
pub(crate) fn sync_draggable_tab_bar_pending_swap(
    tree: &mut NodeTree,
    drag: &DraggableTabBarDrag,
) -> bool {
    if !tree.is_valid(drag.source_id) {
        return false;
    }
    let NodeKind::DraggableTabBar(bar) = &mut tree.node_mut(drag.source_id).kind else {
        return false;
    };
    let next = (drag.started
        && drag.reorder_mode == DragReorderMode::OnDrop
        && drag.pending_id == drag.source_id
        && drag.pending_index != drag.source_index
        && bar
            .tabs
            .get(drag.source_index)
            .is_some_and(crate::widgets::draggable_tab_bar::is_reorderable_tab)
        && bar
            .tabs
            .get(drag.pending_index)
            .is_some_and(crate::widgets::draggable_tab_bar::is_reorderable_tab))
    .then_some((drag.source_index, drag.pending_index));
    let changed = bar.pending_swap != next;
    bar.pending_swap = next;
    changed
}

/// Clear `DraggableTabBarNode::pending_swap` on `bar_id`, returning whether a swap was cleared.
pub(crate) fn clear_draggable_tab_bar_pending_swap(tree: &mut NodeTree, bar_id: NodeId) -> bool {
    if !tree.is_valid(bar_id) {
        return false;
    }
    let NodeKind::DraggableTabBar(bar) = &mut tree.node_mut(bar_id).kind else {
        return false;
    };
    bar.pending_swap.take().is_some()
}

/// Resolve final reorder event when drag ends.
pub(crate) fn finish_draggable_tab_bar_drag(
    drag: DraggableTabBarDrag,
) -> Option<DraggableTabDragEvent> {
    if !drag.started {
        return None;
    }

    match drag.reorder_mode {
        DragReorderMode::Live => None,
        DragReorderMode::OnDrop => {
            if drag.pending_id == drag.source_id {
                if drag.pending_index != drag.source_index {
                    Some(DraggableTabDragEvent::Reorder(DraggableTabReorderEvent {
                        from: drag.source_index,
                        to: drag.pending_index,
                    }))
                } else {
                    None
                }
            } else if let (Some(from_bar), Some(to_bar), Some(on_transfer)) = (
                drag.source_bar_id.clone(),
                drag.pending_bar_id.clone(),
                drag.on_transfer.clone(),
            ) {
                Some(DraggableTabDragEvent::Transfer {
                    event: DraggableTabTransferEvent {
                        from_bar,
                        to_bar,
                        from: drag.source_index,
                        to: drag.pending_index,
                    },
                    on_transfer,
                    on_change: drag.pending_on_change,
                })
            } else {
                None
            }
        }
    }
}

/// Deliver a drop to a target resolved at the release coordinates.
///
/// Returns false when nothing compatible is under the pointer.
fn deliver_resolved_tab_drop(
    tree: &mut NodeTree,
    target_id: Option<NodeId>,
    x: u16,
    y: u16,
    payload: Arc<dyn DragPayload>,
) -> bool {
    let Some(target_id) = target_id else {
        return false;
    };
    if !tree.is_valid(target_id) {
        return false;
    }
    let rect = tree.node(target_id).rect;
    let (local_x, local_y) = rect.local_point(x, y);
    let NodeKind::DropTarget(target) = &mut tree.node_mut(target_id).kind else {
        return false;
    };
    target.dnd_highlighted = false;
    if let Some(cb) = &target.on_drop {
        cb.emit(DropEvent {
            keyboard_insertion: None,
            x,
            y,
            local_x,
            local_y,
            local_width: rect.w,
            local_height: rect.h,
            payload: payload.clone(),
        });
    }
    if let Some(cb) = &target.on_drag_leave {
        cb.emit(DragLeaveEvent { payload });
    }
    true
}

/// The bar currently holding the dragged tab, when that tab can still be dropped.
///
/// Same predicates as [`handle_draggable_tab_bar_drag`]: the node is still that bar, it is
/// enabled, and `current_index` still names a reorderable tab.
fn dragged_tab_can_be_released(tree: &NodeTree, drag: &DraggableTabBarDrag) -> bool {
    if !tree.is_valid(drag.id) {
        return false;
    }
    let NodeKind::DraggableTabBar(bar) = &tree.node(drag.id).kind else {
        return false;
    };
    !bar.disabled
        && bar
            .tabs
            .get(drag.current_index)
            .is_some_and(crate::widgets::draggable_tab_bar::is_reorderable_tab)
}

/// Complete a [`DraggableTabBar`] drag on mouse release, delivering either a [`DropTarget`]
/// drop or a deferred `OnDrop` reorder/transfer, followed by `on_drag_end`.
///
/// A reconcile can remove the holding bar or the dragged tab before this release, with no
/// further pointer move. That release cancels instead of delivering a stale payload.
pub(crate) fn release_draggable_tab_bar_drag(
    tree: &mut NodeTree,
    drag: DraggableTabBarDrag,
    x: u16,
    y: u16,
) -> bool {
    if !dragged_tab_can_be_released(tree, &drag) {
        return cancel_draggable_tab_bar_drag(tree, drag);
    }

    let was_started = drag.started;
    let swap_cleared = clear_draggable_tab_bar_pending_swap(tree, drag.source_id);
    let on_drag_end = latest_on_drag_end(tree, &drag);
    let mut end_bar_id = drag.bar_id.clone();
    let mut end_index = drag.current_index;
    let mut handled = false;

    // Resolve again at the release coordinates. The hover recorded on the last
    // move can be disabled, covered, moved, or no longer compatible, and a zone
    // mounted by `on_drag_start` is not visible until a later frame.
    let payload = draggable_tab_drag_payload(&drag);
    let resolved = if was_started {
        resolve_draggable_tab_drop_target(tree, x, y, drag.drag_group.as_ref(), payload.as_ref())
    } else {
        None
    };
    if drag.hovered_drop_target != resolved
        && let Some(old) = drag.hovered_drop_target
    {
        set_drop_target_highlighted(tree, old, false);
        emit_drop_target_leave(tree, old, &payload);
    }

    if deliver_resolved_tab_drop(tree, resolved, x, y, payload) {
        handled = true;
    } else if let Some(event) = finish_draggable_tab_bar_drag(drag.clone()) {
        match event {
            DraggableTabDragEvent::Reorder(event) => {
                if tree.is_valid(drag.source_id)
                    && let NodeKind::DraggableTabBar(node) = &tree.node(drag.source_id).kind
                    && let Some(cb) = &node.on_reorder
                {
                    end_index = event.to;
                    cb.emit(event);
                    handled = true;
                }
            }
            DraggableTabDragEvent::Transfer {
                event,
                on_transfer,
                on_change,
            } => {
                end_bar_id = Some(event.to_bar.clone());
                end_index = event.to;
                let selected = event.to;
                on_transfer.emit(event);
                if let Some(on_change) = on_change {
                    on_change.emit(TabsEvent { index: selected });
                }
                handled = true;
            }
        }
    }

    if was_started && let Some(cb) = on_drag_end {
        cb.emit(DraggableTabDragEndEvent {
            bar_id: end_bar_id,
            index: end_index,
            cancelled: false,
        });
        handled = true;
    }

    handled || was_started || swap_cleared
}

/// Auto-scroll a [`DraggableTabBar`] when a dragged tab hovers near its horizontal edge.
pub(crate) fn scroll_draggable_tab_bar_drag_edge(
    tree: &mut NodeTree,
    x: u16,
    y: u16,
    drag_state: &DraggableTabBarDrag,
) -> bool {
    if !drag_state.started && x.abs_diff(drag_state.start_x) < drag_state.threshold {
        return false;
    }

    let target_id = tree
        .hit_test(x as i16, y as i16)
        .filter(|id| tree.is_valid(*id))
        .and_then(|id| match &tree.node(id).kind {
            NodeKind::DraggableTabBar(_) => Some(id),
            _ => None,
        })
        .unwrap_or(drag_state.id);

    if !tree.is_valid(target_id) {
        return false;
    }

    let next_offset = {
        let target_node = tree.node(target_id);
        let NodeKind::DraggableTabBar(target_bar) = &target_node.kind else {
            return false;
        };

        if target_bar.tabs.is_empty() {
            return false;
        }

        let target_inner = target_node
            .rect
            .inner(target_bar.border, target_bar.padding);
        if target_inner.w == 0 || target_inner.h == 0 {
            return false;
        }
        let y_dist = ((y as i16) - target_inner.y).unsigned_abs();
        let y_tolerance = target_inner.h.max(1) + 2;
        if y_dist >= y_tolerance {
            return false;
        }

        let max_col = target_inner.w.saturating_sub(1) as usize;
        let rel = (x as i32).saturating_sub(target_inner.x as i32);
        let view_col = rel.clamp(0, max_col as i32) as usize;

        let drag_disp_opts = target_bar.display_options();
        let drag_vp_opts = target_bar.viewport_options(target_inner.w as usize);
        let layout =
            DraggableTabBar::viewport_layout(&target_bar.tabs, &drag_disp_opts, &drag_vp_opts);

        let edge_margin = 2usize.min(max_col);
        let step_right = if view_col <= edge_margin && layout.hidden_left > 0 {
            Some(false)
        } else if view_col >= max_col.saturating_sub(edge_margin) && layout.hidden_right > 0 {
            Some(true)
        } else {
            None
        };

        let Some(step_right) = step_right else {
            return false;
        };

        let next = DraggableTabBar::scroll_offset_for_step(
            &target_bar.tabs,
            &drag_disp_opts,
            &drag_vp_opts,
            step_right,
            crate::widgets::draggable_tab_bar::TAB_SCROLL_STEP_CHARS,
        );

        (next != target_bar.scroll_offset).then_some(next)
    };

    let Some(next_offset) = next_offset else {
        return false;
    };

    if let NodeKind::DraggableTabBar(node) = &mut tree.node_mut(target_id).kind {
        node.scroll_offset = next_offset;
        node.scroll_override = Some(next_offset);
        true
    } else {
        false
    }
}

/// Tell the bar that started tab drag `drag` that the pointer is outside the window.
pub(crate) fn report_draggable_tab_outside(tree: &NodeTree, drag: &DraggableTabBarDrag) {
    if tree.is_valid(drag.source_id)
        && let NodeKind::DraggableTabBar(bar) = &tree.node(drag.source_id).kind
        && let Some(cb) = &bar.on_drag_outside
    {
        cb.emit(crate::widgets::DraggableTabDragOutsideEvent {
            bar_id: drag.bar_id.clone(),
            index: drag.current_index,
        });
    }
}

/// Cancel an active [`DraggableTabBar`] drag (for example via Escape or a host drag handoff).
pub(crate) fn cancel_draggable_tab_bar_drag(
    tree: &mut NodeTree,
    drag: DraggableTabBarDrag,
) -> bool {
    let was_started = drag.started;
    let swap_cleared = clear_draggable_tab_bar_pending_swap(tree, drag.source_id);
    let on_drag_end = latest_on_drag_end(tree, &drag);
    let had_drop_target = drag.hovered_drop_target.is_some();

    if let Some(target_id) = drag.hovered_drop_target {
        let payload = draggable_tab_drag_payload(&drag);
        set_drop_target_highlighted(tree, target_id, false);
        emit_drop_target_leave(tree, target_id, &payload);
    }

    if was_started && let Some(cb) = on_drag_end {
        cb.emit(DraggableTabDragEndEvent {
            bar_id: drag.bar_id,
            index: drag.current_index,
            cancelled: true,
        });
    }

    was_started || swap_cleared || had_drop_target
}

/// Handle textarea mouse drag selection.
#[allow(clippy::type_complexity)]
pub(crate) fn handle_textarea_drag(
    tree: &NodeTree,
    x: u16,
    y: u16,
    id: NodeId,
    anchor: usize,
) -> Option<(
    Arc<str>,
    usize,
    Option<usize>,
    Option<Callback<crate::widgets::TextAreaEvent>>,
    bool,
)> {
    if !tree.is_valid(id) {
        return None;
    }

    let node = tree.node(id);
    match &node.kind {
        NodeKind::TextArea(ta) => {
            let inner = node.rect.inner(ta.border, ta.padding);

            let parent_v_edge = tree.parent_frame_integrated_v_edge(id).unwrap_or(false);
            let parent_h_edge = tree.parent_frame_integrated_h_edge(id).unwrap_or(false);

            let scrollbar_over_border = ta.scrollbar
                && matches!(ta.scrollbar_variant, ScrollbarVariant::Integrated)
                && (ta.border || parent_v_edge);
            let h_scrollbar_over_border = ta.h_scrollbar
                && matches!(ta.h_scrollbar_variant, ScrollbarVariant::Integrated)
                && (ta.border || parent_h_edge);

            if inner.w == 0 || inner.h == 0 {
                return None;
            }

            let sentinel = crate::widgets::sentinel_info_for(
                ta.image_mode,
                ta.images.len(),
                &ta.image_placeholder,
                &ta.sentinels,
            );
            let visual_lines = {
                let (sentinel_ph_width, sentinel_count) = sentinel
                    .as_ref()
                    .and_then(|si| si.image.map(|(_, _, pw)| (pw, ta.images.len())))
                    .unwrap_or((0, 0));
                let custom_sentinel_hash: u64 = {
                    use std::hash::{Hash, Hasher};
                    let mut h = rustc_hash::FxHasher::default();
                    if let Some(si) = sentinel.as_ref()
                        && let Some((_, _, ref widths, _)) = si.custom
                    {
                        widths.hash(&mut h);
                    }
                    h.finish()
                };
                let key = crate::widgets::make_text_area_visual_key(
                    ta.content_hash,
                    crate::widgets::hash_peer_source_lines(ta.peer_source_lines.as_ref()),
                    crate::widgets::TextAreaVisualKeyArgs {
                        inner_w: inner.w,
                        wrap: ta.wrap,
                        line_numbers: ta.line_numbers,
                        min_line_number_width: ta.min_line_number_width,
                        scrollbar: ta.scrollbar,
                        scrollbar_over_border,
                        scrollbar_gap: ta.scrollbar_gap,
                        read_only: ta.read_only,
                        cursor: ta.cursor,
                        tab_stop: ta.tab_display_width,
                        sentinel_ph_width,
                        sentinel_count,
                        custom_sentinel_hash,
                        virtual_text_hash: crate::widgets::text_area_virtual_text_hash(
                            &ta.virtual_texts,
                        ),
                        gutter_col_width: ta.gutter_col_width,
                        gutter_gap: ta.gutter_gap,
                        #[cfg(feature = "diff-view")]
                        split_wrap_pane_widths: if let (Some(sync), Some(side)) =
                            (&ta.split_wrap_sync, ta.split_wrap_side)
                        {
                            crate::widgets::split_wrap_pane_widths(sync, side)
                        } else {
                            None
                        },
                        #[cfg(feature = "diff-view")]
                        split_wrap_scrollbar_cols: ta
                            .split_wrap_sync
                            .as_ref()
                            .map(crate::widgets::split_wrap_scrollbar_cols_pair),
                        #[cfg(feature = "diff-view")]
                        split_wrap_layout_pass: ta
                            .split_wrap_sync
                            .as_ref()
                            .map(crate::widgets::split_wrap_layout_pass)
                            .unwrap_or(0),
                    },
                );
                ta.visual_cache.get_lines(&key)
            };
            let new_cursor = crate::app::input::text::textarea_cursor_from_coords(
                crate::app::input::text::TextAreaCursorParams {
                    value: ta.value.as_ref(),
                    current_cursor: ta.cursor,
                    coords: crate::app::input::text::TextAreaCursorCoords {
                        x,
                        y,
                        inner,
                        clamp_to_inner: false,
                    },
                    layout: crate::app::input::text::TextAreaCursorLayout {
                        line_numbers: ta.line_numbers,
                        min_line_number_width: ta.min_line_number_width,
                        wrap: ta.wrap,
                        scroll_offset: ta.scroll_offset,
                        scrollbar: ta.scrollbar,
                        scrollbar_variant: ta.scrollbar_variant,
                        scrollbar_gap: ta.scrollbar_gap,
                        scrollbar_over_border,
                        h_scrollbar: ta.h_scrollbar,
                        h_scrollbar_variant: ta.h_scrollbar_variant,
                        h_scrollbar_over_border,
                        max_line_width: ta.max_line_width,
                        h_scroll_offset: ta.h_scroll_offset,
                        tab_stop: ta.tab_display_width as usize,
                        gutter_col_width: ta.gutter_col_width,
                        gutter_gap: ta.gutter_gap,
                        logical_lines_count: ta.geometry.total_logical_lines,
                    },
                    read_only: ta.read_only,
                    sentinel,
                    visual_lines,
                    virtual_texts: &ta.virtual_texts,
                },
            );

            Some((
                ta.value.clone(),
                new_cursor,
                Some(anchor),
                ta.on_change.clone(),
                ta.read_only,
            ))
        }
        _ => None,
    }
}

/// Handle input mouse drag selection.
#[allow(clippy::type_complexity)]
pub(crate) fn handle_input_drag(
    tree: &NodeTree,
    x: u16,
    id: NodeId,
    anchor: usize,
) -> Option<(
    Arc<str>,
    usize,
    Option<usize>,
    Option<Callback<InputEvent>>,
    bool,
)> {
    if !tree.is_valid(id) {
        return None;
    }

    let node = tree.node(id);
    match &node.kind {
        NodeKind::Input(input_node) => {
            let inner = input_node.geometry(node.rect).content;

            if inner.is_empty() {
                return None;
            }

            let new_cursor = crate::app::input::text::input_cursor_from_coords(
                &input_node.value,
                input_node.prefix.as_deref(),
                x,
                input_node.cursor,
                inner,
            );

            Some((
                input_node.value.clone(),
                new_cursor,
                Some(anchor),
                input_node.on_change.clone(),
                input_node.read_only,
            ))
        }
        _ => None,
    }
}

/// Handle hex area mouse drag selection.
pub(crate) fn handle_hex_area_drag(
    tree: &NodeTree,
    x: u16,
    y: u16,
    id: NodeId,
    anchor: usize,
) -> bool {
    if !tree.is_valid(id) {
        return false;
    }

    let node = tree.node(id);
    let NodeKind::HexArea(hex) = &node.kind else {
        return false;
    };
    if hex.disabled || hex.bytes.is_empty() {
        return false;
    }

    let Some(hit) = hex.pointer_hit(node.rect, x, y) else {
        return false;
    };

    let cursor = hit.index;
    let anchor_opt = Some(anchor.min(hex.bytes.len().saturating_sub(1)));
    if cursor == hex.cursor && anchor_opt == hex.anchor {
        return false;
    }

    if let Some(cb) = hex.on_cursor_change.clone() {
        cb.emit(crate::widgets::HexAreaCursorEvent {
            cursor,
            anchor: anchor_opt,
        });
    }

    true
}

/// A document selection endpoint in source cells. A shaped hit also
/// identifies the logical half of the source cell under the pointer.
#[derive(Clone, Copy)]
pub(crate) struct DocumentPointer {
    pub x: u16,
    pub y: u16,
    pub trailing: Option<bool>,
}

/// Resolve a flattened document byte cursor from viewport coordinates.
pub(crate) fn document_view_cursor_from_coords(
    tree: &NodeTree,
    pointer: DocumentPointer,
    id: NodeId,
) -> Option<usize> {
    let DocumentPointer { x, y, trailing } = pointer;
    if !tree.is_valid(id) {
        return None;
    }

    let node = tree.node(id);
    let NodeKind::DocumentView(doc) = &node.kind else {
        return None;
    };

    let rect = node.rect;
    let inner = rect.inner(doc.border, doc.padding);
    let cl = doc.content_layout(inner);

    if cl.content_width == 0 || cl.content_height == 0 {
        return Some(doc.selection_cursor.min(doc.visual_cache.flat_text.len()));
    }

    let content_x = cl.content_x;
    let content_y = cl.content_y;
    let content_w = cl.content_width;
    let content_h = cl.content_height;
    let max_x = content_x.saturating_add(content_w.saturating_sub(1) as i16);
    let max_y = content_y.saturating_add(content_h.saturating_sub(1) as i16);

    // Extend selection beyond viewport when dragging out of bounds.
    let above = (y as i16) < content_y;
    let below = (y as i16) > max_y;
    let left_of_content = (x as i16) < content_x;

    if above {
        return Some(0);
    }

    if below {
        return Some(doc.visual_cache.flat_text.len());
    }

    let clamped_x = (x as i16).clamp(content_x, max_x);
    let clamped_y = (y as i16).clamp(content_y, max_y);

    let visual_idx = if above {
        0
    } else {
        let rel_y = clamped_y.saturating_sub(content_y) as usize;
        doc.scroll_offset.saturating_add(rel_y)
    };
    if visual_idx >= doc.visual_cache.line_texts.len() {
        return Some(doc.visual_cache.flat_text.len());
    }

    let rel_x = clamped_x.saturating_sub(content_x).max(0) as usize;
    let visual_col = if left_of_content {
        0
    } else if !doc.wrap {
        rel_x.saturating_add(doc.h_scroll_offset)
    } else {
        rel_x
    };
    let line_text = doc.visual_cache.line_texts[visual_idx].as_ref();
    let vline = doc.visual_cache.lines.get(visual_idx)?;
    if matches!(&vline.kind, VisualLineKind::SourceBlockRow { .. }) {
        let line_start = doc
            .visual_cache
            .line_starts
            .get(visual_idx)
            .copied()
            .unwrap_or(0);
        let line_len = doc
            .visual_cache
            .line_lengths
            .get(visual_idx)
            .copied()
            .unwrap_or(0);
        return Some(if visual_col == 0 {
            line_start
        } else {
            line_start.saturating_add(line_len)
        });
    }
    let byte_in_line = if trailing.is_some()
        && !left_of_content
        && matches!(vline.kind, VisualLineKind::Text { .. })
    {
        crate::utils::spans::byte_at_display_hit(line_text, visual_col, trailing)
    } else {
        crate::widgets::document_view::node::document_view_byte_in_line_from_visual_col(
            line_text, vline, visual_col,
        )
    };

    let line_start = doc
        .visual_cache
        .line_starts
        .get(visual_idx)
        .copied()
        .unwrap_or(0);
    Some(line_start.saturating_add(byte_in_line))
}
