//! An app driven by a host that has its own event loop.

#[cfg(feature = "terminal")]
use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::input_queue::{EventSource, InputQueue};
use super::late_paste::LatePaste;
use super::messages::Intake;
use super::pass::{Pass, Redraw, Turn};
use super::render_service::HostScreen;
use super::{AppRunner, RunnerEvent, SurfaceDriver};
use crate::Result;
use crate::app::App;
use crate::app::context::SurfaceMode;
use crate::backend::terminal_handoff::NoTerminal;
use crate::callback::CommandWake;
use crate::clipboard::asking::{AskingClipboard, ClipboardReads};
use crate::clipboard::{ClipboardError, ClipboardOperation, ClipboardProvider};
use crate::core::component::Component;
use crate::host::{HostEvent, HostProfile, HostServices, PresentOutcome, PresentationFrame, Wait};
use crate::style::{PointerShape, Rect};

/// An app a host drives.
///
/// The host [dispatches](Self::dispatch) events as they come and then [advances](Self::advance) the
/// app, which says what to wait for. When that is [`Wait::Now`], there is a [frame](Self::frame) to
/// present, whose outcome the host [reports](Self::presented).
///
/// Not `Send`: an app lives on the thread it was made on.
pub struct HostedApp<C: Component> {
    runner: AppRunner<C>,
    screen: HostScreen,
    input: InputQueue<Inbox>,
    turn: Turn,
    /// A frame is ready to be drawn, or drawn and not yet shown.
    ready: bool,
    redraw: Option<Redraw>,
    #[cfg(feature = "terminal")]
    terminals_changed: Rc<Cell<bool>>,
    modifier_reporting: bool,
    reads: Rc<ClipboardReads>,
    late_pastes: VecDeque<LatePaste>,
    told: Told,
    wake: Wake,
    #[cfg(feature = "devtools")]
    logs: Option<Arc<crate::debug::HostedLogs>>,
    #[cfg(feature = "devtools")]
    diagnostics: Rc<std::cell::RefCell<crate::core::nested::FrameDiagnostics>>,
    // Runner fields can run unmount and destructor code after HostedApp::drop returns.
    #[cfg(feature = "devtools")]
    log_scope_on_drop: Option<crate::debug::LogContextGuard>,
    // Dropped after the runner and host services, whose teardown can run app code.
    _no_terminal: NoTerminal,
}

/// Events the host has dispatched.
type Inbox = VecDeque<RunnerEvent>;

impl EventSource for Inbox {
    fn wait(&mut self, _timeout: Duration) -> Result<Option<RunnerEvent>> {
        Ok(self.pop_front())
    }

    fn poll(&mut self) -> Result<Option<RunnerEvent>> {
        Ok(self.pop_front())
    }
}

impl<C: Component> HostedApp<C> {
    /// Start an app on a host.
    ///
    /// The app fills the host whatever [`App`] says of a terminal's surface.
    pub fn new(
        mut app: App,
        component: C,
        props: C::Properties,
        profile: HostProfile,
        services: impl HostServices + 'static,
    ) -> Result<Self> {
        let no_terminal = NoTerminal::enter();
        crate::debug::init_logging();
        #[cfg(feature = "devtools")]
        let logs = app.devtools_config.logs.then(crate::debug::HostedLogs::new);
        #[cfg(feature = "devtools")]
        let _logs = crate::debug::LogContext::hosted(logs.as_ref()).enter();
        #[cfg(feature = "devtools")]
        let diagnostics = Rc::default();
        #[cfg(feature = "devtools")]
        let _diagnostics = FrameDiagnosticsScope::enter(&diagnostics);

        let services: Box<dyn HostServices> = Box::new(services);
        app.surface_mode = SurfaceMode::Fullscreen;
        // The host is asked for its colors, which costs nothing here.
        app.live_host_terminal_colors = true;
        let asks_host = app.clipboard_provider.is_none();
        if asks_host {
            let has_primary = services.has_primary_selection();
            // Until there is an app whose gate it can ask through.
            app.clipboard_provider = Some(Box::new(Primary(has_primary)));
            if app.clipboard_config.is_none() {
                app.clipboard_config = Some(
                    crate::clipboard::ClipboardConfig::for_primary_selection(has_primary),
                );
            }
        }
        let mut runner = AppRunner::with_clock(
            app,
            component,
            props,
            profile.clock,
            #[cfg(feature = "devtools")]
            logs.as_deref(),
        );
        runner.surface = SurfaceDriver::new(SurfaceMode::Fullscreen);
        #[cfg(feature = "devtools")]
        if let Some(logs) = &logs {
            let _ = logs.wake.set(runner.core.command_wake.clone());
        }

        let wake = Wake::install(&runner.core.command_wake);
        runner.core.wake_on_dispatch.set(true);
        #[cfg(feature = "terminal")]
        let terminals_changed = Rc::new(Cell::new(false));
        #[cfg_attr(not(feature = "terminal"), allow(unused_mut))]
        let mut turn = Turn::new(runner.frame_interval);
        #[cfg(feature = "terminal")]
        {
            let (changed, wake) = (terminals_changed.clone(), wake.clone());
            turn.terminal_waker = Some(Rc::new(move || {
                changed.set(true);
                wake.now();
            }));
        }

        runner.clipboard.leave_terminal();
        let env = runner.core.ctx.env();
        env.host_drag_and_drop
            .set_supported(services.supports_drag_and_drop());
        env.host.set_services(services);
        let reads = Rc::new(ClipboardReads::default());
        if asks_host {
            let provider = AskingClipboard::new(
                env.host.clone(),
                reads.clone(),
                env.host.has_primary_selection(),
            );
            runner.clipboard.replace_provider(Box::new(provider));
            runner.clipboard.set_reads(reads.clone());
            let clipboard = Rc::downgrade(&runner.clipboard);
            env.host.set_clipboard_reporter(Rc::new(move |error| {
                if let Some(clipboard) = clipboard.upgrade() {
                    clipboard.report_error(error);
                }
            }));
        }
        env.host_cell.set(Some(profile.cell_size));
        env.host_surface_limit.set(profile.max_surfaces);
        if let Some(scheme) = profile.color_scheme {
            env.set_host_color_scheme(scheme);
        }
        if let Some(palette) = profile.palette {
            runner.apply_host_terminal_colors(palette, false);
        }
        // Images are the host's from the start: none is encoded for a terminal.
        runner.images = crate::render::image_target::ImageTarget::host(profile.cell_size);
        runner.max_surfaces = profile.max_surfaces.max(1);
        let (columns, rows) = (profile.columns.max(1), profile.rows.max(1));
        runner.mount(Rect {
            x: 0,
            y: 0,
            w: columns,
            h: rows,
        });
        let mut hosted = Self {
            screen: HostScreen::new(columns, rows, profile.cell_size, profile.max_surfaces),
            input: InputQueue::new(Inbox::new()),
            turn,
            reads,
            late_pastes: VecDeque::new(),
            told: Told::default(),
            _no_terminal: no_terminal,
            ready: true,
            redraw: Some(Redraw::App),
            #[cfg(feature = "terminal")]
            terminals_changed,
            modifier_reporting: false,
            wake,
            #[cfg(feature = "devtools")]
            logs,
            #[cfg(feature = "devtools")]
            diagnostics,
            #[cfg(feature = "devtools")]
            log_scope_on_drop: None,
            runner,
        };
        #[cfg(feature = "native-render")]
        {
            hosted.screen.native = profile.native_rendering.then_some((
                profile.native_text,
                profile.native_paragraphs,
                profile.native_links,
            ));
        }
        hosted.sync_render_palette();
        Ok(hosted)
    }

