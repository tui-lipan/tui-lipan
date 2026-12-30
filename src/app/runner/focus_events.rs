use crate::app::focus_service;
use crate::core::component::Component;
use crate::core::nested::ComponentEvent;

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

    pub(crate) fn notify_focus_change(&mut self) {
        if self.core.tree.hidden_focus != self.focus.focused {
            self.core.tree.hidden_focus = None;
        }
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
