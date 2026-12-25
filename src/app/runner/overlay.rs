use crate::app::focus_service::{self, OverlayKey};
use crate::app::input::focus::FocusDirection;
use crate::clipboard::ClipboardHandle;
use crate::core::component::Component;
use crate::core::event::{KeyMods, MouseButton};
use crate::core::node::{OverlayClick, OverlayRoot};

use super::AppRunner;

impl<C: Component> AppRunner<C> {
    pub(crate) fn handle_overlay_click(
        &mut self,
        button: MouseButton,
        x: u16,
        y: u16,
        mods: KeyMods,
    ) -> bool {
        let Some((overlay, action)) = self
            .core
            .tree
            .overlay_click_at(button, x as i16, y as i16, mods)
            .map(|(overlay, action)| (overlay.clone(), action))
        else {
            return false;
        };
        match action {
            OverlayClick::Copy => {
                if let Some(text) = overlay.copy_text.as_deref() {
                    self.copy_overlay_text(&overlay, text);
                }
            }
            OverlayClick::Activate => self.activate_overlay(&overlay),
            OverlayClick::Dismiss => return self.dismiss_overlay(&overlay),
            OverlayClick::Block => {}
        }
        true
    }

    fn activate_overlay(&mut self, overlay: &OverlayRoot) {
        if overlay.layer == crate::overlay::OverlayLayer::Toast
            && let Some(id) = overlay.overlay_id
        {
            self.core.ctx.toast().activate(id);
            return;
        }
        if overlay.dismiss_policy.dismiss_on_click_inside() && !self.dismiss_overlay(overlay) {
            return;
        }
        if let Some(callback) = &overlay.on_click {
            callback.emit(());
        }
    }

    fn copy_overlay_text(&self, overlay: &OverlayRoot, text: &str) {
        let clipboard = ClipboardHandle::new(
            self.clipboard.clone(),
            self.core.ctx.env().clipboard_config.clone(),
        );
        if let Err(err) = clipboard.copy(text) {
            self.clipboard.report_error(err);
            return;
        }
        if let Some(id) = overlay.overlay_id
            && self.clipboard_config.copy_feedback.is_visible()
        {
            let duration = self.clipboard_config.copy_feedback.duration;
            self.core
                .overlay_manager
                .borrow_mut()
                .trigger_copy_feedback(id, duration);
        }
    }

    pub(crate) fn handle_overlay_escape(&mut self) -> bool {
        let overlays: Vec<_> = self.core.tree.overlay_roots().to_vec();
        for overlay in overlays.iter().rev() {
            if overlay.dismiss_policy.dismiss_on_escape() {
                return self.dismiss_overlay(overlay);
            }
            if overlay.dismiss_policy.escape_passthrough() {
                return false;
            }
            if overlay.captures_focus {
                return true;
            }
        }
        false
    }

    pub(crate) fn dismiss_overlay(&mut self, overlay: &OverlayRoot) -> bool {
        let dismissed = if let Some(id) = overlay.overlay_id {
            self.core.overlay_manager.borrow_mut().dismiss(id)
        } else if let Some(cb) = &overlay.on_dismiss {
            cb.emit(());
            true
        } else {
            false
        };

        if dismissed && overlay.captures_focus {
            self.restore_focus_from_stack(OverlayKey::of(overlay));
        }
        dismissed
    }

    pub(crate) fn restore_focus_from_stack(&mut self, overlay: OverlayKey) {
        let restored = focus_service::dismiss_capturing_overlay(
            &self.core.tree,
            &mut self.focus.refs(),
            overlay,
        );
        if restored {
            self.animation.reset_blink();
        }
    }

    pub(crate) fn restore_focus_after_closed_overlays(&mut self) {
        let moved = focus_service::restore_focus_after_closed_overlays(
            &self.core.tree,
            &mut self.focus.refs(),
        );
        if moved {
            self.animation.reset_blink();
        }
    }

    pub(crate) fn ensure_overlay_focus(&mut self) {
        let moved = focus_service::ensure_overlay_focus(&self.core.tree, &mut self.focus.refs());
        if moved {
            self.animation.reset_blink();
        }
    }

    pub(crate) fn top_capturing_overlay_is_empty(&self) -> bool {
        focus_service::top_capturing_overlay_is_empty(&self.core.tree, self.focus.focused)
    }

    pub(crate) fn focus_overlay_next(&mut self) -> bool {
        self.focus_overlay_step(FocusDirection::Next)
    }

    pub(crate) fn focus_overlay_prev(&mut self) -> bool {
        self.focus_overlay_step(FocusDirection::Prev)
    }

    fn focus_overlay_step(&mut self, direction: FocusDirection) -> bool {
        let before = self.focus.focused;
        let handled =
            focus_service::overlay_step(&self.core.tree, &mut self.focus.refs(), direction);
        if handled && self.focus.focused != before {
            self.animation.reset_blink();
        }
        handled
    }
}
