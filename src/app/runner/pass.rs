//! A pass of the loop, in the steps every host goes through: start it, bring what moves on its own
//! up to now, handle an event, settle what that changed, and draw.

#[cfg(feature = "terminal")]
use std::rc::Rc;
use std::time::Duration;

use web_time::Instant;

use super::frame_pacer::{FramePacer, HeldFrame, PaneOutput};
use super::input_queue::{EventSource, InputQueue};
use super::messages::Intake;
use super::{ActiveDrag, AppRunner, DirtyLevel, DirtyTracker, Screen, SurfaceMode};
use crate::Result;
use crate::core::component::Component;
use crate::core::event::KeyMods;
use crate::core::key::KeyEventKind;
use crate::host::{HostEvent, HostPointerKind, Wait};

/// What one pass leaves for the next.
pub(super) struct Turn {
    pub(super) pacer: FramePacer,
    /// A snapshot callback ran after the last paint and may have queued a message.
    snapshot_answered: bool,
    /// The last pass handled an event or drew. What that asked for, or follows from the tree it drew,
    /// is taken up when the next one starts.
    pub(super) unsettled: bool,
    /// Wakes the loop for a terminal that took output outside a pass.
    #[cfg(feature = "terminal")]
    pub(super) terminal_waker: Option<Rc<dyn Fn()>>,
}

impl Turn {
    pub(super) fn new(frame_interval: Duration) -> Self {
        Self {
            pacer: FramePacer::new(frame_interval),
            snapshot_answered: false,
            unsettled: false,
            #[cfg(feature = "terminal")]
            terminal_waker: None,
        }
    }
}

/// One pass.
pub(super) struct Pass {
    pub(super) dirty: DirtyTracker,
    /// It handled nothing but pointer motion, a drag, or the wheel.
    motion_only: bool,
    /// Messages are left to process. Their frames keep to the frame clock.
    pub(super) behind: bool,
    redraw: Option<Redraw>,
    #[cfg(feature = "profiling-tracing")]
    started: Instant,
}

/// Why a whole frame is drawn, whatever changed. The last is the strongest.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Redraw {
    /// DevTools was shown or hidden.
    DevTools,
    /// The host draws cells at another size.
    CellSize,
    /// The host has other colors.
    HostColors,
    /// The app asked.
    App,
    /// Another program had the terminal.
    Handoff,
}

impl Redraw {
    /// Whether the host may no longer show what it was sent.
    pub(super) fn forgets_host(self) -> bool {
        self >= Self::App
    }
}

impl Pass {
    /// A pass nothing has happened in.
    pub(super) fn new() -> Self {
        Self {
            dirty: DirtyTracker::default(),
            motion_only: false,
            behind: false,
            redraw: None,
            #[cfg(feature = "profiling-tracing")]
            started: Instant::now(),
        }
    }

    /// Draw a whole frame because of `cause`.
    pub(super) fn redraw(&mut self, cause: Redraw) {
        self.redraw = self.redraw.max(Some(cause));
        self.dirty.mark_full();
    }

    pub(super) fn redraw_cause(&self) -> Option<Redraw> {
        self.redraw
    }

    /// What this pass draws.
    pub(super) fn frame(&self) -> HeldFrame {
        HeldFrame {
            level: self.dirty.level(),
            continuous: (self.dirty.continuous_frame() || self.motion_only || self.behind)
                && self.redraw.is_none(),
            devtools_only: self.dirty.devtools_input_only(),
        }
    }
}

impl<C: Component> AppRunner<C> {
    pub(super) fn start_pass(&mut self) -> Pass {
        let mut pass = Pass::new();
        self.apply_lifecycle_updates(&mut pass.dirty);
        if std::mem::take(&mut self.render_stability_pending) {
            pass.dirty.merge_continuous_level(DirtyLevel::Full);
        }
        pass
    }

    /// Take up what earlier passes left and bring what moves on its own up to now.
    pub(super) fn advance_pass(&mut self, pass: &mut Pass, turn: &mut Turn) {
        #[cfg(feature = "devtools")]
        self.ingest_pending_devtools_logs();
        turn.pacer.join_batched(&mut pass.dirty);
        // The last partial paint kept a terminal's previous native image. Present the
        // pending replacement now rather than when unrelated input next arrives.
        #[cfg(feature = "image")]
        if self.images.take_deferred() {
            pass.dirty.mark_paint();
        }
        #[cfg(feature = "terminal")]
        if let Some(wake) = &turn.terminal_waker {
            self.core.tree.set_terminal_mutation_waker(wake.clone());
        }
        self.advance_timers(&mut pass.dirty);
    }