    /// Have `wake` called, from any thread, when the app has something to do that no event told the
    /// host of, such as the result of background work. The host answers by advancing the app, and
    /// is not woken again before it does.
    pub fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        #[cfg(feature = "devtools")]
        let _logs = crate::debug::LogContext::hosted(self.logs.as_ref()).enter();
        self.wake.set(wake);
    }

    /// Tell the app what happened. It is handled when the app is next advanced, together with all
    /// else dispatched before.
    pub fn dispatch(&mut self, event: HostEvent) {
        self.input.source().push_back(RunnerEvent::Host(event));
    }

    /// Produce a full frame on the next pass, even when the app has no new damage.
    ///
    /// The host can use this after changing a presentation setting that leaves the grid intact.
    pub fn request_redraw(&mut self) {
        self.redraw = Some(
            self.redraw
                .map_or(Redraw::App, |cause| cause.max(Redraw::App)),
        );
        self.ready = true;
    }

    /// Handle what was dispatched, run what is due, and say what to wait for. The host advances the
    /// app whenever it dispatched something, was woken, showed a frame, or the wait is over.
    ///
    /// A command that runs on this thread ([`Command::on_ui_thread`](crate::Command::on_ui_thread))
    /// runs in here, and the host gets no answer until it is done.
    pub fn advance(&mut self) -> Result<Wait> {
        #[cfg(feature = "devtools")]
        let _diagnostics = FrameDiagnosticsScope::enter(&self.diagnostics);
        #[cfg(feature = "devtools")]
        let _logs = crate::debug::LogContext::hosted(self.logs.as_ref()).enter();
        struct SuppressDispatchWake(Rc<std::cell::Cell<bool>>);
        impl Drop for SuppressDispatchWake {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        self.runner.core.wake_on_dispatch.set(false);
        let _suppress_dispatch_wake =
            SuppressDispatchWake(Rc::clone(&self.runner.core.wake_on_dispatch));
        self.wake.taken();
        loop {
            if self.runner.core.ctx.should_quit() {
                return Ok(Wait::Exit);
            }
            self.turn.unsettled = false;
            let mut pass = self.runner.start_pass();
            self.sync_modifier_reporting(&mut pass);
            self.runner.advance_pass(&mut pass, &mut self.turn);
            #[cfg(feature = "terminal")]
            if self.terminals_changed.replace(false) {
                pass.dirty.mark_terminal_graphics();
            }
            if self.runner.adopt_mouse_capture_preference() {
                pass.dirty.mark_full();
            }
            // Input that waits is handled first, after what the last input sent.
            let taken = self.runner.messages_taken;
            let intake = if self.input.peek()?.is_some() && !self.keys_held()? {
                Intake::Through(self.turn.pacer.answer().unwrap_or(taken))
            } else {
                self.turn.pacer.intake(taken, false)
            };
            self.runner.run_updates(&mut pass, intake)?;
            let queued = self.runner.messages_queued_through();
            let pasted = self.finish_late_pastes(&mut pass);
            let answer = self.runner.messages_queued_through();
            if answer > queued {
                // What the paste sent answers the input that asked for it.
                self.turn.pacer.answer_queued(answer);
            }
            // Keys wait behind a paste, so that they come after it and act on what it produced.
            let held = pasted || self.keys_held()?;
            let event = if held {
                None
            } else {
                self.input.wait(Duration::ZERO)?
            };
            let had_event = pasted || event.is_some();
            if let Some(RunnerEvent::Host(event)) = event {
                self.handle_event(event, &mut pass)?;
            }
            if had_event {
                let intake = self
                    .turn
                    .pacer
                    .intake(self.runner.messages_taken, pass.dirty.is_dirty());
                self.runner.run_updates(&mut pass, intake)?;
            }
            self.ask_host(&mut pass);
            self.runner.settle_pass(&mut pass, &mut self.turn);
            self.redraw = self.redraw.max(pass.redraw_cause());
            if self.runner.core.ctx.should_quit() {
                return Ok(Wait::Exit);
            }

            if self.input.peek()?.is_some() && !self.keys_held()? {
                if pass.dirty.is_dirty() {
                    self.runner
                        .batch_pass(&mut self.screen, &pass, &mut self.turn)?;
                }
                continue;
            }
            let now = self.runner.clock_now();
            if pass.dirty.is_dirty() && !self.turn.pacer.hold(pass.frame(), pass.behind, now) {
                self.turn.pacer.batch(pass.frame(), now);
                self.ready = true;
            }
            // The panel is rebuilt while a frame is drawn, also when the app has nothing to show.
            #[cfg(feature = "devtools")]
            {
                self.runner.note_devtools_staleness(now);
                let due = self.runner.devtools_panel_due(now);
                self.ready |= due.is_some_and(|due| due <= now);
            }
            // The frame is not kept waiting. The host advances again after it.
            if self.ready {
                self.sync_render_palette();
                return Ok(Wait::Now);
            }
            // What a pass asked for is taken up when the next one starts.
            if had_event {
                continue;
            }
            self.tell_host_immediate();
            let wait = self
                .runner
                .pass_wait(&Pass::new(), &mut self.turn, false, now);
            return Ok(match (wait, self.late_pastes.front()) {
                (Wait::Idle, Some(late)) => Wait::Until(late.given_up),
                (Wait::Until(due), Some(late)) => Wait::Until(due.min(late.given_up)),
                _ => wait,
            });
        }
    }

    /// The frame to present, or `None` when the host shows everything. The app's, not a copy:
    /// nothing else can be asked of the app while it is held.
    ///
    /// A frame whose outcome is not [reported](Self::presented) counts as not presented, and what
    /// it changed is part of the next one.
    pub fn frame(&mut self) -> Result<Option<PresentationFrame<'_>>> {
        #[cfg(feature = "devtools")]
        let _diagnostics = FrameDiagnosticsScope::enter(&self.diagnostics);
        #[cfg(feature = "devtools")]
        let _logs = crate::debug::LogContext::hosted(self.logs.as_ref()).enter();
        self.ready = false;
        let mut pass = Pass::new();
        self.turn.pacer.join_batched(&mut pass.dirty);
        let now = self.runner.clock_now();
        self.turn.pacer.join_paced(&mut pass.dirty, now);
        if let Some(cause) = self.redraw.take() {
            pass.redraw(cause);
        }
        self.runner
            .draw_pass(&mut self.screen, &pass, &mut self.turn)?;
        self.tell_host();
        #[cfg(all(feature = "native-pane", feature = "terminal"))]
        if let Some(cell) = self.runner.core.ctx.env().host_cell.get() {
            let env = self.runner.core.ctx.env();
            let _registry = crate::animation::registry::set_render_registry(
                std::rc::Rc::clone(&env.animations),
                env.clock.elapsed(),
                crate::animation::registry::PaintExtent::Partial,
            );
            self.runner.presentation.sync_panes(
                &self.runner.core.tree,
                self.runner.focus.focused,
                cell,
                self.runner.max_surfaces,
                self.runner.focused_preedit().is_some(),
                matches!(self.screen.native, Some((_, true, true))),
            );
        }
        Ok(self.runner.presentation_frame())
    }

    /// Report what became of the frame of `generation`. The report of an older frame than the last
    /// is ignored.
    ///
    /// After [`PresentOutcome::Lost`], the next [`Self::advance`] asks for the frame again.
    pub fn presented(&mut self, generation: u64, outcome: PresentOutcome) {
        #[cfg(feature = "devtools")]
        let _diagnostics = FrameDiagnosticsScope::enter(&self.diagnostics);
        #[cfg(feature = "devtools")]
        let _logs = crate::debug::LogContext::hosted(self.logs.as_ref()).enter();
        let Some(released) = self.runner.presentation.presented(generation, outcome) else {
            return;
        };
        match outcome {
            PresentOutcome::Presented => {
                let now = self.runner.clock_now();
                self.turn.pacer.presented(now);
            }
            PresentOutcome::NotPresented => {}
            PresentOutcome::Lost => self.ready = true,
        }
        #[cfg(feature = "terminal")]
        self.runner
            .core
            .ctx
            .env()
            .terminal_presentation_observers
            .deliver(released.tokens);
        #[cfg(not(feature = "terminal"))]
        let _ = released;
    }

    /// Count of frames that updated split-surface geometry without repainting cell buffers.
    #[cfg(test)]
    pub(crate) fn surface_motion_draws_for_test(&self) -> u64 {
        self.screen.surface_motion_draws
    }

    /// Let `time` pass, for an app whose clock the host drives
    /// ([`ClockMode::Controlled`](crate::automation::ClockMode::Controlled)).
    pub fn advance_clock(&mut self, time: Duration) {
        self.runner.core.ctx.env().advance_clock(time);
    }

    /// Snapshot the current semantic tree for accessibility bridges and assistive technologies.
    ///
    /// Computing the tree walks the realized layout tree, so hosts should only call this when
    /// accessibility is active and the UI has changed.
    pub fn semantics(&self) -> crate::automation::SemanticTree {
        self.hosted_semantics(false)
    }

    /// Project visible table cells plus the active cursor, retaining logical counts and IDs.
    /// All other widgets use the same projection as [`Self::semantics`].
    pub fn semantics_with_windowed_tables(&self) -> crate::automation::SemanticTree {
        self.hosted_semantics(true)
    }

    fn hosted_semantics(&self, windowed: bool) -> crate::automation::SemanticTree {
        let tree = self
            .runner
            .core
            .table_projection(self.runner.focus.focused, windowed);
        #[cfg(all(feature = "terminal", feature = "native-pane"))]
        let tree = {
            let mut tree = tree;
            self.runner.presentation.pane_semantics(&mut tree);
            tree
        };
        tree
    }

    /// Whether the semantic tree changed outside a frame since the last call, such as through
    /// [`Context::announce`](crate::Context::announce), and needs [`Self::semantics`] again.
    ///
    /// Call it after [`Self::advance`]. A host that mirrors the tree to assistive technology
    /// refreshes it on a presented frame and whenever this is `true`, which needs no repaint.
    pub fn take_semantics_changed(&mut self) -> bool {
        self.runner
            .core
            .ctx
            .env()
            .announcement_changed
            .replace(false)
    }

    fn handle_event(&mut self, event: HostEvent, pass: &mut Pass) -> Result<()> {
        self.reads.set_open(true);
        let handled = self.runner.handle_event(
            event,
            &mut self.screen,
            &mut self.input,
            pass,
            &mut self.turn,
        );
        self.reads.set_open(false);
        handled?;
        self.late_pastes
            .extend(self.runner.begin_late_paste(&self.reads));
        Ok(())
    }

    /// Whether what is next waits behind a paste.
    fn keys_held(&mut self) -> Result<bool> {
        Ok(!self.late_pastes.is_empty() && self.input.keyboard_is_next()?)
    }

    /// Paste what the host's clipboard has answered with. Returns whether there was a paste to do.
    fn finish_late_pastes(&mut self, pass: &mut Pass) -> bool {
        let Some(first) = self.late_pastes.front() else {
            return false;
        };
        if self.reads.is_waiting() {
            if self.runner.clock_now() >= first.given_up {
                self.late_pastes.clear();
                self.reads.finish();
            }
            return false;
        }
        // One at a time, as the next acts on what it produced.
        let Some(late) = self.late_pastes.pop_front() else {
            return false;
        };
        self.reads.set_open(true);
        self.runner.finish_late_paste(&late);
        self.reads.set_open(false);
        if let Some(again) = self.runner.begin_late_paste(&self.reads) {
            self.late_pastes.push_front(again);
        }
        if self.late_pastes.is_empty() {
            self.reads.finish();
        }
        pass.dirty.mark_full();
        true
    }

    /// Ask the host what the app wants to know of it, and for what it wants dragged.
    fn ask_host(&mut self, pass: &mut Pass) {
        let host = self.runner.core.ctx.env().host.clone();
        if self.runner.take_host_terminal_color_refresh_request() {
            if let Some(scheme) = host.ask("color scheme", |host| host.color_scheme())
                && self.runner.apply_host_color_scheme(scheme)
            {
                pass.dirty.mark_full();
            }
            if let Some(palette) = host.ask("palette", |host| host.palette())
                && self.runner.apply_host_terminal_colors(palette, false)
            {
                pass.redraw(Redraw::HostColors);
            }
        }
        self.runner.core.sync_host_drag_offering();
        let channel = &self.runner.core.ctx.env().host_drag_and_drop;
        if channel.has_output() {
            let output = channel.take_output();
            for (_, body) in crate::dnd::OscScanner::default().scan(&output) {
                for command in self.told.drag_and_drop.push_body(&body) {
                    host.ask("drag and drop", |host| host.drag_and_drop(&command));
                }
            }
        }
    }

    /// Tell the host what it shows besides the frame, where that changed.
    fn tell_host(&mut self) {
        self.tell_host_immediate();
        let host = &self.runner.core.ctx.env().host;
        let caret = self.runner.caret_area();
        if self.told.caret != caret {
            self.told.caret = caret;
            host.ask("caret area", |host| host.set_caret_area(caret));
        }
    }

    /// Tell the host what can change without a new frame, where that changed.
    fn tell_host_immediate(&mut self) {
        self.sync_render_palette();
        let host = &self.runner.core.ctx.env().host;
        if self.told.title != self.runner.title {
            self.told.title = self.runner.title.clone();
            if let Some(title) = &self.told.title {
                host.ask("title", |host| host.set_title(title));
            }
        }
        let pointer = self.runner.wanted_pointer();
        if self.told.pointer != pointer {
            self.told.pointer = pointer;
            host.ask("pointer", |host| host.set_pointer(pointer));
        }
    }

    fn sync_render_palette(&mut self) {
        let Some(palette) = self.runner.effective_render_palette() else {
            return;
        };
        if self.told.render_palette == Some(palette) {
            return;
        }
        self.told.render_palette = Some(palette);
        let host = &self.runner.core.ctx.env().host;
        host.ask("render palette", |host| host.set_render_palette(palette));
    }

    /// A host reports all keys, and the app hears of those it asked for.
    fn sync_modifier_reporting(&mut self, pass: &mut Pass) {
        let reporting = self.runner.wants_modifier_reporting();
        if reporting != self.modifier_reporting {
            self.modifier_reporting = reporting;
            self.runner
                .modifier_reporting_changed(reporting, &mut pass.dirty);
        }
    }
}

