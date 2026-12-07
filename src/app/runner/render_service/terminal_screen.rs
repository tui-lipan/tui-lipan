//! Drawing to the terminal: it is written to while it is painted.

use std::time::Duration;

use crossterm::{cursor::MoveTo, execute, style::Print};
use ratatui::backend::Backend as _;
use ratatui::buffer::Buffer;
use ratatui::layout::{Rect as RatatuiRect, Size};

use super::inline::host_terminal_erase_scrollback_and_visible;
use super::row_damage::{RowDamagePlan, paint_plan, place_caret};
use super::*;
use crate::app::presentation::RetainedFrame;
use crate::app::runner::pass::Redraw;
use crate::app::runner::scroll_optimize::{
    IncrementalScrollPlan, apply_rendered_scroll, apply_terminal_scroll,
};
use crate::app::runner::terminal_loop::invalidate_previous_frame;
use crate::backend::ratatui_backend::common::to_ratatui_rect;
use crate::backend::ratatui_backend::{
    SolidBackgroundMask, Terminal, create_inline_terminal, render_regions,
};
#[cfg(feature = "terminal")]
use crate::core::node::LiveTerminalRefresh;
use crate::host::HostSize;

fn invalidate_previous_frame_mask(
    terminal: &mut Terminal,
    previous: &SolidBackgroundMask,
    next: &SolidBackgroundMask,
) {
    terminal.swap_buffers();
    SolidBackgroundMask::invalidate_changed_cells(previous, next, terminal.current_buffer_mut());
    terminal.swap_buffers();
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
        invalidate_previous_frame(self);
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

    fn sync_inline_height<C: Component>(
        &mut self,
        runner: &mut AppRunner<C>,
        bounds: Rect,
        overlay_bounds: Rect,
    ) -> Result<Option<(Rect, Rect)>> {
        runner.sync_inline_auto_height(self, bounds, overlay_bounds)
    }

    fn draw_expanded_transcript<C: Component>(&mut self, runner: &mut AppRunner<C>) -> Result<()> {
        runner.render_expanded_transcript(self)
    }
}

impl<C: Component> AppRunner<C> {
    fn terminal_solid_background_mask(&self, frame_area: RatatuiRect) -> SolidBackgroundMask {
        match self.core.ctx.host_default_background() {
            Some(host_bg) => crate::backend::ratatui_backend::render::solid_background_mask(
                &self.core.tree,
                (self.mouse.hovered, self.mouse.last_mouse.get()),
                frame_area,
                host_bg,
                self.core.ctx.host_terminal_colors(),
                self.terminal_bg
                    .map(crate::backend::ratatui_backend::common::to_ratatui_color),
                &self.core.ctx.env().animations,
            ),
            None => SolidBackgroundMask::default(),
        }
    }