    /// What there is to wait for before the pass goes on, besides events, as of `now`.
    pub(super) fn pass_wait(
        &self,
        pass: &Pass,
        turn: &mut Turn,
        has_event: bool,
        now: Instant,
    ) -> Wait {
        // The message a snapshot callback sent is its caller's answer; it must not wait for
        // unrelated input.
        let work = pass.dirty.is_dirty()
            || has_event
            || !self.core.queue.borrow().is_empty()
            || self.core.ctx.env().asks_for_a_frame()
            || self.core.has_pending_transcript_entries()
            || self.core.ctx.env().host_drag_and_drop.has_output()
            || (self.core.ctx.env().program_resume_host.get()
                && crate::program_resume::reporter::pending())
            || std::mem::take(&mut turn.snapshot_answered)
            || std::mem::take(&mut turn.unsettled);
        if work {
            return Wait::Now;
        }
        Wait::for_first([self.next_deadline(now), turn.pacer.deadline()])
    }

    pub(super) fn handle_event<S: Screen, E: EventSource>(
        &mut self,
        event: HostEvent,
        screen: &mut S,
        input: &mut InputQueue<E>,
        pass: &mut Pass,
        turn: &mut Turn,
    ) -> Result<()> {
        match event {
            HostEvent::ColorScheme(scheme) => {
                // A scheme change usually comes with a new palette: keep the re-probe.
                if self.apply_host_color_scheme(scheme) {
                    pass.dirty.mark_full();
                }
                self.request_host_terminal_color_refresh_from_event();
                return Ok(());
            }
            HostEvent::Palette(colors) => {
                if self.apply_host_terminal_colors(colors, true) {
                    pass.dirty.mark_full();
                }
                return Ok(());
            }
            HostEvent::DragAndDrop(event) => {
                let (level, started) = self.host_drag_and_drop(event);
                self.apply_root_update(&mut pass.dirty, level);
                if started {
                    pass.dirty.mark_full();
                }
                return Ok(());
            }
            HostEvent::Pointer(pointer) => self.mouse.sub_cell.set(pointer.sub_cell),
            _ => {}
        }
        let awaited = awaits_answer(&event);
        if awaited {
            let pane = self.focused_pane_output();
            turn.pacer.input_arrived(pane, self.clock_now());
        }
        let queued = self.messages_queued_through();
        // Whatever this event dirties is DevTools' own when it goes to the panel.
        let devtools_event = self.begin_devtools_event(&event, &pass.dirty);
        self.handle_input(event, screen, input, pass)?;
        self.end_devtools_event(devtools_event, &mut pass.dirty);
        let answer = self.messages_queued_through();
        if awaited && answer > queued {
            turn.pacer.answer_queued(answer);
        }
        Ok(())
    }

    fn handle_input<S: Screen, E: EventSource>(
        &mut self,
        event: HostEvent,
        screen: &mut S,
        input: &mut InputQueue<E>,
        pass: &mut Pass,
    ) -> Result<()> {
        let dirty = &mut pass.dirty;
        #[cfg(all(feature = "terminal", feature = "native-pane"))]
        match &event {
            HostEvent::Preedit(_)
                if self
                    .presentation
                    .send_composition(self.focus.focused, &event) =>
            {
                if self.preedit.take().is_some() {
                    dirty.mark_paint();
                }
                return Ok(());
            }
            HostEvent::Focus(false) => self.presentation.cancel_composition(),
            _ => {}
        }
        match event {
            HostEvent::Focus(true) => {
                self.set_window_focused(true, dirty);
                self.animation.reset_blink();
                self.request_host_terminal_color_refresh_from_event();
                dirty.mark_paint();
            }
            HostEvent::Focus(false) => {
                self.preedit = None;
                self.set_window_focused(false, dirty);
                self.side_tracker = Default::default();
                self.shift_pause.reset();
                self.pointer_modifiers.forget();
                self.set_held_modifiers(KeyMods::NONE, dirty);
                self.animation.reset_blink();
                dirty.mark_paint();
            }
            HostEvent::Key(key) => self.handle_key(key, dirty),
            HostEvent::Text(text) => {
                self.keyboard_input(dirty);
                self.animation.reset_blink();
                if self.preedit.take().is_some() {
                    dirty.mark_paint();
                }
                super::apply_dirty_level(dirty, self.type_text(&text));
            }
            HostEvent::Preedit(preedit) => {
                if preedit.text.is_empty() {
                    self.dismiss_keyboard_hover(dirty);
                } else {
                    self.keyboard_input(dirty);
                }
                self.animation.reset_blink();
                self.set_preedit(preedit);
                dirty.mark_paint();
            }
            HostEvent::Paste(text) => {
                self.keyboard_input(dirty);
                self.animation.reset_blink();
                if self.dispatch_focused_paste(text.as_str(), crate::PasteOrigin::Terminal) {
                    dirty.mark_layout();
                }
            }
            HostEvent::Pointer(pointer) if self.mouse_enabled => {
                pass.motion_only = self.handle_pointer(pointer, input, dirty)?;
            }
            HostEvent::Scroll(scroll) if self.mouse_enabled => {
                pass.motion_only = self.handle_scroll(scroll, input, dirty)?;
            }
            HostEvent::Resize(size) => {
                let size = input.last_resize(size)?;
                screen.resized(size);
                self.handle_resize(dirty);
                let cell = &self.core.ctx.env().host_cell;
                if size.cell_size.is_some() && cell.replace(size.cell_size) != size.cell_size {
                    pass.redraw(Redraw::CellSize);
                }
            }
            HostEvent::PointerLeft => self.apply_pointer_leave(dirty),
            HostEvent::DirectDrop(event) => {
                let level = self.core.on_direct_drop(event);
                self.apply_root_update(dirty, level);
            }
            HostEvent::FilesDropped(paths) => {
                let level = self.core.on_files_dropped(&paths);
                self.apply_root_update(dirty, level);
            }
            HostEvent::CloseRequested => {
                let level = self.core.on_close_requested();
                self.apply_root_update(dirty, level);
            }
            HostEvent::SemanticAction(action) => {
                self.handle_semantic_action(action, input, dirty)?;
            }
            HostEvent::Pointer(_)
            | HostEvent::Scroll(_)
            | HostEvent::ColorScheme(_)
            | HostEvent::Palette(_)
            | HostEvent::DragAndDrop(_) => {}
        }
        Ok(())
    }