impl<C: Component> Drop for HostedApp<C> {
    fn drop(&mut self) {
        #[cfg(feature = "devtools")]
        {
            self.log_scope_on_drop =
                Some(crate::debug::LogContext::hosted(self.logs.as_ref()).enter());
        }
        self.runner.core.command_wake.set_hook(None);
        let host_waker = self.wake.host().take();
        drop(host_waker);
    }
}

/// Keep diagnostics gathered during a batched reconcile with the window that will draw it.
#[cfg(feature = "devtools")]
struct FrameDiagnosticsScope {
    runtime: Rc<std::cell::RefCell<crate::core::nested::FrameDiagnostics>>,
    previous: crate::core::nested::FrameDiagnostics,
}

#[cfg(feature = "devtools")]
impl FrameDiagnosticsScope {
    fn enter(runtime: &Rc<std::cell::RefCell<crate::core::nested::FrameDiagnostics>>) -> Self {
        Self {
            runtime: runtime.clone(),
            previous: runtime.take().replace_current(),
        }
    }
}

#[cfg(feature = "devtools")]
impl Drop for FrameDiagnosticsScope {
    fn drop(&mut self) {
        self.runtime
            .replace(std::mem::take(&mut self.previous).replace_current());
    }
}

/// Says whether there is a primary selection, which an app's clipboard is set up by.
struct Primary(bool);

impl ClipboardProvider for Primary {
    fn read_clipboard_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::ReadClipboard,
        ))
    }

    fn write_clipboard_text(&mut self, _text: &str) -> std::result::Result<(), ClipboardError> {
        Err(ClipboardError::unsupported(
            ClipboardOperation::WriteClipboard,
        ))
    }

    fn supports_primary_selection(&self) -> bool {
        self.0
    }
}

/// What the host has been told.
#[derive(Default)]
struct Told {
    title: Option<String>,
    pointer: Option<PointerShape>,
    caret: Option<Rect>,
    render_palette: Option<Option<crate::style::HostTerminalColors>>,
    drag_and_drop: crate::dnd::CommandDecoder,
}

/// Wakes the host, once until it has advanced the app.
#[derive(Clone)]
struct Wake(Arc<WakeInner>);

struct WakeInner {
    called: AtomicBool,
    host: std::sync::Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl Wake {
    fn install(commands: &CommandWake) -> Self {
        let wake = Self(Arc::new(WakeInner {
            called: AtomicBool::new(false),
            host: std::sync::Mutex::new(None),
        }));
        let hook = wake.clone();
        commands.set_hook(Some(Arc::new(move || hook.now())));
        wake
    }

    fn set(&self, wake: Arc<dyn Fn() + Send + Sync>) {
        *self.host() = Some(wake);
        // It may have missed something.
        if self.0.called.load(Ordering::Acquire) {
            self.call();
        }
    }

    fn taken(&self) {
        self.0.called.store(false, Ordering::Release);
    }

    fn now(&self) {
        if !self.0.called.swap(true, Ordering::AcqRel) {
            self.call();
        }
    }

    fn call(&self) {
        let host = self.host().clone();
        if let Some(wake) = host {
            wake();
        }
    }

    fn host(&self) -> std::sync::MutexGuard<'_, Option<Arc<dyn Fn() + Send + Sync>>> {
        self.0
            .host
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

trait HostedInstance {
    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>);
    fn dispatch(&mut self, event: HostEvent);
    fn request_redraw(&mut self);
    fn advance(&mut self) -> Result<Wait>;
    fn frame(&mut self) -> Result<Option<PresentationFrame<'_>>>;
    fn presented(&mut self, generation: u64, outcome: PresentOutcome);
    fn semantics(&self) -> crate::automation::SemanticTree;
    fn take_semantics_changed(&mut self) -> bool;
    fn advance_clock(&mut self, time: Duration);
}

impl<C: Component + 'static> HostedInstance for HostedApp<C> {
    fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        HostedApp::set_waker(self, wake);
    }

    fn dispatch(&mut self, event: HostEvent) {
        HostedApp::dispatch(self, event);
    }

    fn request_redraw(&mut self) {
        HostedApp::request_redraw(self);
    }

    fn advance(&mut self) -> Result<Wait> {
        HostedApp::advance(self)
    }

    fn frame(&mut self) -> Result<Option<PresentationFrame<'_>>> {
        HostedApp::frame(self)
    }

    fn presented(&mut self, generation: u64, outcome: PresentOutcome) {
        HostedApp::presented(self, generation, outcome);
    }

    fn semantics(&self) -> crate::automation::SemanticTree {
        HostedApp::semantics(self)
    }

    fn take_semantics_changed(&mut self) -> bool {
        HostedApp::take_semantics_changed(self)
    }

    fn advance_clock(&mut self, time: Duration) {
        HostedApp::advance_clock(self, time);
    }
}

/// A type-erased [`HostedApp`] driven by a multi-window host.
///
/// Lets a host manage windows that mount different root [`Component`] types side by side.
pub struct BoxedHostedApp {
    inner: Box<dyn HostedInstance>,
}

impl BoxedHostedApp {
    /// Erase the root component type of `app`.
    pub fn new<C: Component + 'static>(app: HostedApp<C>) -> Self {
        Self {
            inner: Box::new(app),
        }
    }

    /// See [`HostedApp::set_waker`].
    pub fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.inner.set_waker(wake);
    }

    /// See [`HostedApp::dispatch`].
    pub fn dispatch(&mut self, event: HostEvent) {
        self.inner.dispatch(event);
    }

    /// See [`HostedApp::request_redraw`].
    pub fn request_redraw(&mut self) {
        self.inner.request_redraw();
    }

    /// See [`HostedApp::advance`].
    pub fn advance(&mut self) -> Result<Wait> {
        self.inner.advance()
    }

    /// See [`HostedApp::frame`].
    pub fn frame(&mut self) -> Result<Option<PresentationFrame<'_>>> {
        self.inner.frame()
    }

    /// See [`HostedApp::presented`].
    pub fn presented(&mut self, generation: u64, outcome: PresentOutcome) {
        self.inner.presented(generation, outcome);
    }

    /// See [`HostedApp::semantics`].
    pub fn semantics(&self) -> crate::automation::SemanticTree {
        self.inner.semantics()
    }

    /// See [`HostedApp::take_semantics_changed`].
    pub fn take_semantics_changed(&mut self) -> bool {
        self.inner.take_semantics_changed()
    }

    /// See [`HostedApp::advance_clock`].
    pub fn advance_clock(&mut self, time: Duration) {
        self.inner.advance_clock(time);
    }
}

impl<C: Component + 'static> From<HostedApp<C>> for BoxedHostedApp {
    fn from(app: HostedApp<C>) -> Self {
        Self::new(app)
    }
}