    /// Draw the tree as it stands, with live terminals already refreshed.
    ///
    /// Split from [`Self::draw_current_tree`] so a mode that needs the refresh's damage *before*
    /// choosing how to draw can look at it and still fall back to exactly this. Fallback then
    /// means "do the ordinary paint from the tree that was already refreshed", with no second
    /// refresh and no terminal-specific branch inside the generic path.
    pub(super) fn draw_tree_to_terminal(
        &mut self,
        terminal: &mut Terminal,
        draw_mode: DrawMode,
    ) -> Result<std::time::Duration> {
        self.animation.paint_damage.clear();
        self.images = terminal.backend().image_target();
        #[cfg(feature = "profiling-tracing")]
        let _draw_span = trace_span!("app.draw_current_tree").entered();

        // Same reasoning for late-bound paints: the styles in the tree name their transitions, and
        // this is where those names are resolved. Dropped at the end of the draw.
        let _animations = crate::animation::registry::set_render_registry(
            std::rc::Rc::clone(&self.core.ctx.env().animations),
            self.core.ctx.env().clock.elapsed(),
            // Full or not is only known below: an incremental scroll repaints exposed rows alone.
            crate::animation::registry::PaintExtent::Partial,
        );

        // Before anything is drawn, inline inserts included. Every cell has to be resent after a
        // change, since ratatui would skip the ones whose buffer contents did not change.
        if terminal
            .backend_mut()
            .set_default_background(self.core.ctx.host_default_background())
        {
            invalidate_previous_frame(terminal);
            self.presentation.invalidate();
            self.scroll_diff_snapshot = None;
            self.host_patched_rows.clear();
        }

        self.flush_inline_inserts(terminal)?;
        if !(draw_mode == DrawMode::PaintOnly && self.surface.is_inline()) {
            terminal.autoresize()?;
        }

        if self.surface.is_inline() {
            let size = terminal.size()?;
            let current_size = (size.width, size.height);
            let size_changed = current_size != self.surface.inline.last_terminal_size
                && self.surface.inline.last_terminal_size != (0, 0);
            // For InlineEphemeral, `is_transcript()` is false, so this branch
            // runs on resize.  `has_transcript_history()` is always false for
            // non-transcript modes (transcript APIs are no-ops outside
            // InlineTranscript) but is kept as a defensive guard.
            if size_changed && !self.surface.is_transcript() && !self.core.has_transcript_history()
            {
                let new_y = terminal.get_frame().area().y;
                let old_y = self.surface.inline.viewport_metrics.y;
                let clear_from = old_y.min(new_y);
                let _ = execute!(
                    terminal.backend_mut(),
                    MoveTo(0, clear_from),
                    Print("\x1b[J")
                );
                terminal.clear()?;
            }
            self.surface.inline.last_terminal_size = current_size;
        }

        self.sync_pointer_item_hover_suppression();

        let frame_area = {
            let frame = terminal.get_frame();
            frame.area()
        };
        let solid_mask = self.terminal_solid_background_mask(frame_area);
        let previous_mask = terminal.backend_mut().set_solid_background_mask(solid_mask);
        if let Some(previous_mask) = previous_mask.as_ref() {
            let next_mask = terminal.backend().solid_background_mask().clone();
            invalidate_previous_frame_mask(terminal, previous_mask, &next_mask);
            self.scroll_diff_snapshot = None;
        }
        #[cfg(feature = "terminal")]
        let presentations = crate::widgets::presentation::PresentationScope::begin();
        let output_frame = terminal.backend().begin_output_frame()?;
        // `init()` and render-time updates run after the event loop's own drain; adopt their
        // request here so this frame carries it instead of the next.
        self.apply_pending_title_request();
        if let Some(title) = &self.title {
            terminal.backend_mut().set_title(title)?;
        }
        execute!(terminal.backend_mut(), Print("\x1b[?2026h"))?;
        #[cfg(any(feature = "devtools", feature = "profiling-tracing"))]
        let draw_start = Instant::now();
        let current_scroll_frames = capture_scroll_frames(&self.core.tree);
        // The regular draw resends mask changes, including cells outside the scroll band.
        // Even a stable mask inside that band would be moved by the host scroll while the
        // incremental diff only compares logical colors.
        let scroll_plan = if previous_mask.is_some() {
            None
        } else {
            self.prepare_incremental_scroll_plan(draw_mode, frame_area, &current_scroll_frames)
                .filter(|plan| {
                    let band = ratatui::layout::Rect::new(
                        frame_area.x,
                        plan.scroll_rows.start,
                        frame_area.width,
                        plan.scroll_rows.end - plan.scroll_rows.start,
                    );
                    !terminal.backend().solid_background_mask().intersects(band)
                })
        };
        let cursor_position = StdCell::new(None);
        self.seed_dnd_snapshot_cells_from_last_frame_if_needed();
        if scroll_plan.is_some() && self.focused_node_requests_cursor() {
            cursor_position.set(self.incremental_cursor_position());
        }

        // The render context borrows `self`, and both draws below need to *write* the retained
        // frame. Moving the two buffers out for the length of the draw keeps that a disjoint
        // local rather than a second borrow of the runner.
        let mut presentation = std::mem::take(&mut self.presentation);
        let mut diff_snapshot = self.scroll_diff_snapshot.take();
        // Rows a terminal-damage repaint wrote straight to the host, as the host holds them. The
        // ordinary draw below diffs against Ratatui's previous buffer, which never saw them.
        let host_patched_rows = row_damage::take_host_patched_rows(
            &mut self.host_patched_rows,
            presentation.frame.as_deref(),
        );
        // The fast scroll path never paints a trail; `prepare_incremental_scroll_plan` declines
        // whenever one is on screen, so only the full draw below needs it.
        let mut trail = self.begin_trail_pass();
        let draw_result = self.with_render_context(&cursor_position, |ctx| {
            if let Some(plan) = scroll_plan.as_ref() {
                let retained = presentation.frame.as_mut().expect("snapshot exists");
                replace_buffer_snapshot(&mut diff_snapshot, retained);

                let cursor_requested = self.focused_node_requests_cursor();
                if cursor_requested && cursor_position.get().is_none() {
                    cursor_position.set(self.incremental_cursor_position());
                }
                let diff_snapshot = diff_snapshot.as_mut().expect("diff snapshot exists");
                // The scroll shifts painted rows on the host without repainting them, so what was
                // recorded about where animations paint no longer holds until a full paint.
                self.core.ctx.env().animations.invalidate_read_areas();
                Self::draw_incremental_scroll(
                    terminal,
                    ctx,
                    plan,
                    retained,
                    diff_snapshot,
                    cursor_requested,
                )
            } else {
                {
                    // The whole tree paints: every slot with a reader on screen is read now.
                    self.core.ctx.env().animations.begin_paint();
                    match terminal.draw(|f| {
                        trail.draw(f, ctx, &cursor_position, false);
                    }) {
                        Ok(completed) => presentation.painted(completed.buffer, ctx.extras.take()),
                        #[cfg(feature = "terminal-images")]
                        Err(error) if crate::backend::ratatui_backend::renderers::image::native_source_unavailable(&error) => {
                            // Preparation failed before any native commands were written. Retry
                            // the retained scene through composition for this whole frame.
                            ctx.images.compose_only();
                            let completed = terminal.draw(|f| {
                                trail.draw(f, ctx, &cursor_position, false);
                            })?;
                            presentation.painted(completed.buffer, ctx.extras.take());
                        }
                        Err(error) => return Err(error.into()),
                    }
                }
                if let Some(frame) = presentation.frame.as_ref() {
                    // The draw above has already placed the caret, and the resync sends cells,
                    // which moves it. It puts the caret back, from the same sink the renderers
                    // filled while that frame was painted.
                    row_damage::resync_host_patched_rows(
                        terminal,
                        &host_patched_rows,
                        frame,
                        cursor_position.get().filter(|_| !trail.hides_caret()),
                    )?;
                }
                Ok(())
            }
        });
        presentation.take_images(&self.images);
        self.presentation = presentation;
        self.scroll_diff_snapshot = diff_snapshot;
        draw_result?;
        self.frame_rendered = true;
        self.recorded_caret = cursor_position.get();
        let caret = cursor_position.get().filter(|_| !trail.hides_caret());
        self.finish_trail_pass(trail, cursor_position.get());
        #[cfg(test)]
        if scroll_plan.is_some() {
            self.assert_frame_is_a_full_paint();
        }
        self.set_presented_cursor(frame_area, caret);

        #[cfg(any(feature = "devtools", feature = "profiling-tracing"))]
        let draw_duration = draw_start.elapsed();
        #[cfg(feature = "profiling-tracing")]
        tracing::trace!(
            target: "tui_lipan::perf",
            draw_ms = draw_duration.as_secs_f64() * 1000.0
        );
        execute!(terminal.backend_mut(), Print("\x1b[?2026l"))?;

        self.last_scroll_frames = current_scroll_frames;

        self.set_viewport_metrics(frame_area);
        self.capture_inline_cursor_offset(frame_area, cursor_position.get());
        self.stabilize_inline_resize_anchor(terminal)?;

        self.update_mouse_pointer(terminal.backend_mut())?;
        let static_caret = self.preserved_caret_node();
        self.terminal.update_cursor_with_static(
            terminal.backend_mut(),
            &self.core.tree,
            self.focus.focused,
            static_caret,
            self.core.ctx.host_cursor_style(),
            &self.widgets.text_area_vim_state,
        )?;
        #[cfg(feature = "terminal")]
        self.presentation.hold_tokens(presentations.take());
        self.present_to_terminal(terminal, output_frame)?;
        #[cfg(feature = "terminal-images")]
        if self.host_frame_presented {
            self.graphics_plan_epoch = Some(self.graphics_presentation_epochs(frame_area));
            self.native_terminal_plans = terminal.backend().native_plan_owners();
        } else {
            self.graphics_plan_epoch = None;
        }

        #[cfg(any(feature = "devtools", feature = "profiling-tracing"))]
        {
            Ok(draw_duration)
        }
        #[cfg(not(any(feature = "devtools", feature = "profiling-tracing")))]
        {
            Ok(std::time::Duration::ZERO)
        }
    }

