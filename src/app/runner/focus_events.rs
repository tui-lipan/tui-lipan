use crate::app::focus_service;
use crate::core::component::Component;
use crate::core::nested::ComponentEvent;

use crate::app::input::focus_group::{self, FocusSeek};
use crate::core::node::NodeId;

use super::AppRunner;

impl<C: Component> AppRunner<C> {
    pub(super) fn reveal_focus(&mut self, dirty: &mut super::DirtyTracker) {
        if self.core.tree.hidden_focus.take().is_some() {
            self.core.focus.update_from_tree(
                &self.core.tree,
                self.focus.focused,
                self.focus.focused_key.as_ref(),
            );
            dirty.mark_full();
        }
    }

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
        let Some(dispatch) = self.core.tree.focus_group_dispatch() else {
            return false;
        };
        if !self.core.tree.is_valid(target) {
            return false;
        }
        let mut changed = false;
        let seek = self.core.tree.focus_seek.take();
        if matches!(seek, Some(FocusSeek::Step)) {
            self.layout_group_focus(None);
            return true;
        }
        if let Some(
            edge @ FocusSeek::Edge {
                group,
                scroll,
                end,
                wrap,
            },
        ) = seek
        {
            self.layout_group_focus(Some(edge));
            let tree = &self.core.tree;
            if !tree.is_valid(scroll) || !tree.is_valid(group) {
                return true;
            }
            let landed = (dispatch.landed_item)(tree, group, scroll, end);
            if wrap && landed.is_none_or(|(leaf, _)| before == Some(leaf)) {
                // Both probes are private: a failed wrap must not publish
                // a scroll or leave the viewport at the opposite end.
                self.layout_group_focus(Some(FocusSeek::Edge {
                    group,
                    scroll,
                    end: !end,
                    wrap: true,
                }));
                return true;
            }
            if wrap {
                focus_group::publish_wrap(&mut self.core.tree, group, scroll);
            }
            let Some((leaf, item)) = landed else {
                return true;
            };
            target = leaf;
            self.set_focus(leaf);
            if before != Some(leaf) {
                focus_group::report_move(&self.core.tree, group, item);
            }
            changed = true;
        } else if before != Some(target)
            && let Some(seek @ FocusSeek::Key { group, .. }) =
                (dispatch.entry_seek)(&self.core.tree, before, target)
        {
            self.layout_group_focus(Some(seek));
            if let Some(leaf) = (dispatch.entry)(&self.core.tree, group, None) {
                target = leaf;
                self.set_focus(leaf);
            }
            changed = true;
        }
        if focus_group::has_ancestor_group(&self.core.tree, target)
            && (dispatch.reveal)(&mut self.core.tree, target)
        {
            self.layout_group_focus(None);
            changed = true;
        }
        changed
    }

    pub(crate) fn notify_focus_change(&mut self) {
        if self.core.tree.hidden_focus != self.focus.focused {
            self.core.tree.hidden_focus = None;
        }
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
            if let Some(id) = self.focus.focused
                && self.core.tree.is_valid(id)
                && let crate::core::node::NodeKind::Input(input) =
                    &mut self.core.tree.node_mut(id).kind
            {
                input.selected_without_focus = false;
            }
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
