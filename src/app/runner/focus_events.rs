use crate::app::focus_service;
use crate::core::component::Component;
use crate::core::nested::ComponentEvent;

use super::AppRunner;

impl<C: Component> AppRunner<C> {
    pub(crate) fn notify_focus_change(&mut self) {
        self.drag
            .reconcile_keyboard_drag(&mut self.core.tree, self.focus.focused);
        if let Some(change) = focus_service::notify_focus_change(
            &self.core.tree,
            self.focus.focused,
            &mut self.focus.last_notified,
        ) {
            // A pointer press must not move its target before button-up.
            if let Some(id) = self.focus.focused
                && self.mouse.left_down_node.is_none()
                && self.core.tree.is_valid(id)
            {
                crate::app::input::handlers::diagram::reveal_focus(&mut self.core.tree, id);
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