    /// Finish writing a frame the terminal was sent, and settle what depends on it being shown.
    fn present_to_terminal(
        &mut self,
        terminal: &mut Terminal,
        output: crate::backend::ratatui_backend::HostFrame,
    ) -> Result<()> {
        let finished = terminal.backend_mut().finish_output_frame(output);
        let outcome = match &finished {
            Ok(outcome) => *outcome,
            Err(_) => PresentOutcome::Lost,
        };
        self.settle_presentation(outcome);
        finished?;
        Ok(())
    }

    /// Hand the terminal's answer for the frame it was just sent to the presentation.
    fn settle_presentation(&mut self, outcome: PresentOutcome) {
        self.host_frame_presented = outcome == PresentOutcome::Presented;
        // `None` when the draw left everything as the terminal shows it, with nothing to release.
        let Some(generation) = self.presentation_frame().map(|frame| frame.generation) else {
            return;
        };
        let Some(released) = self.presentation.presented(generation, outcome) else {
            return;
        };
        #[cfg(feature = "terminal")]
        {
            // A terminal that lost a frame has everything painted for it again, not this frame.
            self.presentation.drop_tokens();
            self.core
                .ctx
                .env()
                .terminal_presentation_observers
                .deliver(released.tokens);
        }
        #[cfg(not(feature = "terminal"))]
        let _ = released;
    }