    fn handle_resize(&mut self, dirty: &mut DirtyTracker) {
        // In inline mode, the next viewport follows the
        // previous cursor offset plus the live backend cursor. Repositioning
        // the cursor before draw pins the viewport and breaks shell reflow
        // following (fzf-style behavior).
        if matches!(self.drag.active, ActiveDrag::Scrollbar(_)) {
            self.drag.scrollbar_recalc = true;
        }
        #[cfg(feature = "image")]
        self.pause_images_after_resize();
        if matches!(self.surface.mode(), SurfaceMode::InlineTranscript { .. }) {
            self.surface.inline.transcript_expanded = true;
            self.surface.inline.transcript_reset_pending = true;
            self.surface.inline.expanded_live_viewport_height = 0;
            self.surface.inline.last_terminal_size = (0, 0);
            self.presentation.invalidate();
            self.last_scroll_frames.clear();
            crate::debug::internal_log!("[tui-lipan] dirty: resize (transcript expand)");
        } else {
            crate::debug::internal_log!("[tui-lipan] dirty: resize");
        }
        dirty.mark_full();
    }

    /// Run the updates an event caused, as far as `intake` allows.
    pub(super) fn run_updates(&mut self, pass: &mut Pass, intake: Intake) -> Result<()> {
        pass.behind = self.process_messages_in_time(&mut pass.dirty, intake)?;
        if self.apply_framework_commands() {
            pass.dirty.mark_full();
        }
        Ok(())
    }

    /// Take up what updates asked of the next frame.
    pub(super) fn settle_pass(&mut self, pass: &mut Pass, turn: &mut Turn) {
        if self.core.take_full_repaint_request() {
            pass.redraw(Redraw::App);
        }
        if self.apply_pending_devtools_request() {
            pass.redraw(Redraw::DevTools);
        }
        if self.core.ctx.env().focus_request.borrow().is_some() {
            pass.dirty.mark_full();
        }
        if self.apply_pending_title_request() {
            pass.dirty.mark_paint();
        }
        if self.core.has_pending_transcript_entries() {
            pass.dirty.mark_paint();
        }
        if self.surface.is_transcript() && self.surface.inline.transcript_reset_pending {
            pass.dirty.mark_full();
        }
        turn.pacer.messages_taken(self.messages_taken);
        turn.pacer.join_paced(&mut pass.dirty, self.clock_now());
        turn.pacer.pane_came_to(self.focused_pane_output());
    }

    /// The pane that has the focus, as its program has it now.
    fn focused_pane_output(&self) -> Option<PaneOutput> {
        #[cfg(feature = "terminal")]
        {
            let id = self.focus.focused?;
            if !self.core.tree.is_valid(id) {
                return None;
            }
            let crate::core::node::NodeKind::Terminal(pane) = &self.core.tree.node(id).kind else {
                return None;
            };
            Some(PaneOutput {
                pane: id,
                changes: pane.screen.as_ref()?.mutation_generation(),
            })
        }
        #[cfg(not(feature = "terminal"))]
        None
    }

