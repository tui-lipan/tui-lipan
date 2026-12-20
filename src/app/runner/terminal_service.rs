#[cfg(feature = "terminal-core")]
use std::sync::Arc;

#[cfg(feature = "terminal-core")]
use crate::app::interaction_state::TerminalFocusRecipient;
use crate::core::component::Component;
#[cfg(feature = "terminal-core")]
use crate::core::event::KeyMods;
#[cfg(feature = "terminal-core")]
use crate::core::node::{NodeId, NodeKind};
#[cfg(feature = "terminal-core")]
use crate::widgets::{TerminalInputEvent, TerminalInputKind, focus_sequences};

use super::AppRunner;

impl<C: Component> AppRunner<C> {
    /// Follow whether the app wants the mouse.
    pub(super) fn adopt_mouse_capture_preference(&mut self) -> bool {
        let desired = self.mouse_capture_requested.get();
        if desired == self.mouse_enabled {
            return false;
        }
        self.mouse_enabled = desired;
        if !desired {
            self.drag.clear();
            self.mouse.hovered = None;
            self.mouse.hovered_item_index = None;
            #[cfg(feature = "terminal-core")]
            {
                self.mouse.last_pointer_mods = KeyMods::NONE;
                crate::app::input::handlers::terminal::clear_link_hover(
                    &mut self.core.tree,
                    &mut self.mouse,
                );
            }
        }
        true
    }

    /// The shape the pointer is to have, unless that is the host's own.
    pub(crate) fn wanted_pointer(&self) -> Option<crate::style::PointerShape> {
        if !self.mouse_enabled || !self.focus.window_focused {
            return None;
        }
        crate::app::pointer::interaction_pointer(
            &self.core.tree,
            &self.mouse,
            &self.drag,
            self.core.ctx.pointer_mode(),
        )
    }

    /// Deliver a drag-and-drop event from the host. Returns the update, and whether a drag that
    /// started from this app took the pointer from the gesture under it: the host never reports
    /// that gesture's release, so it ends here, whether a widget offered the drag or the app began
    /// it itself.
    pub(crate) fn host_drag_and_drop(
        &mut self,
        event: crate::dnd::TaggedEvent,
    ) -> (crate::UpdateLevel, bool) {
        let started = event.event == crate::dnd::TerminalEvent::DragStarted;
        let (level, _) = self.core.on_host_drag_and_drop(event);
        if started {
            self.end_pointer_gesture_for_host_drag();
        }
        (level, started)
    }

    /// The host took over the pointer for a drag, and will not report the release: end the press,
    /// any drag the gesture began here, and the key chord it was finishing, as a release would.
    fn end_pointer_gesture_for_host_drag(&mut self) {
        self.reset_command_chord();
        if !self.cancel_drag_drop() && !self.cancel_draggable_tab_bar_drag() {
            self.drag.clear();
        }
        self.mouse.left_down_node = None;
        self.mouse.left_down_pos = None;
        self.mouse.drag_threshold_exceeded = false;
        self.mouse.click_consumed = true;
        self.mouse.pending_drag_source = None;
        self.mouse.mouse_region_drag = None;
        self.mouse.pan_view_drag = None;
    }

    pub(super) fn needs_mouse_motion(&self) -> bool {
        if !self.mouse_enabled || !self.mouse_capture_active {
            return false;
        }

        self.core
            .tree
            .needs_pointer_motion(self.core.ctx.pointer_mode())
            || self.core.tree.has_hoverables()
            || self.core.tree.has_mouse_move_handlers()
            || self.core.tree.has_terminal_any_event()
            || self.core.tree.has_terminal_link_hover()
    }

    #[cfg(feature = "terminal-core")]
    pub(crate) fn revalidate_terminal_link_hover(&mut self) -> bool {
        let changed = crate::app::input::handlers::terminal::revalidate_link_hover(
            &mut self.core.tree,
            &mut self.mouse,
        );
        changed.into_iter().any(|id| id.is_some())
    }