    #[cfg(feature = "terminal-images")]
    pub(super) fn try_present_terminal_graphics(
        &mut self,
        terminal: &mut Terminal,
        refresh: &crate::core::node::LiveTerminalRefresh,
    ) -> Result<bool> {
        if !refresh.text_damage.is_empty()
            || refresh.graphics_only.len() != refresh.damage.len()
            || self.surface.is_inline()
            || self.graphics_plan_epoch
                != Some(self.graphics_presentation_epochs(terminal.get_frame().area()))
        {
            return Ok(false);
        }
        let updates =
            refresh
                .graphics_only
                .iter()
                .filter_map(|id| match &self.core.tree.node(*id).kind {
                    crate::core::node::NodeKind::Terminal(node) => {
                        Some((*id, node.images.as_ref()))
                    }
                    _ => None,
                });
        match terminal.backend_mut().present_graphics(updates) {
            Ok(presentation) => {
                use crate::backend::ratatui_backend::GraphicsPresentation;
                match presentation {
                    GraphicsPresentation::Unavailable => Ok(false),
                    GraphicsPresentation::Unchanged => Ok(true),
                    GraphicsPresentation::Discarded => {
                        self.frame_rendered = true;
                        self.settle_presentation(PresentOutcome::Lost);
                        Ok(true)
                    }
                    GraphicsPresentation::Written => {
                        self.frame_rendered = true;
                        let tokens =
                            self.presented_graphics_tokens(terminal, &refresh.graphics_only);
                        self.presentation.hold_tokens(tokens);
                        self.settle_presentation(PresentOutcome::Presented);
                        Ok(true)
                    }
                }
            }
            Err(error)
                if crate::backend::ratatui_backend::renderers::image::native_source_unavailable(
                    &error,
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error.into()),
        }
    }

    #[cfg(feature = "terminal-images")]
    fn presented_graphics_tokens(
        &self,
        terminal: &Terminal,
        owners: &[NodeId],
    ) -> Vec<crate::widgets::PresentedTerminal> {
        owners
            .iter()
            .filter_map(|id| {
                if !terminal.backend().terminal_graphics_visible(*id) {
                    return None;
                }
                match &self.core.tree.node(*id).kind {
                    NodeKind::Terminal(node) => node.presentation,
                    _ => None,
                }
            })
            .collect()
    }

