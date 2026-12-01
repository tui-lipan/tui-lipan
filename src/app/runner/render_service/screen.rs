//! What the runner draws into.

use std::time::Duration;

use ratatui::layout::{Rect as RatatuiRect, Size};

use super::DrawMode;
use super::row_damage::RowDamagePlan;
use crate::Result;
use crate::app::AppRunner;
use crate::app::runner::pass::Redraw;
use crate::backend::ratatui_backend::Terminal;
use crate::core::component::Component;
#[cfg(feature = "terminal")]
use crate::core::node::LiveTerminalRefresh;
use crate::host::HostSize;

/// Where an app's frames go. How the tree is brought up to date is the same for all of them; what
/// is drawn, and what becomes of it, is theirs.
pub(crate) trait Screen: Sized {
    /// The size frames are laid out for.
    fn size(&self) -> Result<Size>;

    /// Follow the size of what shows the frames.
    fn fit(&mut self) -> Result<()>;

    /// The host has another size. A terminal is asked for its own whenever a frame is drawn.
    fn resized(&mut self, size: HostSize);

    /// Draw the next frame whole.
    fn forget(&mut self, cause: Redraw);

    /// The cells a frame covers.
    fn area(&mut self) -> RatatuiRect;

    /// Draw the tree as it stands, with live terminals already refreshed.
    fn draw_tree<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        mode: DrawMode,
    ) -> Result<Duration>;

    /// Repaint the rows and areas of `plan` in the frame drawn last.
    fn draw_rows<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        plan: &RowDamagePlan,
    ) -> Result<()>;

    /// Show new pictures of panes nothing else changed in, without painting the rest. Returns
    /// whether that was possible.
    #[cfg(feature = "terminal")]
    fn draw_graphics<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        refresh: &LiveTerminalRefresh,
    ) -> Result<bool>;

    /// Ask for the pointer reports the tree needs.
    fn sync_mouse_motion<C: Component>(&mut self, runner: &mut AppRunner<C>) -> Result<()>;

    /// The terminal this is, for what only a terminal has.
    fn terminal(&mut self) -> Option<&mut Terminal>;
}

impl Screen for Terminal {
    fn size(&self) -> Result<Size> {
        Ok(ratatui::Terminal::size(self)?)
    }

    fn fit(&mut self) -> Result<()> {
        Ok(self.autoresize()?)
    }

    fn resized(&mut self, _size: HostSize) {}

    fn forget(&mut self, cause: Redraw) {
        if cause.forgets_host() {
            self.backend_mut().invalidate_host_state();
        }
        crate::app::runner::invalidate_previous_frame(self);
    }

    fn area(&mut self) -> RatatuiRect {
        self.get_frame().area()
    }

    fn draw_tree<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        mode: DrawMode,
    ) -> Result<Duration> {
        runner.draw_tree_to_terminal(self, mode)
    }

    fn draw_rows<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        plan: &RowDamagePlan,
    ) -> Result<()> {
        runner.draw_rows_to_terminal(self, plan)
    }

    #[cfg(feature = "terminal")]
    fn draw_graphics<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        refresh: &LiveTerminalRefresh,
    ) -> Result<bool> {
        #[cfg(feature = "terminal-images")]
        {
            runner.try_present_terminal_graphics(self, refresh)
        }
        #[cfg(not(feature = "terminal-images"))]
        {
            let _ = (runner, refresh);
            Ok(false)
        }
    }

    fn sync_mouse_motion<C: Component>(&mut self, runner: &mut AppRunner<C>) -> Result<()> {
        runner.sync_mouse_motion_capture(self)
    }

    fn terminal(&mut self) -> Option<&mut Terminal> {
        Some(self)
    }
}
