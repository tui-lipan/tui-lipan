//! What the runner draws into.

use std::time::Duration;

use crate::render::layout::{Rect as BufferRect, Size};

use super::DrawMode;
use super::row_damage::RowDamagePlan;
use crate::Result;
use crate::app::AppRunner;
use crate::app::runner::pass::Redraw;
use crate::core::component::Component;
#[cfg(feature = "terminal-core")]
use crate::core::node::LiveTerminalRefresh;
use crate::host::HostSize;
use crate::style::Rect;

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
    fn area(&mut self) -> BufferRect;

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
    #[cfg(feature = "terminal-core")]
    fn draw_graphics<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        refresh: &LiveTerminalRefresh,
    ) -> Result<bool>;

    /// Show the next frames of animated `Image` widgets nothing else changed with, without
    /// painting. Returns whether that was possible.
    #[cfg(feature = "image")]
    fn draw_image_frames<C: Component>(&mut self, _runner: &mut AppRunner<C>) -> Result<bool> {
        Ok(false)
    }

    /// Update only the geometry/compositing metadata (`origin`, `clip`, `opacity`, `backdrop`) of
    /// existing split surfaces without repainting any cell buffers. Returns whether that was
    /// possible.
    fn draw_surface_motion<C: Component>(&mut self, _runner: &mut AppRunner<C>) -> Result<bool> {
        Ok(false)
    }

    /// Ask for the pointer reports the tree needs.
    fn sync_mouse_motion<C: Component>(&mut self, runner: &mut AppRunner<C>) -> Result<()>;

    /// Follow an inline surface's height to what the tree needs. Returns the bounds and those of
    /// overlays when they changed.
    fn sync_inline_height<C: Component>(
        &mut self,
        _runner: &mut AppRunner<C>,
        _bounds: Rect,
        _overlay_bounds: Rect,
    ) -> Result<Option<(Rect, Rect)>> {
        Ok(None)
    }

    /// Write a transcript out again, whole.
    fn draw_expanded_transcript<C: Component>(&mut self, _runner: &mut AppRunner<C>) -> Result<()> {
        Ok(())
    }
}