    fn render_expanded_transcript(&mut self, terminal: &mut Terminal) -> Result<()> {
        self.core.clear_pending_transcript_entries();

        let (width, screen_height) = crossterm::terminal::size()?;
        self.core.note_layout_host_size(width, screen_height);
        let initial_bounds = self.content_bounds(width, screen_height);
        self.core.set_inline_overlay_bounds(
            Some(Rect {
                h: initial_bounds.h.min(screen_height).max(1),
                ..initial_bounds
            }),
            None,
        );

        let drag_scope = self.drag_layout_collapse_scope();
        let initial_result = self.render_element_until_scroll_stable(initial_bounds);
        drop(drag_scope);
        initial_result?;

        let natural_height = self
            .core
            .cached_expanded_element
            .as_ref()
            .map(|element| {
                min_size_constrained(element, Some(initial_bounds.w), None)
                    .1
                    .max(1)
            })
            .unwrap_or(1);
        let full_bounds = Rect {
            x: 0,
            y: 0,
            w: initial_bounds.w,
            h: natural_height,
        };
        if full_bounds != initial_bounds {
            self.core.set_inline_overlay_bounds(
                Some(Rect {
                    h: full_bounds.h.min(screen_height).max(1),
                    ..full_bounds
                }),
                None,
            );
            let drag_scope = self.drag_layout_collapse_scope();
            let full_result = self.render_element_until_scroll_stable(full_bounds);
            drop(drag_scope);
            full_result?;
        }

        let document = self.core.transcript_replay_document(false);

        // Erase through the old terminal's backend first (ensures no buffered
        // output races with the raw escape sequences), then create the new
        // terminal.  This order matters: if create_inline_terminal fails the
        // erase has not yet run and the display is still intact.
        host_terminal_erase_scrollback_and_visible(terminal)?;
        *terminal = create_inline_terminal(natural_height)?;
        // Seed last_terminal_size with the new terminal's size so that the
        // size-change guard in draw_current_tree sees no change and skips the
        // ephemeral-mode clear path on the very next draw.
        if let Ok(size) = terminal.size() {
            self.surface.inline.last_terminal_size = (size.width, size.height);
        }
        self.presentation.invalidate();
        self.scroll_diff_snapshot = None;
        self.last_scroll_frames.clear();
        self.clear_dirty_scopes();

        self.flush_transcript_document_entries(terminal, document)?;
        self.finalize_after_reconcile(terminal, DrawMode::Full)?;
        self.surface.inline.transcript_reset_pending = false;
        Ok(())
    }

    /// Repaint the plan's bands: the rows it names, plus the undamaged rows a band joins them
    /// across (see [`RowDamagePlan::bands`]).
    ///
    /// Each band is painted by one ordinary tree walk clipped to that band, over Ratatui's current
    /// buffer used as scratch. Only the band is read, written, compared or sent, so the cost tracks
    /// the band's cells and one tree traversal per band rather than the size of the window. A row
    /// painted only because a band crosses it comes out as it already was and sends nothing.
    ///
    /// The retained frame advances one band at a time, at the moment the host accepts that band.
    /// That is the transaction boundary and it is not the end of this function: a band the backend
    /// rejected must not be recorded as shown, and a band it accepted must be recorded even if the
    /// cursor sync or the flush afterwards fails, because the host already has it.
    pub(super) fn draw_rows_to_terminal(
        &mut self,
        terminal: &mut Terminal,
        plan: &RowDamagePlan,
    ) -> crate::Result<()> {
        // Late-bound paints name their transitions by key and resolve them here, exactly as the
        // ordinary draw does. Dropped at the end of this draw.
        let animations = crate::animation::registry::set_render_registry(
            std::rc::Rc::clone(&self.core.ctx.env().animations),
            self.core.ctx.env().clock.elapsed(),
            crate::animation::registry::PaintExtent::Partial,
        );

        let frame_area = terminal.get_frame().area();
        if terminal
            .backend()
            .default_background_differs(self.core.ctx.host_default_background())
            || self.terminal_solid_background_mask(frame_area)
                != *terminal.backend().solid_background_mask()
        {
            // Row diffs compare logical colors, so they cannot resend a cell whose only
            // change is how the host background is encoded. The full draw invalidates it.
            drop(animations);
            self.draw_tree_to_terminal(terminal, DrawMode::PaintOnly)?;
            return Ok(());
        }

        self.images = terminal.backend().partial_image_target();
        #[cfg(feature = "terminal")]
        let presentations = crate::widgets::presentation::PresentationScope::begin();
        let output_frame = terminal.backend().begin_output_frame()?;
        let cursor_position = StdCell::new(None);
        let mut snapshot = self
            .presentation
            .frame
            .take()
            .expect("the plan proved a retained frame of this geometry");

        crossterm::execute!(
            terminal.backend_mut(),
            crossterm::style::Print("\x1b[?2026h")
        )?;
        let mut painted: Vec<u16> = Vec::with_capacity(plan.rows.len());
        let result = self.with_render_context(&cursor_position, |ctx| {
            paint_plan(terminal, ctx, &mut snapshot, frame_area, plan, &mut painted)
        });
        // Where the paint above asked for the caret, which is the whole answer because the plan
        // guaranteed the caret's own row was painted. The cursor trail sees it first: a jump a
        // solid trail will draw keeps the caret hidden in this frame rather than showing it at its
        // destination until the next full draw paints the trail. Inside the synchronized update,
        // for the same reason `Terminal::draw` places it before returning: the host must not be
        // left showing a caret from a half-finished frame.
        if plan.keeps_caret && cursor_position.get().is_none() {
            cursor_position.set(self.recorded_caret);
        }
        self.recorded_caret = cursor_position.get();
        let mut caret = None;
        let placed = if result.is_ok() {
            self.observe_cursor_trail(cursor_position.get());
            caret = cursor_position
                .get()
                .filter(|_| !self.cursor_trail.hides_caret());
            place_caret(terminal, caret)
        } else {
            Ok(())
        };
        crossterm::execute!(
            terminal.backend_mut(),
            crossterm::style::Print("\x1b[?2026l")
        )?;

        self.presentation.frame = Some(snapshot);
        self.presentation.take_images(&self.images);
        // A continuously animated spinner may run for hours without a full paint. Retain each
        // physical row only once, rather than accumulating one entry per animation frame.
        for row in painted {
            if !self.host_patched_rows.contains(&row) {
                self.host_patched_rows.push(row);
            }
        }
        result?;
        placed?;
        self.frame_rendered = true;

        let static_caret = self.preserved_caret_node();
        self.terminal.update_cursor_with_static(
            terminal.backend_mut(),
            &self.core.tree,
            self.focus.focused,
            static_caret,
            self.core.ctx.host_cursor_style(),
            &self.widgets.text_area_vim_state,
        )?;
        #[cfg(test)]
        self.assert_frame_is_a_full_paint();
        self.set_presented_cursor(frame_area, caret);
        #[cfg(feature = "terminal")]
        self.presentation.hold_tokens(presentations.take());
        self.present_to_terminal(terminal, output_frame)?;
        // Deliberately no `swap_buffers`. Ratatui's current buffer was borrowed as scratch and put
        // back as it was found; its previous buffer still describes the last full draw, and
        // `host_patched_rows` is what reconciles that with the rows written here.
        Ok(())
    }