#[cfg(test)]
mod answer_tests;
#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod input_tests;
#[cfg(all(test, feature = "terminal"))]
mod mouse_command_tests;
#[cfg(all(test, feature = "native-render"))]
mod native_render_tests;
#[cfg(test)]
mod paste_tests;
#[cfg(test)]
mod surface_tests;

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::automation::ClockMode;
    use crate::clipboard::ClipboardContent;
    use crate::host::{ClipboardFormat, ClipboardSelection, Reply};
    use crate::host::{Damage, HostSize};
    use crate::host::{HostPointer, HostPointerKind, PixelSize};
    use crate::prelude::*;

    const CELL: PixelSize = PixelSize {
        width: 10,
        height: 20,
    };

    /// Types what it is told, and counts its views.
    #[derive(Default)]
    struct Typist {
        views: Rc<Cell<usize>>,
        // Only the background-work test needs a startup command and its completion wake.
        command_link: Option<std::sync::mpsc::Sender<CommandLink<String>>>,
    }

    impl Component for Typist {
        type Message = String;
        type Properties = ();
        type State = String;

        fn create_state(&self, _: &()) -> String {
            String::new()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            let Some(send) = self.command_link.take() else {
                return Update::none();
            };
            Update::command_only(ctx.link().command(move |link| {
                let _ = send.send(link);
            }))
        }

        fn update(&mut self, text: String, ctx: &mut Context<Self>) -> Update {
            ctx.state = text;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.views.set(self.views.get() + 1);
            VStack::new()
                .child(
                    Input::new(ctx.state.clone()).on_change(
                        ctx.link()
                            .callback(|change: InputEvent| change.value.to_string()),
                    ),
                )
                .into()
        }
    }

    pub(super) fn key(ch: char) -> HostEvent {
        HostEvent::Key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE))
    }

    fn host<C: Component<Properties = ()>>(component: C) -> HostedApp<C> {
        HostedApp::new(
            App::new().focus_policy(crate::FocusPolicy::Auto),
            component,
            (),
            HostProfile::new(20, 4, CELL),
            (),
        )
        .expect("app")
    }

    /// The text a frame shows, `None` when there is no frame.
    fn shown<C: Component>(app: &mut HostedApp<C>, outcome: PresentOutcome) -> Option<String> {
        let frame = app.frame().expect("frame")?;
        let generation = frame.generation;
        let rows = frame.surfaces[0].cells.rows();
        let text = rows
            .flatten()
            .map(|cell| cell.symbol().to_owned())
            .collect();
        app.presented(generation, outcome);
        Some(text)
    }

    #[test]
    fn a_burst_of_keys_is_one_frame_in_which_each_saw_the_last() {
        let typist = Typist::default();
        let views = typist.views.clone();
        let mut app = host(typist);
        assert_eq!(app.advance().unwrap(), Wait::Now);
        shown(&mut app, PresentOutcome::Presented).expect("the first frame");

        for ch in "hello".chars() {
            app.dispatch(key(ch));
        }
        let before = views.get();
        assert_eq!(app.advance().unwrap(), Wait::Now);
        assert!(views.get() > before, "the keys acted on what they produced");
        let text = shown(&mut app, PresentOutcome::Presented).expect("a frame");
        assert!(text.contains("hello"), "{text}");
        assert!(app.frame().unwrap().is_none(), "one frame for all of them");
    }

    #[test]
    fn an_app_with_nothing_to_do_waits_for_events_alone() {
        let mut app = host(Typist::default());
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        assert_eq!(app.advance().unwrap(), Wait::Idle);
        assert!(app.frame().unwrap().is_none());
        app.dispatch(HostEvent::Pointer(HostPointer::new(
            HostPointerKind::Moved,
            3,
            3,
        )));
        assert_eq!(app.advance().unwrap(), Wait::Idle, "nothing shows it");
    }

    /// OSC 7577 belongs to a native terminal. A hosted app asking for it has nothing to write, so
    /// the request must not keep its host, or any other window in the process, awake.
    #[test]
    fn a_program_resume_request_does_not_keep_a_hosted_app_awake() {
        struct Resumable;
        impl Component for Resumable {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                ctx.set_program_resume(crate::program_resume::ProgramResume::new(["resumable"]));
                Update::none()
            }

            fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _: &Context<Self>) -> Element {
                VStack::new().into()
            }
        }

        let mut app = host(Resumable);
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        assert_eq!(app.advance().unwrap(), Wait::Idle);
    }

    /// Choosing a widget changes nothing in the app, so the panel has to ask for its own frame.
    #[cfg(feature = "devtools")]
    #[test]
    fn choosing_a_widget_in_devtools_reaches_the_host() {
        let mut app = host(Typist::default());
        app.dispatch(HostEvent::Resize(HostSize::new(60, 20)));
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        let shift = KeyMods {
            shift: true,
            ..KeyMods::NONE
        };
        app.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::F(12), shift)));
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        while app.advance().unwrap() == Wait::Now {
            shown(&mut app, PresentOutcome::Presented);
        }

        app.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::Up, shift)));
        assert_eq!(app.advance().unwrap(), Wait::Now);
        assert!(shown(&mut app, PresentOutcome::Presented).is_some());
    }

    #[test]
    fn a_host_can_request_one_full_frame_without_a_resize() {
        let mut app = host(Typist::default());
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented).expect("initial frame");
        assert_eq!(app.advance().unwrap(), Wait::Idle);

        app.request_redraw();
        assert_eq!(app.advance().unwrap(), Wait::Now);
        shown(&mut app, PresentOutcome::Presented).expect("requested frame");
        assert_eq!(app.advance().unwrap(), Wait::Idle);
    }

    #[test]
    fn a_frame_that_did_not_show_is_part_of_the_next() {
        let mut app = host(Typist::default());
        app.advance().unwrap();
        let first = shown(&mut app, PresentOutcome::NotPresented).expect("a frame");
        assert_eq!(
            shown(&mut app, PresentOutcome::Presented),
            Some(first.clone())
        );

        app.dispatch(key('a'));
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Lost).expect("a frame");
        assert_eq!(app.advance().unwrap(), Wait::Now, "to be drawn again");
        let frame = app.frame().unwrap().expect("the frame again");
        assert_eq!(frame.surfaces[0].damage, Damage::Full);
        let generation = frame.generation;
        app.presented(generation, PresentOutcome::Presented);
        assert_eq!(app.advance().unwrap(), Wait::Idle);
    }

    #[test]
    fn background_work_wakes_the_host() {
        let (send, late) = std::sync::mpsc::channel();
        let mut app = host(Typist {
            command_link: Some(send),
            ..Typist::default()
        });
        let woken = Arc::new(AtomicUsize::new(0));
        let count = woken.clone();
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        app.advance().unwrap();
        app.set_waker(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        let link = late.recv_timeout(Duration::from_secs(5)).expect("a link");
        // The command ends when it likes, and wakes the host for that.
        let before = woken.load(Ordering::SeqCst);
        app.advance().unwrap();
        std::thread::spawn(move || {
            link.send("one".into());
            link.send("two".into());
        })
        .join()
        .unwrap();
        assert!(woken.load(Ordering::SeqCst) > before);
        assert_eq!(app.advance().unwrap(), Wait::Now);
        let text = shown(&mut app, PresentOutcome::Presented).expect("a frame");
        assert!(text.contains("two"), "{text}");
    }

    #[test]
    fn an_app_that_keeps_sending_itself_messages_still_shows_frames() {
        struct Restless;

        impl Component for Restless {
            type Message = ();
            type Properties = ();
            type State = usize;

            fn create_state(&self, _: &()) -> usize {
                0
            }

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                ctx.link().send(());
                Update::none()
            }

            fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
                ctx.state += 1;
                // Not for ever, so that a failure ends.
                if ctx.state < 20_000_000 {
                    ctx.link().send(());
                }
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                Text::new(ctx.state.to_string()).into()
            }
        }

        let mut app = host(Restless);
        for _ in 0..3 {
            assert_eq!(app.advance().unwrap(), Wait::Now);
            shown(&mut app, PresentOutcome::Presented);
        }
        assert!(app.runner.core.ctx.state < 10_000_000);
        app.dispatch(HostEvent::CloseRequested);
        while app.advance().unwrap() != Wait::Exit {}
    }

    #[test]
    fn more_messages_than_there_is_time_for_keep_neither_input_nor_frames_waiting() {
        struct Busy(Rc<Cell<bool>>);

        impl Component for Busy {
            type Message = usize;
            type Properties = ();
            type State = (usize, Option<usize>);

            fn create_state(&self, _: &()) -> Self::State {
                (0, None)
            }

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                Update::command_only(ctx.link().command(|link| {
                    for message in 0..5000 {
                        link.send(message);
                    }
                }))
            }

            fn update(&mut self, message: usize, ctx: &mut Context<Self>) -> Update {
                // A key's own.
                if message == usize::MAX {
                    ctx.state.1 = Some(ctx.state.0);
                    return Update::full();
                }
                assert_eq!(message, ctx.state.0, "in order");
                ctx.state.0 += 1;
                if self.0.get() {
                    std::thread::sleep(Duration::from_micros(100));
                }
                Update::full()
            }

            fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
                ctx.link().send(usize::MAX);
                KeyUpdate::handled(Update::none())
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                Text::new(format!("{:?}", ctx.state)).into()
            }
        }

        let slow = Rc::new(Cell::new(true));
        let mut app = host(Busy(slow.clone()));
        while app.runner.core.ctx.state.0 == 0 {
            app.advance().unwrap();
            shown(&mut app, PresentOutcome::Presented);
        }
        app.dispatch(key('a'));
        let mut frames = 0;
        while app.runner.core.ctx.state.1.is_none() {
            assert_eq!(app.advance().unwrap(), Wait::Now);
            frames += usize::from(shown(&mut app, PresentOutcome::Presented).is_some());
        }
        assert!(
            app.runner.core.ctx.state.0 < 2500,
            "{:?}",
            app.runner.core.ctx.state
        );
        slow.set(false);
        while app.runner.core.ctx.state.0 < 5000 {
            app.advance().unwrap();
            frames += usize::from(shown(&mut app, PresentOutcome::Presented).is_some());
        }
        assert!(frames > 0);
    }

    #[test]
    fn a_host_that_was_woken_is_not_woken_again_before_it_looks() {
        let woken = Arc::new(AtomicUsize::new(0));
        let count = woken.clone();
        let wake = Wake::install(&CommandWake::default());
        wake.now();
        wake.set(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        assert_eq!(woken.load(Ordering::SeqCst), 1, "it missed one");
        wake.now();
        assert_eq!(woken.load(Ordering::SeqCst), 1);
        wake.taken();
        wake.now();
        wake.now();
        assert_eq!(woken.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn resizes_in_a_row_come_to_one_layout() {
        let typist = Typist::default();
        let views = typist.views.clone();
        let mut app = host(typist);
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        let before = views.get();
        for columns in 21..40 {
            app.dispatch(HostEvent::Resize(HostSize::new(columns, 5)));
        }
        app.advance().unwrap();
        let frame = app.frame().unwrap().expect("a frame");
        let cells = frame.surfaces[0].cells;
        assert_eq!((cells.width(), cells.height()), (39, 5));
        assert_eq!(views.get() - before, 1);
    }

    #[test]
    fn a_close_request_is_the_app_s_to_answer() {
        struct Unsaved;
        impl Component for Unsaved {
            type Message = ();
            type Properties = ();
            type State = bool;

            fn create_state(&self, _: &()) -> bool {
                false
            }

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn on_close_requested(&mut self, ctx: &mut Context<Self>) -> Update {
                if std::mem::replace(&mut ctx.state, true) {
                    ctx.quit();
                }
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                Text::new(if ctx.state { "Save first?" } else { "" }).into()
            }
        }

        let mut app = host(Typist::default());
        app.dispatch(HostEvent::CloseRequested);
        assert_eq!(app.advance().unwrap(), Wait::Exit);

        let mut app = host(Unsaved);
        app.dispatch(HostEvent::CloseRequested);
        assert_eq!(app.advance().unwrap(), Wait::Now);
        let text = shown(&mut app, PresentOutcome::Presented).expect("a frame");
        assert!(text.contains("Save first?"), "{text}");
        app.dispatch(HostEvent::CloseRequested);
        assert_eq!(app.advance().unwrap(), Wait::Exit);
    }

    #[test]
    fn the_host_is_told_what_shows_besides_the_frame_when_it_changes() {
        use crate::host::{HostCall, RecordingHost};

        let host = RecordingHost::default();
        let mut app = HostedApp::new(
            App::new()
                .title("start")
                .focus_policy(crate::FocusPolicy::Auto),
            Typist::default(),
            (),
            HostProfile::new(20, 4, CELL),
            host.clone(),
        )
        .expect("app");
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        let told = host.take();
        assert_eq!(told[0], HostCall::Title("start".into()));
        let HostCall::CaretArea(Some(first)) = told[1] else {
            panic!("{told:?}");
        };

        app.dispatch(key('a'));
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        let moved = HostCall::CaretArea(Some(Rect {
            x: first.x + 1,
            ..first
        }));
        assert_eq!(host.take(), [moved]);

        // An input method composes at the caret and opens beside its own cursor; nothing is typed
        // until it commits.
        app.dispatch(HostEvent::Preedit(crate::host::Preedit::new(
            "にほ",
            Some((6, 6)),
        )));
        app.advance().unwrap();
        let text = shown(&mut app, PresentOutcome::Presented).expect("a frame");
        assert!(text.contains("aにほ"), "{text}");
        let composing = HostCall::CaretArea(Some(Rect {
            x: first.x + 5,
            ..first
        }));
        assert_eq!(host.take(), [composing]);
        app.dispatch(HostEvent::Preedit(crate::host::Preedit::default()));
        app.dispatch(HostEvent::Text("日本".into()));
        app.advance().unwrap();
        let text = shown(&mut app, PresentOutcome::Presented).expect("a frame");
        assert!(text.contains("a日本"), "{text}");
        // The committed text ends where the preedit's cursor was.
        assert_eq!(host.take(), []);

        app.dispatch(HostEvent::Focus(false));
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        assert_eq!(host.take(), [HostCall::CaretArea(None)]);
    }

    pub(super) type Asked = (ClipboardFormat, Reply<Option<ClipboardContent>>);

    /// A host whose clipboard answers when the test says.
    #[derive(Clone, Default)]
    pub(super) struct Slow {
        pub(super) reads: Rc<std::cell::RefCell<Vec<Asked>>>,
        written: Rc<std::cell::RefCell<Vec<ClipboardContent>>>,
        refuse: bool,
    }

    impl HostServices for Slow {
        fn has_primary_selection(&self) -> bool {
            true
        }

        fn read_clipboard(
            &mut self,
            _selection: ClipboardSelection,
            format: ClipboardFormat,
            reply: Reply<Option<ClipboardContent>>,
        ) {
            self.reads.borrow_mut().push((format, reply));
        }

        fn write_clipboard(
            &mut self,
            _selection: ClipboardSelection,
            content: ClipboardContent,
            reply: Reply,
        ) {
            if self.refuse {
                return;
            }
            self.written.borrow_mut().push(content);
            reply.answer(Ok(()));
        }
    }

    impl Slow {
        /// Answer every read, from another thread.
        pub(super) fn answer(&self, text: &str) {
            Self::answer_to(self.reads.take(), text);
        }

        fn answer_to(reads: Vec<Asked>, text: &str) {
            assert!(!reads.is_empty(), "nothing was read");
            let text = text.to_owned();
            std::thread::spawn(move || {
                for (format, reply) in reads {
                    let content = (format == ClipboardFormat::Text)
                        .then(|| ClipboardContent::Text(text.clone()));
                    reply.answer(Ok(content));
                }
            })
            .join()
            .unwrap();
        }
    }

    pub(super) fn ctrl(ch: char) -> HostEvent {
        let held = KeyMods {
            ctrl: true,
            ..KeyMods::NONE
        };
        HostEvent::Key(KeyEvent::new(KeyCode::Char(ch), held))
    }

    fn slow_host<C: Component<Properties = ()>>(component: C) -> (HostedApp<C>, Slow) {
        let slow = Slow::default();
        let mut app = HostedApp::new(
            App::new().focus_policy(crate::FocusPolicy::Auto),
            component,
            (),
            HostProfile::new(30, 4, CELL),
            slow.clone(),
        )
        .expect("app");
        settle(&mut app);
        (app, slow)
    }

    /// Advance and present until there is nothing left to show, and return the last frame's text.
    pub(super) fn settle<C: Component>(app: &mut HostedApp<C>) -> String {
        let mut text = String::new();
        for _ in 0..20 {
            match app.advance().expect("advance") {
                Wait::Now => {
                    if let Some(next) = shown(app, PresentOutcome::Presented) {
                        text = next;
                    }
                }
                _ => return text,
            }
        }
        panic!("the app never settled");
    }

    #[test]
    fn a_paste_comes_when_the_host_answers_and_later_keys_come_after_it() {
        let (mut app, slow) = slow_host(Typist::default());
        let woken = Arc::new(AtomicUsize::new(0));
        let wakes = woken.clone();
        app.set_waker(Arc::new(move || {
            wakes.fetch_add(1, Ordering::SeqCst);
        }));
        for event in [key('a'), ctrl('v'), key('b'), key('c')] {
            app.dispatch(event);
        }
        let text = settle(&mut app);
        assert!(text.contains('a') && !text.contains('b'), "{text}");
        assert_eq!(slow.reads.borrow().len(), 1, "one pending read");
        assert!(
            matches!(app.advance().unwrap(), Wait::Until(_)),
            "not for ever"
        );

        let before = woken.load(Ordering::SeqCst);
        slow.answer("[pasted]");
        assert!(woken.load(Ordering::SeqCst) > before);
        let text = settle(&mut app);
        assert!(text.contains("a[pasted]bc"), "{text}");
        assert_eq!(app.advance().unwrap(), Wait::Idle);
        assert!(slow.reads.borrow().is_empty(), "asked once");

        // What was on the clipboard then is not pasted again.
        app.dispatch(ctrl('v'));
        settle(&mut app);
        slow.answer("[new]");
        let text = settle(&mut app);
        assert!(text.contains("a[pasted]bc[new]"), "{text}");
    }

    #[test]
    fn a_paste_the_host_never_answers_lets_the_keys_behind_it_through() {
        let (mut app, slow) = slow_host(Typist::default());
        app.dispatch(ctrl('v'));
        app.dispatch(key('b'));
        settle(&mut app);
        slow.reads.borrow_mut().clear();
        let text = settle(&mut app);
        assert!(text.contains('b'), "{text}");

        let profile = HostProfile {
            clock: ClockMode::Controlled,
            ..HostProfile::new(30, 4, CELL)
        };
        let slow = Slow::default();
        let mut app = HostedApp::new(
            App::new().focus_policy(crate::FocusPolicy::Auto),
            Typist::default(),
            (),
            profile,
            slow.clone(),
        )
        .expect("app");
        settle(&mut app);
        app.dispatch(ctrl('v'));
        app.dispatch(key('b'));
        settle(&mut app);
        app.advance_clock(Duration::from_secs(60));
        let text = settle(&mut app);
        assert!(text.contains('b'), "{text}");
        let late = slow.reads.take();
        app.dispatch(ctrl('v'));
        app.dispatch(key('c'));
        settle(&mut app);
        Slow::answer_to(late, "[too late]");
        let text = settle(&mut app);
        assert!(!text.contains("late") && !text.contains('c'), "{text}");
        slow.answer("[new]");
        let text = settle(&mut app);
        assert!(text.contains("b[new]c"), "{text}");
    }

    /// Two inputs, and how many files were dropped.
    struct Two;
    impl Component for Two {
        type Message = (usize, String);
        type Properties = ();
        type State = [String; 2];

        fn create_state(&self, _: &()) -> [String; 2] {
            Default::default()
        }

        fn update(&mut self, (which, text): (usize, String), ctx: &mut Context<Self>) -> Update {
            ctx.state[which] = text;
            Update::full()
        }

        fn on_files_dropped(
            &mut self,
            paths: &[std::path::PathBuf],
            ctx: &mut Context<Self>,
        ) -> Update {
            ctx.state[0] = format!("{} files", paths.len());
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut inputs = VStack::new();
            for which in 0..2 {
                inputs =
                    inputs.child(
                        Input::new(ctx.state[which].clone())
                            .border(false)
                            .on_change(ctx.link().callback(move |change: InputEvent| {
                                (which, change.value.to_string())
                            })),
                    );
            }
            inputs.into()
        }
    }

    #[test]
    fn a_middle_click_pastes_the_primary_selection_when_the_host_answers() {
        let (mut app, slow) = slow_host(Two);
        for kind in [
            HostPointerKind::Down(crate::core::event::MouseButton::Middle),
            HostPointerKind::Up(crate::core::event::MouseButton::Middle),
        ] {
            app.dispatch(HostEvent::Pointer(HostPointer::new(kind, 2, 1)));
        }
        app.dispatch(key('!'));
        settle(&mut app);
        slow.answer("picked");
        settle(&mut app);
        assert_eq!(app.runner.core.ctx.state, ["", "picked!"]);

        // An explicit clipboard config keeps primary selection off even when the host offers it.
        let slow = Slow::default();
        let mut app = HostedApp::new(
            App::new()
                .focus_policy(crate::FocusPolicy::Auto)
                .clipboard_config(crate::clipboard::ClipboardConfig::for_primary_selection(
                    false,
                )),
            Two,
            (),
            HostProfile::new(30, 4, CELL),
            slow.clone(),
        )
        .expect("app");
        settle(&mut app);
        for kind in [
            HostPointerKind::Down(crate::core::event::MouseButton::Middle),
            HostPointerKind::Up(crate::core::event::MouseButton::Middle),
        ] {
            app.dispatch(HostEvent::Pointer(HostPointer::new(kind, 2, 1)));
        }
        settle(&mut app);
        assert!(slow.reads.borrow().is_empty());
    }

    #[test]
    fn a_paste_is_dropped_when_the_focus_has_moved_on() {
        let (mut app, slow) = slow_host(Two);
        app.dispatch(ctrl('v'));
        app.dispatch(HostEvent::Pointer(HostPointer::new(
            HostPointerKind::Down(crate::core::event::MouseButton::Left),
            2,
            1,
        )));
        settle(&mut app);
        slow.answer("[pasted]");
        app.dispatch(key('b'));
        settle(&mut app);
        assert_eq!(app.runner.core.ctx.state, ["", "b"]);
    }

    #[test]
    fn dropped_files_reach_the_app() {
        let (mut app, _) = slow_host(Two);
        app.dispatch(HostEvent::FilesDropped(vec!["a".into(), "b".into()]));
        settle(&mut app);
        assert_eq!(app.runner.core.ctx.state[0], "2 files");
    }

    #[test]
    fn a_vim_register_is_put_when_the_host_answers() {
        struct Vim;
        impl Component for Vim {
            type Message = String;
            type Properties = ();
            type State = String;

            fn create_state(&self, _: &()) -> String {
                "xy".into()
            }

            fn update(&mut self, text: String, ctx: &mut Context<Self>) -> Update {
                ctx.state = text;
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                TextArea::new(ctx.state.clone())
                    .vim_motions(true)
                    .on_change(
                        ctx.link()
                            .callback(|change: TextAreaEvent| change.value.to_string()),
                    )
                    .into()
            }
        }
        struct Now;
        impl ClipboardProvider for Now {
            fn read_clipboard_text(&mut self) -> std::result::Result<String, ClipboardError> {
                Ok("-".into())
            }

            fn write_clipboard_text(&mut self, _: &str) -> std::result::Result<(), ClipboardError> {
                Ok(())
            }
        }
        // The deleted letter is in the register a put takes unless it is told of the clipboard's.
        let keys = ['x', '"', '+', 'p', 'i', 'z'];
        let app = || App::new().focus_policy(crate::FocusPolicy::Auto);
        let profile = HostProfile::new(30, 4, CELL);
        let at_once = app().clipboard_provider(Now);
        let mut at_once = HostedApp::new(at_once, Vim, (), profile, ()).expect("app");
        let (mut later, slow) = slow_host(Vim);
        settle(&mut at_once);
        for ch in keys {
            at_once.dispatch(key(ch));
            later.dispatch(key(ch));
        }
        let expected = settle(&mut at_once);
        assert!(expected.contains('-'), "{expected}");
        assert!(!settle(&mut later).contains('-'));
        slow.answer("-");
        assert_eq!(settle(&mut later), expected);
    }

    #[test]
    fn a_copy_the_host_fails_at_is_reported_when_that_is_known() {
        struct Copies;
        impl Component for Copies {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                assert!(ctx.clipboard().copy("text").is_ok());
                Update::none()
            }

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _: &Context<Self>) -> Element {
                Text::new("").into()
            }
        }
        for refuse in [false, true] {
            let reported = Rc::new(std::cell::RefCell::new(Vec::new()));
            let reports = reported.clone();
            let slow = Slow {
                refuse,
                ..Slow::default()
            };
            let mut app = HostedApp::new(
                App::new().clipboard_reporter(move |error| reports.borrow_mut().push(error)),
                Copies,
                (),
                HostProfile::new(20, 4, CELL),
                slow.clone(),
            )
            .expect("app");
            settle(&mut app);
            assert_eq!(reported.borrow().len(), usize::from(refuse));
            assert_eq!(slow.written.borrow().is_empty(), refuse);
        }
    }

    #[test]
    fn an_app_reads_the_clipboard_and_hears_what_came_of_a_url_later() {
        type Read = crate::host::ServiceResult<Option<ClipboardContent>>;

        enum Msg {
            Read(Read),
            Opened(crate::host::ServiceResult),
        }
        struct Asks;
        impl Component for Asks {
            type Message = Msg;
            type Properties = ();
            type State = Vec<String>;

            fn create_state(&self, _: &()) -> Vec<String> {
                Vec::new()
            }

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                let host = ctx.host();
                let read = |host: &crate::host::HostHandle| {
                    host.read_clipboard(
                        ClipboardSelection::Clipboard,
                        ClipboardFormat::Text,
                        ctx.link().callback(Msg::Read),
                    )
                };
                assert!(read(&host).is_ok());
                assert!(read(&host.for_pane()).is_err());
                let opened = ctx.link().callback(Msg::Opened);
                assert!(host.on_done(opened).open_url("https://example.com").is_ok());
                Update::none()
            }

            fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
                ctx.state.push(match msg {
                    Msg::Read(read) => format!("{read:?}"),
                    Msg::Opened(opened) => format!("{opened:?}"),
                });
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                Text::new(ctx.state.join(";")).into()
            }
        }
        let (mut app, slow) = slow_host(Asks);
        assert_eq!(app.runner.core.ctx.state, ["Err(Unsupported)"]);
        assert_eq!(slow.reads.borrow().len(), 1);
        slow.answer("text");
        settle(&mut app);
        assert_eq!(app.runner.core.ctx.state[1], "Ok(Some(Text(\"text\")))");
    }

    #[test]
    fn there_is_no_terminal_to_hand_over_while_a_host_drives_the_app() {
        use crate::terminal_handoff::suspend_for_external_process;
        let app = host(Typist::default());
        let error = suspend_for_external_process(SurfaceMode::Fullscreen).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::Unsupported);
        drop(app);
    }

    #[test]
    fn the_system_theme_follows_a_palette_that_comes_later() {
        let palette = crate::HostTerminalColors {
            fg: Color::rgb(1, 2, 3),
            bg: Color::rgb(4, 5, 6),
            ansi: [Color::rgb(7, 8, 9); 16],
            ansi_reported: crate::HostTerminalColors::ALL_ANSI_REPORTED,
            cursor: None,
        };
        let mut app = HostedApp::new(
            App::new().system_theme(),
            crate::Mockup::new(|| Text::new("text").into()),
            (),
            HostProfile::new(20, 4, CELL),
            (),
        )
        .expect("app");
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        app.dispatch(HostEvent::Palette(palette));
        assert_eq!(app.advance().unwrap(), Wait::Now);
        let frame = app.frame().unwrap().expect("a frame in the theme");
        let cell = frame.surfaces[0].cells.row(0).next().expect("a cell");
        assert_eq!(cell.fg(), palette.fg);
    }

    #[test]
    fn drag_and_drop_commands_reach_the_host_whole() {
        use crate::dnd::ProgramCommand;
        use crate::host::{HostCall, RecordingHost};

        struct Accepts;
        impl Component for Accepts {
            type Message = ();
            type Properties = ();
            type State = ();

            fn create_state(&self, _: &()) {}

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                ctx.host_drag_and_drop().send(&ProgramCommand::AcceptDrops {
                    mimes: vec!["text/plain".into()],
                });
                Update::none()
            }

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, _: &Context<Self>) -> Element {
                Text::new("").into()
            }
        }
        let host = RecordingHost::default();
        let profile = HostProfile::new(20, 4, CELL);
        let mut app = HostedApp::new(App::new(), Accepts, (), profile, host.clone()).expect("app");
        app.advance().unwrap();
        let commands: Vec<_> = host
            .take()
            .into_iter()
            .filter_map(|call| match call {
                HostCall::DragAndDrop(command) => Some(command.command),
                _ => None,
            })
            .collect();
        assert_eq!(
            commands,
            [ProgramCommand::AcceptDrops {
                mimes: vec!["text/plain".into()]
            }]
        );
    }

    #[test]
    fn cells_drawn_at_another_size_are_all_drawn_again() {
        let mut app = host(Typist::default());
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        let cell = PixelSize {
            width: 12,
            height: 24,
        };
        app.dispatch(HostEvent::Resize(HostSize {
            cell_size: Some(cell),
            ..HostSize::new(20, 4)
        }));
        app.advance().unwrap();
        let frame = app.frame().unwrap().expect("the same cells, larger");
        assert_eq!(frame.cell_size, cell);
        assert_eq!(frame.surfaces[0].damage, Damage::Full);
    }

    #[test]
    fn motion_preference_leaves_decorations_idle_but_keeps_status_and_expiration() {
        use crate::MotionPreference;
        struct Busy;
        impl Component for Busy {
            type State = ();
            type Properties = ();
            type Message = ();
            fn create_state(&self, _: &()) {}
            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                ctx.toast().push(Toast::new("Saved").duration(2.0));
                Update::none()
            }
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                let pulse = ctx.pulsing_amount("pulse", crate::EffectPulse::new(0.0, 0.8));
                VStack::new()
                    .child(Spinner::new().frames([".", "界", "..."]).label("Loading"))
                    .child(Text::new("abcdefgh").width(Length::Px(4)).marquee(true))
                    .child(
                        EffectScope::new()
                            .tint_by(Color::Red, pulse)
                            .effect(VisualEffect::RainbowWave {
                                blend: 1.0,
                                frequency: 1.0,
                                speed: 1.0,
                                axis: crate::EffectAxis::Horizontal,
                            })
                            .child(Text::new(format!("{:?}", ctx.motion()))),
                    )
                    .child(List::new().items([ListItem::new("job").gutter(Spinner::new())]))
                    .into()
            }
        }

        for motion in [MotionPreference::Reduced, MotionPreference::Off] {
            let profile = HostProfile {
                clock: ClockMode::Controlled,
                ..HostProfile::new(40, 12, CELL)
            };
            let mut app = HostedApp::new(App::new().motion(motion), Busy, (), profile, ()).unwrap();
            assert_eq!(app.advance().unwrap(), Wait::Now);
            let first = shown(&mut app, PresentOutcome::Presented).unwrap();
            assert!(
                first.contains(".   Loading") && first.contains("Saved"),
                "{first}"
            );
            assert!(first.contains(&format!("{motion:?}")), "{first}");
            let now = app.runner.clock_now();
            assert_eq!(
                app.advance().unwrap(),
                Wait::Until(now + Duration::from_secs(2))
            );
            app.advance_clock(Duration::from_secs(2));
            assert_eq!(app.advance().unwrap(), Wait::Now);
            let expired = shown(&mut app, PresentOutcome::Presented).unwrap();
            assert!(!expired.contains("Saved") && expired.contains(".   Loading"));
            assert_eq!(app.advance().unwrap(), Wait::Idle);
            app.advance_clock(Duration::from_secs(60));
            assert_eq!(app.advance().unwrap(), Wait::Idle);
            assert!(app.frame().unwrap().is_none());
        }
    }

    #[test]
    fn custom_spinner_uses_the_shared_clock_and_holds_its_label_still() {
        let profile = HostProfile {
            clock: ClockMode::Controlled,
            ..HostProfile::new(18, 3, CELL)
        };
        let spinner = Mockup::new(|| {
            Spinner::new()
                .frames([".", "wide", "界"])
                .label("Sync")
                .into()
        });
        let mut app = HostedApp::new(App::new(), spinner, (), profile, ()).unwrap();
        for prefix in [".    Sync", "wide Sync", "界   Sync", ".    Sync"] {
            assert_eq!(app.advance().unwrap(), Wait::Now);
            let text = shown(&mut app, PresentOutcome::Presented).unwrap();
            assert!(text.starts_with(prefix), "{text:?}");
            app.advance_clock(Duration::from_millis(100));
        }
    }

    #[test]
    fn a_driven_clock_passes_only_when_the_host_lets_it() {
        let profile = HostProfile {
            clock: ClockMode::Controlled,
            ..HostProfile::new(20, 4, CELL)
        };
        let spinner = || crate::Mockup::new(|| Spinner::new().into());
        let mut app = HostedApp::new(App::new(), spinner(), (), profile, ()).expect("app");
        app.advance().unwrap();
        let first = shown(&mut app, PresentOutcome::Presented);
        let Wait::Until(due) = app.advance().unwrap() else {
            panic!("a spinner has another frame");
        };
        assert!(app.frame().unwrap().is_none());
        app.advance_clock(due - app.runner.clock_now());
        assert_eq!(app.advance().unwrap(), Wait::Now);
        let next = shown(&mut app, PresentOutcome::Presented);
        assert!(next.is_some() && next != first);
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn a_pane_s_new_picture_wakes_the_host_and_paints_nothing() {
        use crate::{TerminalCellSize, TerminalScreen, TerminalScreenHandle};
        use base64::Engine as _;

        let mut screen = TerminalScreen::new(4, 20, 0);
        screen.set_cell_size(TerminalCellSize::new(10, 20));
        let screen = Rc::new(std::cell::RefCell::new(screen));
        let picture = |shade: u8| {
            let pixels = [shade, 0, 0].repeat(30 * 40);
            let pixels = base64::engine::general_purpose::STANDARD.encode(pixels);
            format!("\x1b[2;3H\x1b_Ga=T,i=7,p=9,f=24,s=30,v=40,q=2,C=1;{pixels}\x1b\\")
        };
        screen.borrow_mut().process_bytes(b"text\x1b[?25l");
        screen.borrow_mut().process_bytes(picture(1).as_bytes());
        let views = Rc::new(Cell::new(0));
        let (shared, count) = (screen.clone(), views.clone());
        let pane = crate::Mockup::new(move || {
            count.set(count.get() + 1);
            Terminal::new()
                .border(false)
                .screen(TerminalScreenHandle::new(shared.clone()))
                .into()
        });
        let profile = HostProfile {
            clock: ClockMode::Controlled,
            ..HostProfile::new(20, 4, CELL)
        };
        let mut app = HostedApp::new(App::new(), pane, (), profile, ()).expect("app");
        app.advance().unwrap();
        let frame = app.frame().unwrap().expect("the first frame");
        let first = frame.surfaces[0].images.placements()[0];
        let generation = frame.generation;
        app.presented(generation, PresentOutcome::Presented);
        while app.advance().unwrap() == Wait::Now {
            shown(&mut app, PresentOutcome::Presented);
        }

        let woken = Arc::new(AtomicUsize::new(0));
        let wakes = woken.clone();
        app.set_waker(Arc::new(move || {
            wakes.fetch_add(1, Ordering::SeqCst);
        }));
        let (before, views_before) = (woken.load(Ordering::SeqCst), views.get());
        let painted = crate::terminal_graphics_metrics();
        app.advance_clock(Duration::from_secs(1));
        screen.borrow_mut().process_bytes(picture(2).as_bytes());
        assert_eq!(woken.load(Ordering::SeqCst) - before, 1);
        assert_eq!(app.advance().unwrap(), Wait::Now);
        let frame = app.frame().unwrap().expect("a frame for the picture");
        let surface = &frame.surfaces[0];
        assert_eq!(surface.damage, Damage::Rows(&[]));
        assert!(surface.images_changed);
        let next = surface.images.placements()[0];
        assert_eq!(next.source, first.source);
        assert_ne!(next.revision, first.revision);
        assert_eq!(views.get(), views_before);
        let metrics = crate::terminal_graphics_metrics();
        assert_eq!(metrics.graphics_direct, painted.graphics_direct + 1);
        assert_eq!(
            metrics.graphics_widened_terminal + metrics.graphics_widened_normal,
            painted.graphics_widened_terminal + painted.graphics_widened_normal,
        );
    }

    #[cfg(feature = "terminal-images")]
    #[test]
    fn an_animated_image_s_next_frame_wakes_the_host_and_paints_nothing() {
        let frame = |shade: u8| {
            let pixels = image::RgbaImage::from_pixel(20, 40, image::Rgba([shade, 0, 0, 255]));
            image::Frame::from_parts(pixels, 0, 0, image::Delay::from_numer_denom_ms(100, 1))
        };
        let mut gif = Vec::new();
        image::codecs::gif::GifEncoder::new(&mut gif)
            .encode_frames([frame(1), frame(2)])
            .expect("a gif");
        let gif: std::sync::Arc<[u8]> = gif.into();
        let views = Rc::new(Cell::new(0));
        let count = views.clone();
        let picture = crate::Mockup::new(move || {
            count.set(count.get() + 1);
            VStack::new()
                .child(Text::new("text"))
                .child(Image::from_bytes(std::sync::Arc::clone(&gif)))
                .into()
        });
        let profile = HostProfile {
            clock: ClockMode::Controlled,
            ..HostProfile::new(20, 4, CELL)
        };
        let mut app = HostedApp::new(App::new(), picture, (), profile, ()).expect("app");
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        // Past the pause that lets a new layout settle before anything animates.
        for _ in 0..20 {
            app.advance_clock(Duration::from_millis(100));
            while app.advance().unwrap() == Wait::Now {
                shown(&mut app, PresentOutcome::Presented);
            }
        }

        let views_before = views.get();
        let painted = crate::terminal_graphics_metrics();
        let mut first = None;
        let mut next = None;
        for _ in 0..4 {
            app.advance_clock(Duration::from_millis(100));
            if app.advance().unwrap() != Wait::Now {
                continue;
            }
            let frame = app.frame().unwrap().expect("a frame for the next picture");
            let surface = &frame.surfaces[0];
            assert_eq!(surface.damage, Damage::Rows(&[]));
            assert!(surface.images_changed);
            let source = surface.images.placements()[0].source;
            let generation = frame.generation;
            app.presented(generation, PresentOutcome::Presented);
            match first {
                None => first = Some(source),
                Some(first) if source != first => next = Some(source),
                Some(_) => {}
            }
        }
        assert!(first.is_some() && next.is_some(), "both frames showed");
        assert_eq!(views.get(), views_before);
        let metrics = crate::terminal_graphics_metrics();
        assert!(metrics.graphics_direct >= painted.graphics_direct + 2);
    }

    #[test]
    fn semantic_actions_route_as_real_input_through_hosted_app() {
        use crate::automation::SemanticRole;
        use crate::host::{HostSemanticAction, HostSemanticActionKind, SemanticScrollDirection};

        #[derive(Default)]
        struct FormState {
            name: String,
            checked: bool,
            clicks: usize,
            volume: f64,
            tab: usize,
            scroll_y: usize,
        }

        enum Msg {
            Name(String),
            Toggle(bool),
            Click,
            Volume(f64),
            Tab(usize),
            Scroll(usize),
        }

        struct FormApp;
        impl Component for FormApp {
            type Message = Msg;
            type Properties = ();
            type State = FormState;

            fn create_state(&self, _: &()) -> FormState {
                FormState {
                    name: String::from("abc"),
                    volume: 20.0,
                    ..Default::default()
                }
            }

            fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::Name(name) => ctx.state.name = name,
                    Msg::Toggle(checked) => ctx.state.checked = checked,
                    Msg::Click => ctx.state.clicks += 1,
                    Msg::Volume(v) => ctx.state.volume = v,
                    Msg::Tab(t) => ctx.state.tab = t,
                    Msg::Scroll(y) => ctx.state.scroll_y = y,
                }
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let mut scroll = ScrollView::new().height(Length::Px(3)).on_scroll(
                    ctx.link()
                        .callback(|ev: ScrollEvent| Msg::Scroll(ev.offset)),
                );
                for i in 0..10 {
                    scroll = scroll.child(Text::new(format!("row {i}")));
                }
                VStack::new()
                    .child(
                        Input::new(ctx.state.name.clone())
                            .placeholder("Name")
                            .on_change(
                                ctx.link()
                                    .callback(|e: InputEvent| Msg::Name(e.value.to_string())),
                            ),
                    )
                    .child(
                        Checkbox::new(ctx.state.checked).label("Agree").on_toggle(
                            ctx.link()
                                .callback(|e: CheckboxEvent| Msg::Toggle(e.state.is_checked())),
                        ),
                    )
                    .child(Button::new("Save").on_click(ctx.link().callback(|_| Msg::Click)))
                    .child(
                        Slider::new(ctx.state.volume)
                            .min(0.0)
                            .max(100.0)
                            .step(10.0)
                            .label("Volume")
                            .on_change(ctx.link().callback(Msg::Volume)),
                    )
                    .child(
                        Tabs::new()
                            .tabs([Tab::new("Alpha"), Tab::new("Beta")])
                            .selected(ctx.state.tab)
                            .on_select(ctx.link().callback(|e: TabsEvent| Msg::Tab(e.index))),
                    )
                    .child(scroll)
                    .into()
            }
        }

        let mut app = HostedApp::new(
            App::new().focus_policy(crate::FocusPolicy::Auto),
            FormApp,
            (),
            HostProfile::new(60, 20, CELL),
            (),
        )
        .expect("app");
        let pump = |app: &mut HostedApp<FormApp>| {
            while app.advance().unwrap() == Wait::Now {
                shown(app, PresentOutcome::Presented);
            }
        };
        pump(&mut app);

        let tree = app.semantics();
        let input_id = tree
            .nodes()
            .find(|n| n.role == SemanticRole::TextBox)
            .expect("input")
            .id;
        let check_id = tree
            .nodes()
            .find(|n| n.role == SemanticRole::Checkbox)
            .expect("checkbox")
            .id;
        let btn_id = tree
            .nodes()
            .find(|n| n.role == SemanticRole::Button)
            .expect("button")
            .id;
        let slider_id = tree
            .nodes()
            .find(|n| n.role == SemanticRole::Slider)
            .expect("slider")
            .id;
        let beta_tab_id = tree
            .nodes()
            .find(|n| n.role == SemanticRole::Tab && n.name.as_deref() == Some("Beta"))
            .expect("beta tab")
            .id;
        let scroll_id = tree
            .nodes()
            .find(|n| n.role == SemanticRole::ScrollView)
            .expect("scroll view")
            .id;

        // SetValue + SetTextSelection + ReplaceSelectedText
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            input_id,
            HostSemanticActionKind::SetTextValue(String::from("hello world")),
        )));
        pump(&mut app);
        let tree = app.semantics();
        let input = tree.node(input_id).expect("input");
        assert_eq!(
            input.text.as_ref().map(|t| t.lines[0].text.as_str()),
            Some("hello world")
        );

        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            input_id,
            HostSemanticActionKind::SetTextSelection {
                anchor: 6,
                focus: 11,
            },
        )));
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            input_id,
            HostSemanticActionKind::ReplaceSelectedText(String::from("rust")),
        )));
        pump(&mut app);
        let tree = app.semantics();
        assert_eq!(
            tree.node(input_id)
                .and_then(|n| n.text.as_ref())
                .map(|t| t.lines[0].text.as_str()),
            Some("hello rust")
        );

        // Toggle checkbox + Focus button + Activate button
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            check_id,
            HostSemanticActionKind::Activate,
        )));
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            btn_id,
            HostSemanticActionKind::Focus,
        )));
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            btn_id,
            HostSemanticActionKind::Activate,
        )));
        pump(&mut app);
        let tree = app.semantics();
        assert_eq!(
            tree.node(check_id).and_then(|n| n.checked),
            Some(crate::SemanticChecked::True)
        );
        assert!(tree.node(btn_id).is_some_and(|n| n.focused));

        // Slider increment + set numeric value
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            slider_id,
            HostSemanticActionKind::Increment,
        )));
        pump(&mut app);
        assert_eq!(
            app.semantics()
                .node(slider_id)
                .and_then(|n| n.range)
                .and_then(|r| r.value),
            Some(30.0)
        );
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            slider_id,
            HostSemanticActionKind::SetNumericValue(75.0),
        )));
        pump(&mut app);
        assert_eq!(
            app.semantics()
                .node(slider_id)
                .and_then(|n| n.range)
                .and_then(|r| r.value),
            Some(75.0)
        );

        // Activate Beta tab + scroll ScrollView
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            beta_tab_id,
            HostSemanticActionKind::Activate,
        )));
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            scroll_id,
            HostSemanticActionKind::Scroll(SemanticScrollDirection::Down),
        )));
        pump(&mut app);
        let tree = app.semantics();
        assert_eq!(tree.node(beta_tab_id).and_then(|n| n.selected), Some(true));
    }

    #[test]
    fn a_host_scrolls_a_list_under_a_layer_that_lets_the_wheel_through() {
        use crate::host::{
            HostProfile, HostSemanticAction, HostSemanticActionKind, HostedApp, PixelSize,
            SemanticScrollDirection,
        };

        for (passes, expected) in [(true, 1), (false, 0)] {
            let scrolled = Rc::new(std::cell::Cell::new(0));
            let heard = Rc::clone(&scrolled);
            let root = crate::Mockup::new(move || {
                let heard = Rc::clone(&heard);
                let rows = (0..40).map(|row| Element::from(Text::new(row.to_string())));
                let list = ScrollView::new()
                    .scroll_wheel(true)
                    .on_scroll_to(Callback::new(move |_| heard.set(heard.get() + 1)))
                    .children(rows);
                let layer = MouseRegion::new()
                    .wheel_passthrough(passes)
                    .on_click(Callback::new(|_| ()))
                    .child(Text::new("").height(Length::Flex(1)));
                ZStack::new()
                    .child(Element::from(list).automation_id("list"))
                    .child(layer)
                    .into()
            });
            let size = PixelSize {
                width: 10,
                height: 20,
            };
            let mut app =
                HostedApp::new(App::new(), root, (), HostProfile::new(20, 8, size), ()).unwrap();
            // Scrolling this list is asked for, not turning a wheel that means something else.
            app.runner.core.ctx.command_registry().register(
                crate::CommandEntry::builder("wheel")
                    .shortcut("wheeldown".parse().unwrap())
                    .handler(Callback::new(|()| panic!("the wheel's command ran")))
                    .build(),
            );
            app.advance().unwrap();
            let tree = app.semantics();
            let has_id = |node: &&crate::SemanticNode| node.automation_id == Some("list".into());
            let list = tree.nodes().find(has_id).unwrap();
            // A click would land on the layer either way.
            assert!(list.covered);
            app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
                list.id,
                HostSemanticActionKind::Scroll(SemanticScrollDirection::Down),
            )));
            app.advance().unwrap();
            assert_eq!(scrolled.get(), expected);
        }
    }

    #[test]
    fn window_service_requests_gate_panes_and_mount_boxed_hosted_apps() {
        use std::cell::RefCell;

        use crate::host::{
            BoxedHostedApp, HostCall, HostProfile, HostWindowId, PixelSize, RecordingHost,
            ServiceError, ServiceResult, WindowRequest, WindowSizeHint,
        };
        let profile = |w, h| {
            HostProfile::new(
                w,
                h,
                PixelSize {
                    width: 10,
                    height: 20,
                },
            )
        };

        struct ChildWin;
        impl Component for ChildWin {
            type Message = ();
            type Properties = &'static str;
            type State = &'static str;
            fn create_state(&self, props: &&'static str) -> &'static str {
                props
            }
            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }
            fn view(&self, ctx: &Context<Self>) -> Element {
                Text::new(ctx.state).into()
            }
        }

        enum Msg {
            Open,
            Opened(ServiceResult<HostWindowId>),
        }

        struct ParentWin {
            opened: Rc<RefCell<Vec<ServiceResult<HostWindowId>>>>,
            pane_refused: Rc<Cell<bool>>,
            supported: Rc<Cell<bool>>,
        }

        impl Component for ParentWin {
            type Message = Msg;
            type Properties = ();
            type State = ();
            fn create_state(&self, _: &()) {}
            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                self.supported.set(ctx.host().supports_windows());
                let pane = ctx.host().for_pane();
                let refused = !pane.supports_windows()
                    && matches!(
                        pane.open_window(WindowRequest::opaque(42u32), Callback::new(|_| {}),),
                        Err(ServiceError::Refused(_))
                    )
                    && matches!(
                        pane.focus_window(HostWindowId(1)),
                        Err(ServiceError::Refused(_))
                    )
                    && matches!(
                        pane.close_window(HostWindowId(1)),
                        Err(ServiceError::Refused(_))
                    );
                self.pane_refused.set(refused);
                ctx.link().send(Msg::Open);
                Update::none()
            }
            fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
                match msg {
                    Msg::Open => {
                        let req = WindowRequest::component(App::new(), ChildWin, "detached")
                            .title("Second\nWindow")
                            .cells(40, 12);
                        let _ = ctx
                            .host()
                            .open_window(req, ctx.link().callback(Msg::Opened));
                    }
                    Msg::Opened(res) => {
                        if let Ok(id) = res {
                            let _ = ctx.host().focus_window(id);
                            let _ = ctx.host().close_window(id);
                        }
                        self.opened.borrow_mut().push(res);
                    }
                }
                Update::none()
            }
            fn view(&self, _: &Context<Self>) -> Element {
                Text::new("parent").into()
            }
        }

        // 1. Default `()` host (like a terminal) answers Unsupported.
        let opened_none = Rc::new(RefCell::new(Vec::new()));
        let pane_refused = Rc::new(Cell::new(false));
        let supported_none = Rc::new(Cell::new(true));
        let mut unsupported = HostedApp::new(
            App::new(),
            ParentWin {
                opened: Rc::clone(&opened_none),
                pane_refused: Rc::clone(&pane_refused),
                supported: Rc::clone(&supported_none),
            },
            (),
            profile(40, 10),
            (),
        )
        .unwrap();
        let _ = unsupported.advance().unwrap();
        let _ = unsupported.advance().unwrap();
        assert!(!supported_none.get());
        assert!(pane_refused.get());
        assert_eq!(
            opened_none.borrow().as_slice(),
            &[Err(ServiceError::Unsupported)]
        );

        // 2. RecordingHost supports windows, strips control chars from titles, and records calls.
        let host = RecordingHost::default();
        let opened_rec = Rc::new(RefCell::new(Vec::new()));
        let supported_rec = Rc::new(Cell::new(false));
        let mut recording = HostedApp::new(
            App::new(),
            ParentWin {
                opened: Rc::clone(&opened_rec),
                pane_refused: Rc::new(Cell::new(false)),
                supported: Rc::clone(&supported_rec),
            },
            (),
            profile(40, 10),
            host.clone(),
        )
        .unwrap();
        let _ = recording.advance().unwrap();
        let _ = recording.advance().unwrap();
        assert!(supported_rec.get());
        assert_eq!(opened_rec.borrow().as_slice(), &[Ok(HostWindowId(1))]);
        assert_eq!(
            host.take(),
            vec![
                HostCall::OpenWindow {
                    title: Some("Second Window".to_owned()),
                    size: Some(WindowSizeHint::Cells {
                        columns: 40,
                        rows: 12,
                    }),
                },
                HostCall::FocusWindow(HostWindowId(1)),
                HostCall::CloseWindow(HostWindowId(1)),
            ]
        );

        // 3. WindowRequest::component mounts into a working BoxedHostedApp.
        let req = WindowRequest::component(App::new(), ChildWin, "mounted");
        let mut boxed: BoxedHostedApp = req
            .mount(profile(20, 4), Box::new(()))
            .expect("component request")
            .expect("mount");
        assert_eq!(boxed.advance().unwrap(), Wait::Now);
        let frame = boxed.frame().unwrap().expect("initial frame");
        let text: String = frame.surfaces[0].cells.row(0).map(|c| c.symbol()).collect();
        assert!(text.starts_with("mounted"), "got {text:?}");
    }

    #[test]
    fn hosted_app_syncs_effective_render_palette_without_touching_unthemed_apps() {
        use crate::host::{HostProfile, PixelSize, RecordingHost};

        struct ThemeSwitcher;
        impl Component for ThemeSwitcher {
            type Message = ();
            type Properties = ();
            type State = u8;

            fn create_state(&self, _props: &()) -> u8 {
                0
            }

            fn update(&mut self, _msg: (), ctx: &mut Context<Self>) -> Update {
                ctx.state += 1;
                match ctx.state {
                    1 => ctx.set_theme(Theme::catppuccin_latte()),
                    _ => ctx.set_theme(Theme::ansi()),
                }
                Update::full()
            }

            fn view(&self, _ctx: &Context<Self>) -> Element {
                Text::new("hi").into()
            }

            fn on_key(
                &mut self,
                key: crate::KeyEvent,
                ctx: &mut Context<Self>,
            ) -> crate::KeyUpdate {
                if key.code == crate::KeyCode::Char('t') {
                    return crate::KeyUpdate::handled(self.update((), ctx));
                }
                crate::KeyUpdate::unhandled(Update::none())
            }
        }

        let make_profile = || {
            HostProfile::new(
                20,
                4,
                PixelSize {
                    width: 8,
                    height: 16,
                },
            )
        };

        // Unthemed default app leaves host palette untouched.
        let unthemed_host = RecordingHost::default();
        let mut unthemed = HostedApp::new(
            App::new(),
            ThemeSwitcher,
            (),
            make_profile(),
            unthemed_host.clone(),
        )
        .unwrap();
        let _ = unthemed.advance().unwrap();
        assert_eq!(unthemed_host.render_palette_updates(), 0);
        assert_eq!(unthemed_host.render_palette(), None);

        // Explicitly themed app pushes its palette on mount, updates on switch, and clears on ANSI.
        let themed_host = RecordingHost::default();
        let mut themed = HostedApp::new(
            App::new().theme(Theme::nord()),
            ThemeSwitcher,
            (),
            make_profile(),
            themed_host.clone(),
        )
        .unwrap();
        assert_eq!(
            themed_host.render_palette(),
            crate::HostTerminalColors::from_theme(&Theme::nord())
        );
        let initial_updates = themed_host.render_palette_updates();

        themed.dispatch(HostEvent::Key(crate::KeyEvent::new(
            crate::KeyCode::Char('t'),
            crate::KeyMods::NONE,
        )));
        let _ = themed.advance().unwrap();
        let _ = themed.frame().unwrap();
        assert_eq!(
            themed_host.render_palette(),
            crate::HostTerminalColors::from_theme(&Theme::catppuccin_latte())
        );
        assert_eq!(themed_host.render_palette_updates(), initial_updates + 1);

        themed.dispatch(HostEvent::Key(crate::KeyEvent::new(
            crate::KeyCode::Char('t'),
            crate::KeyMods::NONE,
        )));
        let _ = themed.advance().unwrap();
        let _ = themed.frame().unwrap();
        assert_eq!(themed_host.render_palette(), None);
        assert_eq!(themed_host.render_palette_updates(), initial_updates + 2);
    }

    #[test]
    fn hosted_app_render_palette_follows_a_root_theme_provider() {
        use crate::host::{HostProfile, PixelSize, RecordingHost};

        struct RootProvider;
        impl Component for RootProvider {
            type Message = ();
            type Properties = ();
            type State = bool;

            fn create_state(&self, _props: &()) -> bool {
                false
            }

            fn update(&mut self, _msg: (), ctx: &mut Context<Self>) -> Update {
                ctx.state = !ctx.state;
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let theme = if ctx.state {
                    Theme::catppuccin_latte()
                } else {
                    Theme::dracula()
                };
                ThemeProvider::new(theme).child(Text::new("hi")).into()
            }

            fn on_key(
                &mut self,
                key: crate::KeyEvent,
                ctx: &mut Context<Self>,
            ) -> crate::KeyUpdate {
                if key.code == crate::KeyCode::Char('t') {
                    return crate::KeyUpdate::handled(self.update((), ctx));
                }
                crate::KeyUpdate::unhandled(Update::none())
            }
        }

        let host = RecordingHost::default();
        let mut app = HostedApp::new(
            App::new().background(ScreenBackground::Theme),
            RootProvider,
            (),
            HostProfile::new(
                20,
                4,
                PixelSize {
                    width: 8,
                    height: 16,
                },
            ),
            host.clone(),
        )
        .unwrap();

        assert_eq!(
            host.render_palette(),
            crate::HostTerminalColors::from_theme(&Theme::dracula()),
            "a root ThemeProvider supplies the rendered palette"
        );
        assert_ne!(
            host.render_palette(),
            crate::HostTerminalColors::from_theme(&Theme::default())
        );
        let initial_updates = host.render_palette_updates();

        app.dispatch(HostEvent::Key(crate::KeyEvent::new(
            crate::KeyCode::Char('t'),
            crate::KeyMods::NONE,
        )));
        let _ = app.advance().unwrap();
        let _ = app.frame().unwrap();
        assert_eq!(
            host.render_palette(),
            crate::HostTerminalColors::from_theme(&Theme::catppuccin_latte()),
            "switching the root provider between dark and light republishes the palette"
        );
        assert_eq!(host.render_palette_updates(), initial_updates + 1);
    }
}