    /// Bring the tree up to date and leave the drawing to the pass that handles the event behind
    /// this one's. That event acts on the props, focus and overlays this one produced, and a
    /// controlled input fed a stale value would collapse a typed string to its last character.
    pub(super) fn batch_pass<S: Screen>(
        &mut self,
        screen: &mut S,
        pass: &Pass,
        turn: &mut Turn,
    ) -> Result<()> {
        let frame = HeldFrame {
            level: self.reconcile_for_queued_input(screen, pass.dirty.level())?,
            continuous: pass.dirty.continuous_frame() || pass.motion_only,
            devtools_only: pass.dirty.devtools_input_only(),
        };
        turn.pacer.batch(frame, self.clock_now());
        #[cfg(feature = "profiling-tracing")]
        tracing::trace!(
            target: "tui_lipan::perf",
            "frame draw deferred: keyboard input queued",
        );
        Ok(())
    }

    /// Whether more queued keyboard input is to be handled before the pass draws, so a burst of
    /// keys (an unbracketed paste, key repeat) draws once. Forced redraws and inline surfaces are
    /// never held back, and the budget keeps a stream that never drains from starving frames.
    pub(super) fn batches_pass<E: EventSource>(
        &self,
        pass: &Pass,
        input: &mut InputQueue<E>,
        turn: &Turn,
    ) -> Result<bool> {
        Ok(pass.dirty.is_dirty()
            && pass.redraw.is_none()
            && !self.surface.is_inline()
            && !self.core.ctx.should_quit()
            && turn.pacer.may_batch(self.clock_now())
            && input.keyboard_is_next()?)
    }

    /// Draw what the pass dirtied.
    pub(super) fn draw_pass<S: Screen>(
        &mut self,
        screen: &mut S,
        pass: &Pass,
        turn: &mut Turn,
    ) -> Result<()> {
        self.frame_rendered = false;
        self.host_frame_presented = false;
        if pass.dirty.is_dirty() {
            turn.pacer.drawn();
        }
        #[cfg(feature = "devtools")]
        self.note_devtools_frame_provenance(&pass.dirty);
        match pass.dirty.level() {
            DirtyLevel::Full => {
                if let Some(cause) = pass.redraw {
                    screen.forget(cause);
                    self.presentation.invalidate();
                }
                self.render(screen)?;
            }
            DirtyLevel::LayoutOnly => self.render_layout_only(screen)?,
            DirtyLevel::PaintOnly => self.render_paint_only(screen)?,
            DirtyLevel::DamagePaintOnly => self.render_damage_paint_only(screen)?,
            #[cfg(feature = "terminal")]
            DirtyLevel::TerminalGraphicsOnly => self.render_terminal_graphics_only(screen)?,
            #[cfg(feature = "terminal")]
            DirtyLevel::TerminalPaintOnly => self.render_terminal_paint_only(screen)?,
            #[cfg(feature = "image")]
            DirtyLevel::ImageFramesOnly => {
                if !screen.draw_image_frames(self)? {
                    self.render_paint_only(screen)?;
                }
            }
            DirtyLevel::SurfaceMotionOnly => {
                if !screen.draw_surface_motion(self)? {
                    self.render_paint_only(screen)?;
                }
            }
            DirtyLevel::None => {}
        }
        #[cfg(feature = "image")]
        self.animation.advanced_images.clear();
        self.animation.motion_only_nodes.clear();
        self.animation.motion_only_overlays.clear();

        #[cfg(feature = "devtools")]
        {
            let now = self.clock_now();
            self.note_devtools_staleness(now);
            if self.devtools_panel_due(now).is_some_and(|due| due <= now) {
                self.render_devtools_panel_refresh(screen)?;
            }
        }

        if self.host_frame_presented {
            turn.pacer.presented(self.clock_now());
        }
        if self.frame_rendered {
            turn.unsettled = true;
            turn.snapshot_answered = self.apply_pending_ui_snapshot_request()?;
            turn.snapshot_answered |= self.deliver_painted_frame();
            #[cfg(feature = "terminal")]
            {
                turn.snapshot_answered |= self
                    .core
                    .ctx
                    .env()
                    .terminal_presentation_observers
                    .take_delivered();
            }
        }

        #[cfg(feature = "profiling-tracing")]
        tracing::trace!(
            target: "tui_lipan::perf",
            frame_ms = pass.started.elapsed().as_secs_f64() * 1000.0,
            dirty = ?pass.dirty.level()
        );
        Ok(())
    }
}

/// Whether whoever caused `event` waits to see what it did.
fn awaits_answer(event: &HostEvent) -> bool {
    match event {
        HostEvent::Key(key) => key.kind != KeyEventKind::Release,
        HostEvent::Text(_)
        | HostEvent::Preedit(_)
        | HostEvent::Paste(_)
        | HostEvent::Scroll(_)
        | HostEvent::SemanticAction(_) => true,
        HostEvent::Pointer(pointer) => !matches!(
            pointer.kind,
            HostPointerKind::Moved | HostPointerKind::Drag(_)
        ),
        _ => false,
    }
}
