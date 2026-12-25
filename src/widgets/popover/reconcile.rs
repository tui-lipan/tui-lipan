use crate::core::component::FocusContext;
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::{ElementReconcile, OverlayState, ReconcileCtx, reconcile_element};
use crate::overlay::OverlayScope;
use crate::style::Rect;
use crate::widgets::popover::TriggerSemantics;
use crate::widgets::popover::layout::{resolve_local_popover_rect, resolve_popover_rect};
use crate::widgets::popover::node::PopoverNode;

pub(crate) fn reconcile_popover(
    tree: &mut NodeTree,
    epoch: u32,
    id: NodeId,
    popover: &super::Popover,
    rect: Rect,
    focus: Option<&FocusContext>,
    overlay_state: &mut OverlayState,
) -> NodeId {
    let animation = if tree.motion.full() {
        reconcile_animation(&tree.node(id).kind, popover)
    } else {
        None
    };
    let old_children = {
        let node = tree.node_mut(id);
        node.rect = rect;
        node.kind = NodeKind::Popover(PopoverNode {
            trigger: Box::new(NodeId::INVALID),
            content: Box::new(NodeId::INVALID),
            on_close: popover.on_close.clone(),
            open: popover.open,
            animation,
            chrome: popover.chrome,
            committed: popover.committed.clone(),
            trigger_semantics: popover.trigger_semantics,
            description: (popover.trigger_semantics == TriggerSemantics::Describes)
                .then(|| popover.content.descriptive_text())
                .flatten(),
            scope: popover.scope,
            capture_focus: popover.capture_focus,
            capture_pointer: popover.capture_pointer,
            auto_focus: popover.auto_focus,
            close_on_escape: popover.close_on_escape,
            preserve_selection: popover.preserve_selection,
            desired_bottom: 0,
        });
        std::mem::take(&mut node.children)
    };

    let reuse_trigger = old_children.first().copied();
    let reuse_content = old_children.get(1).copied();

    let mut new_children = Vec::with_capacity(2);

    let trigger_id = reconcile_element(
        &mut ReconcileCtx {
            tree,
            epoch,
            focus,
            overlay_state,
        },
        ElementReconcile {
            reuse: reuse_trigger,
            parent: Some(id),
            el: &popover.trigger,
            rect,
        },
    );
    new_children.push(trigger_id);

    let mut content_rect = None;
    let mut desired_bottom = 0u16;
    let (effective_open, anchor_trigger_rect) = if popover.open {
        if popover.anchor_table_cursor {
            match table_cursor_rect(tree, trigger_id, overlay_state.bounds) {
                Some(cell) => (true, cell),
                None => {
                    // A record that is still loading may return to view, so an open editor
                    // hides and keeps its draft.
                    let loading = matches!(&tree.node(trigger_id).kind,
                        NodeKind::Table(table) if table.selection_is_loading());
                    if !loading && let Some(cb) = &popover.on_close {
                        cb.emit(());
                    }
                    (false, tree.node(trigger_id).rect)
                }
            }
        } else if let Some(item_idx) = popover.anchor_list_item {
            match resolve_anchored_list_item_rect(tree, trigger_id, item_idx) {
                Some(row_rect) => (true, row_rect),
                None => {
                    if let Some(cb) = &popover.on_anchor_hidden {
                        cb.emit(());
                    }
                    (false, tree.node(trigger_id).rect)
                }
            }
        } else {
            (true, tree.node(trigger_id).rect)
        }
    } else {
        (false, tree.node(trigger_id).rect)
    };

    if effective_open {
        if let Some(content) = reuse_content.filter(|id| tree.is_valid(*id)) {
            crate::widgets::containers::exit_retention::revive(tree, content);
        }
        let (bounds, resolved) = match popover.scope {
            OverlayScope::RootPortal => (
                overlay_state.bounds,
                resolve_popover_rect(popover, anchor_trigger_rect, overlay_state.bounds),
            ),
            OverlayScope::Local => (
                overlay_state.local_host_bounds,
                resolve_local_popover_rect(
                    popover,
                    anchor_trigger_rect,
                    overlay_state.local_host_bounds,
                ),
            ),
        };
        if popover.scope == OverlayScope::RootPortal {
            let desired = overlay_state.popover_expand_bounds.map_or(resolved, |max| {
                resolve_popover_rect(popover, anchor_trigger_rect, max)
            });
            desired_bottom =
                (i32::from(desired.y) + i32::from(desired.h)).clamp(0, i32::from(u16::MAX)) as u16;
        }

        let prev_constraint_avail = overlay_state.constraint_avail.replace((bounds.w, bounds.h));
        let prev_local_host_bounds = if popover.scope == OverlayScope::RootPortal {
            Some(overlay_state.reset_local_host_bounds())
        } else if resolved.is_empty() {
            Some(overlay_state.push_local_host_clip(resolved))
        } else {
            None
        };
        let content_id = reconcile_element(
            &mut ReconcileCtx {
                tree,
                epoch,
                focus,
                overlay_state,
            },
            ElementReconcile {
                reuse: reuse_content,
                parent: Some(id),
                el: &popover.content,
                rect: resolved,
            },
        );
        if let Some(prev) = prev_local_host_bounds {
            overlay_state.local_host_bounds = prev;
        }
        overlay_state.constraint_avail = prev_constraint_avail;
        new_children.push(content_id);
        if matches!(popover.scope, OverlayScope::Local) {
            content_rect = Some(resolved);
        }
    }

    if let Some(content) = retain_closing_content(tree, id, popover, reuse_content, epoch) {
        if popover.scope == OverlayScope::RootPortal {
            let rect = tree.node(content).rect;
            desired_bottom =
                (i32::from(rect.y) + i32::from(rect.h)).clamp(0, i32::from(u16::MAX)) as u16;
        }
        new_children.push(content);
    }

    let trigger_rect = tree.node(new_children[0]).rect;
    let mut popover_rect = trigger_rect;
    if let Some(content_rect) = content_rect.filter(|rect| !rect.is_empty()) {
        let x1 = i32::from(trigger_rect.x).min(i32::from(content_rect.x));
        let y1 = i32::from(trigger_rect.y).min(i32::from(content_rect.y));
        let x2 = (i32::from(trigger_rect.x) + i32::from(trigger_rect.w))
            .max(i32::from(content_rect.x) + i32::from(content_rect.w));
        let y2 = (i32::from(trigger_rect.y) + i32::from(trigger_rect.h))
            .max(i32::from(content_rect.y) + i32::from(content_rect.h));
        popover_rect = Rect {
            x: x1.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            y: y1.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16,
            w: (x2 - x1).clamp(0, i32::from(u16::MAX)) as u16,
            h: (y2 - y1).clamp(0, i32::from(u16::MAX)) as u16,
        };
    }

    let node = tree.node_mut(id);
    node.children = new_children.clone();
    if let NodeKind::Popover(popover_node) = &mut node.kind {
        popover_node.open = effective_open;
        *popover_node.trigger = new_children[0];
        if new_children.len() > 1 {
            *popover_node.content = new_children[1];
        }
        popover_node.desired_bottom = desired_bottom;
    }

    node.rect = popover_rect;
    tree.note_kind_set(id);

    id
}

