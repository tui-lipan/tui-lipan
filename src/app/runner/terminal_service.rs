#[cfg(feature = "terminal")]
use std::sync::Arc;

use crate::Result;
#[cfg(feature = "terminal")]
use crate::app::interaction_state::TerminalFocusRecipient;
use crate::backend::ratatui_backend::terminal_handoff::{
    resume_after_external_process, suspend_for_external_process,
};
use crate::core::component::Component;
#[cfg(feature = "terminal")]
use crate::core::event::{KeyMods, MouseEvent, MouseKind};
#[cfg(feature = "terminal")]
use crate::core::node::{NodeId, NodeKind};
#[cfg(feature = "terminal")]
use crate::widgets::{TerminalInputEvent, TerminalInputKind, focus_sequences};

use super::AppRunner;

impl<C: Component> AppRunner<C> {
    /// Run a pending suspend request — `Context::suspend_to_shell` or an
    /// external `SIGTSTP` — or take the terminal back after a background stop,
    /// and report whether either happened.
    ///
    /// Called between frames so the terminal is in a known state: hand it back
    /// to the shell, stop until the job is foregrounded, then take it again.
    /// `resume_after_external_process` asks for the full repaint that redraws
    /// over whatever the shell left on screen.
    ///
    /// A background stop (`SIGTTIN`/`SIGTTOU`) has already released the
    /// terminal modes and stopped from its signal handler, without the input
    /// reader or the raw-mode bookkeeping knowing, and closed the frame output
    /// behind it. Running the same release and restore puts both back in step
    /// and re-applies raw mode, which the shell may have changed while it held
    /// the terminal. Frame output reopens only once that worked; until then a
    /// failed attempt stays pending for the next frame boundary.
    pub(super) fn run_pending_suspend(&mut self) -> bool {
        let stop_requested = crate::app::job_control::take_suspend_request();
        let stopped_in_background = crate::app::job_control::take_background_stop();
        if !stop_requested && !stopped_in_background {
            return false;
        }

        let surface_mode = self.surface.mode();
        if let Err(err) = suspend_for_external_process(surface_mode) {
            // The terminal is still ours (the release rolls itself back), so
            // stopping now would strand the shell in raw mode. Skip the stop.
            crate::debug::internal_log!(
                "[tui-lipan] suspend: releasing the terminal failed, staying up: {}",
                err
            );
            crate::app::job_control::retry_background_stop();
            return false;
        }

        if stop_requested {
            crate::app::job_control::stop_until_continued();
        }

        match resume_after_external_process(surface_mode, self.mouse_enabled) {
            Ok(()) => crate::app::job_control::reclaim_terminal(),
            Err(err) => {
                crate::debug::internal_log!("[tui-lipan] suspend: resume failed: {}", err);
                crate::app::job_control::retry_background_stop();
            }
        }
        true
    }

    pub(super) fn sync_mouse_capture_preference(
        &mut self,
        terminal: &mut crate::backend::ratatui_backend::Terminal,
    ) -> Result<bool> {
        let changed = self.adopt_mouse_capture_preference();
        if changed {
            self.sync_mouse_capture_enabled(terminal)?;
        }
        Ok(changed)
    }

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
        }
        true
    }

    pub(super) fn sync_mouse_capture_enabled(
        &mut self,
        terminal: &mut crate::backend::ratatui_backend::Terminal,
    ) -> Result<()> {
        if self.mouse_capture_active == self.mouse_enabled {
            return Ok(());
        }

        crate::backend::ratatui_backend::set_mouse_capture_enabled(
            terminal.backend_mut(),
            self.mouse_enabled,
        )?;
        self.mouse_capture_active = self.mouse_enabled;

        if !self.mouse_capture_active {
            self.mouse_all_motion_enabled = false;
        }

        Ok(())
    }

    pub(super) fn update_mouse_pointer(
        &mut self,
        backend: &mut impl std::io::Write,
    ) -> crate::Result<()> {
        let desired = self.wanted_pointer();
        self.terminal.pointer.update(backend, desired)
    }

    /// The shape the pointer is to have, unless that is the host's own.
    pub(super) fn wanted_pointer(&self) -> Option<crate::style::PointerShape> {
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

    /// Write the drag-and-drop commands the app queued since the last pass.
    ///
    /// Between frames, so an escape code never lands inside a synchronized update.
    pub(super) fn flush_host_drag_and_drop(
        &mut self,
        backend: &mut impl std::io::Write,
    ) -> crate::Result<()> {
        // A restore that failed when the terminal came back is retried first, so what the app
        // queued since lands on top of the registrations the host should already have.
        crate::dnd::host::retry_restore(backend)?;
        self.core.sync_host_drag_offering();
        let channel = &self.core.ctx.env().host_drag_and_drop;
        if !channel.has_output() {
            return Ok(());
        }
        let output = channel.take_output();
        backend.write_all(&output)?;
        backend.flush()?;
        crate::dnd::host::commit_registrations(&output);
        Ok(())
    }

    /// The host took over the pointer for a drag a widget offered, and will not report the
    /// release: end the press and any drag the gesture began here.
    pub(super) fn end_pointer_gesture_for_host_drag(&mut self) {
        if !self.cancel_drag_drop() {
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

    #[cfg(feature = "terminal")]
    pub(super) fn refresh_terminal_link_hover_at_pointer(&mut self, mods: KeyMods) -> bool {
        let Some((x, y)) = self.mouse.last_mouse.get() else {
            return false;
        };
        let previous = self.mouse.terminal_link_hover_node;
        let (next, dirty) = crate::app::input::handlers::terminal::update_link_hover(
            &mut self.core.tree,
            previous,
            MouseEvent {
                x,
                y,
                kind: MouseKind::Moved,
                mods,
            },
        );
        self.mouse.terminal_link_hover_node = next;
        dirty
    }

    pub(super) fn sync_mouse_motion_capture(
        &mut self,
        terminal: &mut crate::backend::ratatui_backend::Terminal,
    ) -> Result<()> {
        if !self.mouse_enabled {
            if self.mouse_all_motion_enabled {
                crate::backend::ratatui_backend::set_mouse_all_motion_enabled(
                    terminal.backend_mut(),
                    false,
                )?;
                self.mouse_all_motion_enabled = false;
            }
            return Ok(());
        }

        let needed = self.needs_mouse_motion();
        if needed == self.mouse_all_motion_enabled {
            return Ok(());
        }

        crate::backend::ratatui_backend::set_mouse_all_motion_enabled(
            terminal.backend_mut(),
            needed,
        )?;
        self.mouse_all_motion_enabled = needed;
        Ok(())
    }

    #[cfg(feature = "terminal")]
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

    #[cfg(feature = "terminal")]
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

    #[cfg(feature = "terminal")]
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