    #[cfg(feature = "terminal-core")]
    pub(super) fn refresh_terminal_link_hover_at_pointer(&mut self, mods: KeyMods) -> bool {
        self.mouse.last_pointer_mods = mods;
        self.revalidate_terminal_link_hover()
    }

    #[cfg(feature = "terminal-core")]
    pub(crate) fn refresh_live_terminals_detailed(
        &mut self,
    ) -> crate::core::node::LiveTerminalRefresh {
        let mut refresh = self.core.tree.refresh_live_terminals_detailed();
        if refresh.changed {
            let changed = crate::app::input::handlers::terminal::revalidate_link_hover(
                &mut self.core.tree,
                &mut self.mouse,
            );
            for id in changed.into_iter().flatten() {
                refresh.visual_changed = true;
                refresh.graphics_only.retain(|&other| other != id);
                let full = crate::core::node::LivePaneDamage {
                    node: id,
                    cells: crate::widgets::TerminalDamage::Full,
                    previous: None,
                    previous_cursor_col: 0,
                };
                if let Some(damage) = refresh.damage.iter_mut().find(|entry| entry.node == id) {
                    *damage = full;
                } else {
                    refresh.damage.push(full);
                }
            }
        }
        refresh
    }

    #[cfg(feature = "terminal-core")]
    pub(super) fn emit_terminal_focus_change(&mut self) {
        // Reporting can become enabled, or a live screen can be replaced, after a keyed
        // terminal already took focus. Both need a fresh focus-in for the current child.
        let previous = self.focus.last_emitted_terminal_focus.as_ref();
        let current = self.terminal_focus_recipient(self.focus.focused, self.focus.window_focused);
        if previous == current.as_ref() {
            return;
        }
        if let Some(recipient) = previous {
            self.emit_terminal_focus_sequence(recipient, false);
        }
        if let Some(recipient) = current.as_ref() {
            self.emit_terminal_focus_sequence(recipient, true);
        }
        self.focus.last_emitted_terminal_focus = current;
    }

    #[cfg(feature = "terminal-core")]
    fn terminal_focus_recipient(
        &self,
        focus: Option<NodeId>,
        window_focused: bool,
    ) -> Option<TerminalFocusRecipient> {
        if !window_focused {
            return None;
        }
        let id = focus?;
        if !self.core.tree.is_valid(id) {
            return None;
        }
        match self.core.tree.node(id).kind {
            NodeKind::Terminal(ref node)
                if node.input_mouse_mode().focus_events_enabled && node.on_input.is_some() =>
            {
                Some(TerminalFocusRecipient {
                    node_id: id,
                    screen: node.screen.clone(),
                })
            }
            _ => None,
        }
    }

    #[cfg(feature = "terminal-core")]
    fn emit_terminal_focus_sequence(&self, recipient: &TerminalFocusRecipient, focused: bool) {
        let id = recipient.node_id;
        if !self.core.tree.is_valid(id) {
            return;
        }
        let NodeKind::Terminal(node) = &self.core.tree.node(id).kind else {
            return;
        };
        // Only send focus events if the PTY application has requested them
        // via CSI ? 1004 h (ReportFocusInOut mode).
        // A replacement screen has a different input recipient. Never send the old child's
        // focus-out through the new child's callback. Callbacks themselves are recreated by
        // view(), so the live screen is the stable identity across ordinary reconciliations.
        if node.screen != recipient.screen || !node.input_mouse_mode().focus_events_enabled {
            return;
        }
        let Some(cb) = node.on_input.as_ref() else {
            return;
        };

        let (focus_in, focus_out) = focus_sequences();
        let (kind, bytes) = if focused {
            (TerminalInputKind::FocusIn, focus_in)
        } else {
            (TerminalInputKind::FocusOut, focus_out)
        };

        cb.emit(TerminalInputEvent {
            kind,
            key: None,
            bytes: Arc::<[u8]>::from(bytes),
        });
    }
}
