//! Keeping the terminal's modes in step with the app, and handing it back while the app is stopped.

use super::AppRunner;
use crate::Result;
use crate::backend::ratatui_backend::terminal_handoff::{
    resume_after_external_process, suspend_for_external_process,
};
use crate::core::component::Component;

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

    /// Write the program resume report the app's latest wish calls for, between frames.
    pub(super) fn flush_program_resume(
        &mut self,
        backend: &mut impl std::io::Write,
    ) -> crate::Result<()> {
        if let Some(report) = crate::program_resume::reporter::take_output() {
            backend.write_all(&report)?;
            backend.flush()?;
        }
        Ok(())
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
}
