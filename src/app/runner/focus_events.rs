use crate::app::focus_service;
use crate::core::component::Component;
use crate::core::nested::ComponentEvent;

use crate::app::input::focus_group::{self, FocusSeek};
use crate::core::node::{NodeId, NodeKind};

use super::AppRunner;

impl<C: Component> AppRunner<C> {
    /// Finish the move before another key, focus notifications or a paint can see
    /// an intermediate row. Reuse the cached tree and the normal lazy refill loop.
    fn layout_group_focus(&mut self, seek: Option<FocusSeek>) {
        self.core.tree.focus_seek = seek;
        let bounds = self.core.ctx.viewport();
        let settled = self.core.reconcile_cached_element(
            bounds,
            self.focus.focused,
            self.focus.focused_key.as_ref(),
            self.mouse.hovered,
        );
        self.core.tree.focus_seek = None;
        if !settled {
            self.core.ctx.request_full_repaint();
        }
    }

    pub(super) fn settle_group_focus(&mut self, before: Option<NodeId>) -> bool {
        let Some(mut target) = self.focus.focused else {
            return false;
        };
        if !self.core.tree.has_focus_groups() || !self.core.tree.is_valid(target) {
            return false;
        }
        let mut changed = false;
        if let Some(FocusSeek::Row {
            group,
            scroll,
            mut index,
            backwards,
        }) = self.core.tree.focus_seek.take()
        {
            loop {
                self.layout_group_focus(Some(FocusSeek::Row {
                    group,
                    scroll,
                    index,
                    backwards,
                }));
                let tree = &self.core.tree;
                if !tree.is_valid(scroll) || !tree.is_valid(group) {
                    return true;
                }
                if let Some((leaf, item)) =
                    focus_group::landed_item(tree, group, scroll, index, backwards)
                {
                    target = leaf;
                    self.set_focus(leaf);
                    if before != Some(leaf) {
                        focus_group::report_move(&self.core.tree, group, item);
                    }
                    break;
                }
                let NodeKind::ScrollView(sv) = &tree.node(scroll).kind else {
                    return true;
                };
                let Some(rows) = &sv.focus_rows else { break };
                let next = if backwards {
                    rows.indices
                        .first()
                        .and_then(|i| i.checked_sub(1))
                        .filter(|&i| i < index)
                } else {
                    rows.indices
                        .last()
                        .map(|i| i + 1)
                        .filter(|&i| i > index && i < rows.count)
                };
                let Some(next) = next else { break };
                index = next;
            }
            changed = true;
        } else if before != Some(target)
            && let Some(seek @ FocusSeek::Key { group, .. }) =
                focus_group::entry_seek(&self.core.tree, before, target)
        {
            self.layout_group_focus(Some(seek));
            if let Some(leaf) = focus_group::resolve_group_entry(&self.core.tree, group, None) {
                target = leaf;
                self.set_focus(leaf);
            }
            changed = true;
        }
        if focus_group::has_ancestor_group(&self.core.tree, target)
            && focus_group::reveal_in_ancestor_scroll_views(&mut self.core.tree, target)
        {
            self.layout_group_focus(None);
            changed = true;
        }
        changed
    }

    pub(crate) fn notify_focus_change(&mut self) {
        self.core.tree.record_focus_group_memory(self.focus.focused);
        self.drag
            .reconcile_keyboard_drag(&mut self.core.tree, self.focus.focused);
        let previous_cursor = self
            .focus
            .last_notified
            .as_mut()
            .and_then(|f| f.diagram_cursor.take());
        let change = focus_service::notify_focus_change(
            &self.core.tree,
            self.focus.focused,
            &mut self.focus.last_notified,
        );
        // A pointer press must not move its target before button-up.
        if self.mouse.left_down_node.is_none()
            && let Some(focus) = &self.focus.last_notified
            && focus.diagram_cursor.is_some()
            && (change.is_some() || previous_cursor != focus.diagram_cursor)
        {
            crate::app::input::handlers::diagram::reveal_focus(&mut self.core.tree, focus.id);
        }
        if let Some(change) = change {
            self.core.focus.update_from_tree(
                &self.core.tree,
                self.focus.focused,
                self.focus.focused_key.as_ref(),
            );
            self.core
                .broadcast_component_event(ComponentEvent::Focus(&change));
        }
    }
}
