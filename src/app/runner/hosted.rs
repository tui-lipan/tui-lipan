//! An app driven by a host that has its own event loop.

#[cfg(feature = "terminal")]
use std::cell::Cell;
use std::collections::VecDeque;
#[cfg(feature = "terminal")]
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::input_queue::{EventSource, InputQueue};
use super::pass::{Pass, Redraw, Turn};
use super::render_service::HostScreen;
use super::{AppRunner, RunnerEvent, SurfaceDriver};
use crate::Result;
use crate::app::App;
use crate::app::context::SurfaceMode;
use crate::backend::ratatui_backend::terminal_handoff::NoTerminal;
use crate::callback::CommandWake;
use crate::clipboard::NoOpClipboardProvider;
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
    told: Told,
    _no_terminal: NoTerminal,
    wake: Wake,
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
        let mut services: Box<dyn HostServices> = Box::new(services);
        app.surface_mode = SurfaceMode::Fullscreen;
        // The host is asked for its colors, which costs nothing here.
        app.live_host_terminal_colors = true;
        if app.clipboard_provider.is_none() {
            app.clipboard_provider = Some(
                services
                    .clipboard()
                    .unwrap_or_else(|| Box::new(NoOpClipboardProvider)),
            );
        }
        let mut runner = AppRunner::with_clock(app, component, props, profile.clock);
        runner.surface = SurfaceDriver::new(SurfaceMode::Fullscreen);
        crate::debug::init_logging();
        #[cfg(feature = "devtools")]
        if runner.devtools_config.logs {
            runner.setup_devtools_log_sink();
        }

        let wake = Wake::install(&runner.core.command_wake);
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
        env.host_cell.set(Some(profile.cell_size));
        if let Some(scheme) = profile.color_scheme {
            env.set_host_color_scheme(scheme);
        }
        if let Some(palette) = profile.palette {
            runner.apply_host_terminal_colors(palette, false);
        }
        // Images are the host's from the start: none is encoded for a terminal.
        runner.images =
            crate::backend::ratatui_backend::image_target::ImageTarget::host(profile.cell_size);
        let (columns, rows) = (profile.columns.max(1), profile.rows.max(1));
        runner.mount(Rect {
            x: 0,
            y: 0,
            w: columns,
            h: rows,
        });
        Ok(Self {
            screen: HostScreen::new(columns, rows, profile.cell_size),
            input: InputQueue::new(Inbox::new()),
            turn,
            told: Told::default(),
            _no_terminal: NoTerminal::enter(),
            ready: true,
            redraw: Some(Redraw::App),
            #[cfg(feature = "terminal")]
            terminals_changed,
            modifier_reporting: false,
            wake,
            runner,
        })
    }

    /// Have `wake` called, from any thread, when the app has something to do that no event told the
    /// host of, such as the result of background work. The host answers by advancing the app, and
    /// is not woken again before it does.
    pub fn set_waker(&mut self, wake: Arc<dyn Fn() + Send + Sync>) {
        self.wake.set(wake);
    }

    /// Tell the app what happened. It is handled when the app is next advanced, together with all
    /// else dispatched before.
    pub fn dispatch(&mut self, event: HostEvent) {
        self.input.source().push_back(RunnerEvent::Host(event));
    }

    /// Handle what was dispatched, run what is due, and say what to wait for. The host advances the
    /// app whenever it dispatched something, was woken, showed a frame, or the wait is over.
    ///
    /// A command that runs on this thread ([`Command::on_ui_thread`](crate::Command::on_ui_thread))
    /// runs in here, and the host gets no answer until it is done.
    pub fn advance(&mut self) -> Result<Wait> {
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
            let event = self.input.wait(Duration::ZERO)?;
            let had_event = event.is_some();
            if let Some(RunnerEvent::Host(event)) = event {
                self.runner.handle_event(
                    event,
                    &mut self.screen,
                    &mut self.input,
                    &mut pass,
                    &mut self.turn,
                )?;
            }
            self.runner.run_updates(&mut pass)?;
            self.ask_host(&mut pass);
            self.runner.settle_pass(&mut pass, &mut self.turn);
            self.redraw = self.redraw.max(pass.redraw_cause());
            if self.runner.core.ctx.should_quit() {
                return Ok(Wait::Exit);
            }

            if self.input.peek()?.is_some() {
                if pass.dirty.is_dirty() {
                    self.runner
                        .batch_pass(&mut self.screen, &pass, &mut self.turn)?;
                }
                continue;
            }
            let now = self.runner.clock_now();
            if pass.dirty.is_dirty() && !self.turn.pacer.hold(pass.frame(), now) {
                self.turn.pacer.batch(pass.frame(), now);
                self.ready = true;
            }
            // The frame is not kept waiting. The host advances again after it.
            if self.ready {
                return Ok(Wait::Now);
            }
            // What a pass asked for is taken up when the next one starts.
            if had_event {
                continue;
            }
            return Ok(self
                .runner
                .pass_wait(&Pass::new(), &mut self.turn, false, now));
        }
    }

    /// The frame to present, or `None` when the host shows everything. The app's, not a copy:
    /// nothing else can be asked of the app while it is held.
    ///
    /// A frame whose outcome is not [reported](Self::presented) counts as not presented, and what
    /// it changed is part of the next one.
    pub fn frame(&mut self) -> Result<Option<PresentationFrame<'_>>> {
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
        Ok(self.runner.presentation_frame())
    }

    /// Report what became of the frame of `generation`. The report of an older frame than the last
    /// is ignored.
    ///
    /// After [`PresentOutcome::Lost`], the next [`Self::advance`] asks for the frame again.
    pub fn presented(&mut self, generation: u64, outcome: PresentOutcome) {
        let released = self.runner.presentation.presented(generation, outcome);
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

    /// Let `time` pass, for an app whose clock the host drives
    /// ([`ClockMode::Controlled`](crate::automation::ClockMode::Controlled)).
    pub fn advance_clock(&mut self, time: Duration) {
        self.runner.core.ctx.env().advance_clock(time);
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
        let caret = self.runner.caret_area();
        if self.told.caret != caret {
            self.told.caret = caret;
            host.ask("caret area", |host| host.set_caret_area(caret));
        }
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

#[cfg(feature = "devtools")]
impl<C: Component> Drop for HostedApp<C> {
    fn drop(&mut self) {
        crate::debug::clear_devtools_log_sink();
    }
}

/// What the host has been told.
#[derive(Default)]
struct Told {
    title: Option<String>,
    pointer: Option<PointerShape>,
    caret: Option<Rect>,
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

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::automation::ClockMode;
    use crate::host::{Damage, HostKey, HostKeyCode, HostModifiers, HostSize, KeyEventKind};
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
        late: Rc<std::cell::RefCell<Option<std::sync::mpsc::Receiver<CommandLink<String>>>>>,
    }

    impl Component for Typist {
        type Message = String;
        type Properties = ();
        type State = String;

        fn create_state(&self, _: &()) -> String {
            String::new()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            let (send, receive) = std::sync::mpsc::channel();
            *self.late.borrow_mut() = Some(receive);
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

    fn key(ch: char) -> HostEvent {
        HostEvent::Key(HostKey::new(
            HostKeyCode::Key(KeyCode::Char(ch)),
            KeyEventKind::Press,
            HostModifiers::NONE,
        ))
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
    fn background_work_wakes_the_host_once_until_it_looks() {
        let typist = Typist::default();
        let late = typist.late.clone();
        let mut app = host(typist);
        let woken = Arc::new(AtomicUsize::new(0));
        let count = woken.clone();
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        app.advance().unwrap();
        app.set_waker(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        }));
        let before = woken.load(Ordering::SeqCst);

        let link = late.borrow_mut().take().expect("a command");
        let link = link.recv_timeout(Duration::from_secs(5)).expect("a link");
        std::thread::spawn(move || {
            link.send("one".into());
            link.send("two".into());
        })
        .join()
        .unwrap();
        assert_eq!(woken.load(Ordering::SeqCst) - before, 1);
        assert_eq!(app.advance().unwrap(), Wait::Now);
        let text = shown(&mut app, PresentOutcome::Presented).expect("a frame");
        assert!(text.contains("two"), "{text}");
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

        app.dispatch(HostEvent::Focus(false));
        app.advance().unwrap();
        shown(&mut app, PresentOutcome::Presented);
        assert_eq!(host.take(), [HostCall::CaretArea(None)]);
    }

    #[test]
    fn a_host_s_clipboard_is_all_there_is_to_copy_to() {
        struct Copies;
        impl Component for Copies {
            type Message = ();
            type Properties = ();
            type State = Option<bool>;

            fn create_state(&self, _: &()) -> Option<bool> {
                None
            }

            fn init(&mut self, ctx: &mut Context<Self>) -> Update {
                // A terminal would take it through OSC 52, and the copy would succeed.
                ctx.state = Some(ctx.clipboard().copy("text").is_ok());
                Update::none()
            }

            fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
                Update::none()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                Text::new(format!("{:?}", ctx.state)).into()
            }
        }
        let mut app = host(Copies);
        app.advance().unwrap();
        let text = shown(&mut app, PresentOutcome::Presented).expect("a frame");
        assert!(text.starts_with("Some(false)"), "{text}");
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
    fn a_pane_s_new_picture_wakes_the_host_and_paints_nothing_else() {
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
    }
}