    pub(super) fn draw_incremental_scroll(
        terminal: &mut Terminal,
        ctx: &RenderContext<'_>,
        plan: &IncrementalScrollPlan,
        retained: &mut RetainedFrame,
        diff_snapshot: &mut Buffer,
        _cursor_requested: bool,
    ) -> Result<()> {
        diff_snapshot.clone_from(retained);

        let exposed_rows = if plan.delta_rows > 0 {
            plan.scroll_rows.end - plan.delta_rows as u16..plan.scroll_rows.end
        } else {
            plan.scroll_rows.start..plan.scroll_rows.start + plan.delta_rows.unsigned_abs()
        };
        {
            let mut frame = terminal.get_frame();
            let mut extras = retained.extras().clone();
            extras.scroll(&plan.scroll_rows, plan.delta_rows);
            let regions = plan.repaint_regions.iter();
            let regions: Vec<_> = regions.map(|region| to_ratatui_rect(*region)).collect();
            {
                let rendered = frame.buffer_mut();
                rendered.clone_from(retained);
                apply_rendered_scroll(rendered, &plan.scroll_rows, plan.delta_rows, &exposed_rows);
                // The regions are painted over what they hold, which may stay.
                for &region in &regions {
                    extras.embed(rendered, region, &ctx.extras);
                }
            }
            render_regions(&mut frame, ctx, &plan.repaint_regions);
            let painted = ctx.extras.take();
            for &region in &regions {
                extras.replace_area(region, &painted);
            }
            retained.replace(frame.buffer_mut(), extras);
        }

        // The diff baseline is what the terminal shows once it has run the
        // scroll-region command below, which is not the same fill as the frame
        // above — see `apply_terminal_scroll`.
        apply_terminal_scroll(
            diff_snapshot,
            &plan.scroll_rows,
            plan.delta_rows,
            &exposed_rows,
        );

        let updates = diff_snapshot.diff(retained);

        if plan.delta_rows > 0 {
            terminal
                .backend_mut()
                .scroll_region_up(plan.scroll_rows.clone(), plan.delta_rows as u16)?;
        } else {
            terminal
                .backend_mut()
                .scroll_region_down(plan.scroll_rows.clone(), plan.delta_rows.unsigned_abs())?;
        }
        terminal.backend_mut().draw(updates.into_iter())?;

        if let Some(cursor_pos) = ctx.cursor_position.get() {
            terminal.show_cursor()?;
            terminal.set_cursor_position(Position {
                x: cursor_pos.x,
                y: cursor_pos.y,
            })?;
        } else {
            terminal.hide_cursor()?;
        }

        terminal.swap_buffers();
        terminal.backend_mut().flush()?;
        Ok(())
    }
}