fn table_cursor_rect(tree: &NodeTree, id: NodeId, viewport: Rect) -> Option<Rect> {
    let node = tree.node(id);
    let NodeKind::Table(table) = &node.kind else {
        return None;
    };
    let row = table.selected?;
    let item = table.rows.get(row)?;
    let col = table.grid.cursor()?;
    if table.disabled
        || item.disabled
        || col >= item.cells.len()
        || item.role != crate::TableRowRole::Normal
    {
        return None;
    }
    let parent = tree.ancestor_frame_integrated_vscrollbar_x(node.parent);
    let mut cell = table
        .geometry(node.rect, parent)
        .visible_cell(table, row, col)
        .intersection(&viewport);
    let mut ancestor = node.parent;
    while let Some(parent) = ancestor {
        let n = tree.node(parent);
        cell = cell.intersection(&n.rect);
        ancestor = n.parent;
    }
    (!cell.is_empty()).then_some(cell)
}

fn resolve_anchored_list_item_rect(tree: &NodeTree, id: NodeId, item_idx: usize) -> Option<Rect> {
    let (list_rect, list_node) = find_descendant_list_node(tree, id)?;
    list_node.visible_item_rect(list_rect, item_idx)
}

fn find_descendant_list_node(
    tree: &NodeTree,
    id: NodeId,
) -> Option<(Rect, &crate::widgets::internal::ListNode)> {
    let node = tree.node(id);
    if let NodeKind::List(list) = &node.kind {
        return Some((node.rect, list));
    }
    for &child_id in &node.children {
        if let Some(found) = find_descendant_list_node(tree, child_id) {
            return Some(found);
        }
    }
    None
}

fn reconcile_animation(
    kind: &NodeKind,
    popover: &super::Popover,
) -> Option<crate::animation::VisibilityAnimationState> {
    popover
        .animation
        .as_ref()
        .filter(|_| popover.scope == OverlayScope::RootPortal)
        .map(|recipe| {
            let mut state = match kind {
                NodeKind::Popover(old) => old.animation.clone(),
                _ => None,
            }
            .unwrap_or_else(|| {
                crate::animation::VisibilityAnimationState::for_visibility(
                    recipe.clone(),
                    popover.open,
                )
            });
            state.set_visible(popover.open, recipe);
            state
        })
}

fn retain_closing_content(
    tree: &mut NodeTree,
    id: NodeId,
    popover: &super::Popover,
    reuse_content: Option<NodeId>,
    epoch: u32,
) -> Option<NodeId> {
    if !popover.open
        && let Some(content) = reuse_content.filter(|id| tree.is_valid(*id))
    {
        let retaining = matches!(&tree.node(id).kind, NodeKind::Popover(node)
            if node.animation.as_ref().is_some_and(|state| !state.exit_finished()));
        if retaining {
            let rect = tree.node(content).rect;
            crate::widgets::containers::exit_retention::adopt_exiting(
                tree, content, id, rect, epoch,
            );
            return Some(content);
        }
    }

    None
}
