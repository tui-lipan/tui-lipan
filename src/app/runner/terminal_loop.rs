//! The terminal as the host of an app: its loop, and what reads it.

use crate::backend::terminal::Terminal as NativeTerminal;
use crate::backend::terminal::control as vt;

use super::terminal_services::TerminalServices;
use super::wait::poll_timeout;
use super::*;
#[cfg(not(unix))]
use crate::app::input::convert::crossterm_events::host_event;
use crate::backend::TerminalGuard;
#[cfg(not(unix))]
use crate::backend::terminal_handoff::stdin_reader_is_paused;
use crate::backend::terminal_handoff::take_handoff_full_repaint_request;

pub(super) const HOST_COLOR_REFRESH_QUIET_WINDOW: Duration = Duration::from_millis(50);

/// How often the run loop checks the host size for a resize whose event never arrived. A fallback,
/// so it may lag a little; the host's own resize notification remains the prompt path.
pub(super) const SIZE_POLL_INTERVAL: Duration = Duration::from_millis(100);

pub(in crate::app::runner) fn invalidate_previous_frame<B: crate::backend::terminal::Backend>(
    terminal: &mut NativeTerminal<B>,
) {
    terminal.invalidate();
}

/// Whether the terminal may have other colors after `event`.
pub(super) fn host_colors_may_follow(event: &HostEvent) -> bool {
    matches!(
        event,
        HostEvent::ColorScheme(_) | HostEvent::Focus(true) | HostEvent::Resize(_)
    )
}

pub(super) fn deferred_host_color_refresh_deadline(now: Instant) -> Instant {
    now + HOST_COLOR_REFRESH_QUIET_WINDOW
}

pub(super) fn host_color_refresh_wait_remaining(
    quiet_until: Option<Instant>,
    now: Instant,
) -> Option<Duration> {
    quiet_until
        .filter(|deadline| now < *deadline)
        .map(|deadline| deadline.saturating_duration_since(now))
}

/// How long a run keeps going after its terminal hangs up.
///
/// An app that handles `SIGHUP` is usually still tidying up when its input reports the hang-up,
/// and ending the run at once would cut that short. One that ignores the signal would otherwise wait
/// forever for input that cannot arrive, so the run ends once this has passed.
#[cfg(unix)]
pub(super) const HOST_HANG_UP_GRACE: Duration = Duration::from_secs(10);

/// The one reader of the host terminal for a run.
///
/// Unix fullscreen sessions read on the UI thread and negotiate pixel coordinates. Inline sessions
/// read on the UI thread so a second reader cannot consume a cursor position reply.
/// Windows reads console input through crossterm on a managed worker thread.
pub(super) struct PlatformInputCoordinator {
    #[cfg(unix)]
    fullscreen: Option<input_coordinator::UnixInputCoordinator>,
    #[cfg(unix)]
    inline: Option<crate::backend::host_input::InlineHostReader>,
    #[cfg(not(unix))]
    crossterm: Option<CrosstermReader>,
}

impl PlatformInputCoordinator {
    pub(super) fn start(
        surface: &SurfaceDriver,
        host_color_refresh_enabled: bool,
        initial_colors: Option<HostTerminalColors>,
        panic_input_control: crate::backend::terminal_handoff::InputHandoffSlot,
    ) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            if surface.is_inline() {
                let _ = (
                    host_color_refresh_enabled,
                    initial_colors,
                    panic_input_control,
                );
                return Ok(Self {
                    fullscreen: None,
                    inline: Some(crate::backend::host_input::InlineHostReader::start()?),
                });
            }
            let _ = (host_color_refresh_enabled, initial_colors);
            let fullscreen = input_coordinator::UnixInputCoordinator::start(panic_input_control)?;
            Ok(Self {
                fullscreen: Some(fullscreen),
                inline: None,
            })
        }
        #[cfg(not(unix))]
        {
            let _ = (
                host_color_refresh_enabled,
                initial_colors,
                panic_input_control,
            );
            let crossterm = (!surface.is_inline())
                .then(CrosstermReader::start)
                .transpose()?;
            Ok(Self { crossterm })
        }
    }

    pub(super) fn owns_fullscreen_input(&self) -> bool {
        cfg_select! {
            unix => self.fullscreen.is_some(),
            _ => false,
        }
    }

    pub(super) fn receiver(&self) -> Option<&mpsc::Receiver<RunnerEvent>> {
        cfg_select! {
            unix => self.fullscreen.as_ref().map(|coordinator| coordinator.receiver()),
            _ => self.crossterm.as_ref().map(|reader| &reader.events),
        }
    }

    /// What ends the loop's wait from any thread, and says whether it could.
    pub(super) fn waker(&self) -> Option<Box<dyn Fn() -> bool + Send + Sync>> {
        if let Some(sender) = self.sender() {
            return Some(Box::new(move || sender.send(RunnerEvent::Command).is_ok()));
        }
        #[cfg(unix)]
        {
            let wake = self.inline.as_ref()?.waker()?;
            Some(Box::new(move || {
                wake();
                true
            }))
        }
        #[cfg(not(unix))]
        None
    }

    /// A sender into the channel [`Self::receiver`] drains, so the control channel wakes the loop.
    #[cfg(unix)]
    pub(super) fn sender(&self) -> Option<input_coordinator::EventSender> {
        self.fullscreen
            .as_ref()
            .map(|coordinator| coordinator.sender())
    }

    #[cfg(not(unix))]
    pub(super) fn sender(&self) -> Option<mpsc::Sender<RunnerEvent>> {
        self.crossterm.as_ref().map(|reader| reader.sender.clone())
    }

    pub(super) fn request_host_colors(&self, previous: Option<HostTerminalColors>) -> bool {
        #[cfg(unix)]
        if let Some(coordinator) = &self.fullscreen {
            coordinator.request_host_colors(previous);
            return true;
        }
        let _ = previous;
        false
    }

    /// Whether the reader checks the host size itself, sending a resize when it changes. Unix
    /// does, so a second check on the UI thread would only repeat its system call.
    pub(super) fn watches_window_size(&self) -> bool {
        #[cfg(unix)]
        return self.fullscreen.is_some() || self.inline.is_some();
        #[cfg(not(unix))]
        false
    }

    /// Ask the host for pixel-precise pointer reports exactly while some terminal on screen will
    /// read them. Only Unix fullscreen negotiates them, so every other reader leaves the host
    /// reporting cells.
    #[cfg(feature = "terminal")]
    pub(super) fn sync_pixel_mouse(&self, wanted: bool) {
        #[cfg(unix)]
        if crate::app::input::pixel_mouse::note_wanted(wanted)
            && let Some(coordinator) = &self.fullscreen
        {
            coordinator.sync_pixel_mouse();
        }
        #[cfg(not(unix))]
        let _ = wanted;
    }
}

/// crossterm's console reader on a thread the run stops and joins before it restores the terminal.
#[cfg(not(unix))]
pub(super) struct CrosstermReader {
    events: mpsc::Receiver<RunnerEvent>,
    sender: mpsc::Sender<RunnerEvent>,
    stop: Arc<AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}

#[cfg(not(unix))]
impl CrosstermReader {
    pub(super) fn start() -> std::io::Result<Self> {
        let (sender, events) = mpsc::channel::<RunnerEvent>();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = std::thread::Builder::new()
            .name("crossterm-reader".into())
            .spawn({
                let tx = sender.clone();
                let stop = Arc::clone(&stop);
                move || {
                    while !stop.load(Ordering::SeqCst) {
                        if stdin_reader_is_paused() {
                            std::thread::sleep(Duration::from_millis(25));
                            continue;
                        }
                        match crossterm::event::poll(Duration::from_millis(100)) {
                            Ok(true) => match crossterm::event::read() {
                                Ok(ev) => {
                                    if tx.send(RunnerEvent::Host(host_event(ev))).is_err() {
                                        break;
                                    }
                                }
                                Err(err) => {
                                    let _ = tx.send(RunnerEvent::InputError(err.to_string()));
                                    break;
                                }
                            },
                            Ok(false) => {}
                            Err(err) => {
                                let _ = tx.send(RunnerEvent::InputError(err.to_string()));
                                break;
                            }
                        }
                    }
                }
            })?;
        Ok(Self {
            events,
            sender,
            stop,
            worker: Some(worker),
        })
    }
}

#[cfg(not(unix))]
impl Drop for CrosstermReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Keeps a command wake hook installed for the event loop's lifetime.
pub(super) struct CommandWakeHook(crate::callback::CommandWake);

impl CommandWakeHook {
    /// Call `wake` once per notification until the loop clears `pending`.
    pub(super) fn install(
        commands: &crate::callback::CommandWake,
        pending: &Arc<AtomicBool>,
        wake: impl Fn() -> bool + Send + Sync + 'static,
    ) -> Self {
        let pending = pending.clone();
        commands.set_hook(Some(Arc::new(move || {
            if !pending.swap(true, Ordering::AcqRel) && !wake() {
                pending.store(false, Ordering::Release);
            }
        })));
        Self(commands.clone())
    }
}

impl Drop for CommandWakeHook {
    fn drop(&mut self) {
        self.0.set_hook(None);
    }
}

/// The events of the reader this run has.
pub(super) struct PlatformEvents<'a> {
    input: &'a PlatformInputCoordinator,
    inline: bool,
}

impl input_queue::EventSource for PlatformEvents<'_> {
    fn wait(&mut self, timeout: Duration) -> Result<Option<RunnerEvent>> {
        if self.inline {
            return recv_inline_event(self.input, timeout);
        }
        #[cfg(unix)]
        if let Some(reader) = &self.input.fullscreen {
            return reader.read(timeout);
        }
        if timeout.is_zero() {
            try_recv_channel(self.input.receiver())
        } else {
            recv_channel(self.input.receiver(), timeout)
        }
    }

    fn poll(&mut self) -> Result<Option<RunnerEvent>> {
        self.wait(Duration::ZERO)
    }
}

/// Read one inline-surface event on the UI thread, waiting at most `timeout`.
pub(super) fn recv_inline_event(
    input: &PlatformInputCoordinator,
    timeout: Duration,
) -> Result<Option<RunnerEvent>> {
    #[cfg(unix)]
    {
        use crate::backend::host_input::HostRead;

        let Some(reader) = &input.inline else {
            return Ok(None);
        };
        Ok(match reader.read(timeout)? {
            HostRead::Input(event) => Some(RunnerEvent::Host(event)),
            HostRead::HungUp => Some(RunnerEvent::HostHungUp),
            HostRead::ThemeRefresh | HostRead::Quiet => None,
        })
    }
    #[cfg(not(unix))]
    {
        let _ = input;
        if crossterm::event::poll(timeout)? {
            return Ok(Some(RunnerEvent::Host(host_event(
                crossterm::event::read()?
            ))));
        }
        Ok(None)
    }
}

pub(super) fn recv_channel(
    rx: Option<&mpsc::Receiver<RunnerEvent>>,
    timeout: Duration,
) -> Result<Option<RunnerEvent>> {
    let Some(rx) = rx else {
        return Ok(None);
    };
    match rx.recv_timeout(timeout) {
        Ok(event) => Ok(Some(event)),
        Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "fullscreen input worker disconnected",
        )
        .into()),
    }
}

pub(super) fn try_recv_channel(
    rx: Option<&mpsc::Receiver<RunnerEvent>>,
) -> Result<Option<RunnerEvent>> {
    let Some(rx) = rx else {
        return Ok(None);
    };
    match rx.try_recv() {
        Ok(event) => Ok(Some(event)),
        Err(mpsc::TryRecvError::Empty) => Ok(None),
        Err(mpsc::TryRecvError::Disconnected) => Err(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "fullscreen input worker disconnected",
        )
        .into()),
    }
}

impl<C: Component> AppRunner<C> {
    fn refresh_host_terminal_colors(&mut self, platform_input: &PlatformInputCoordinator) -> bool {
        if !self.host_terminal_color_refresh_enabled() {
            return false;
        }

        let previous = self.core.ctx.host_terminal_colors();
        if platform_input.request_host_colors(previous) {
            return false;
        }

        let Some(colors) = query_host_colors() else {
            return false;
        };

        self.apply_host_terminal_colors(colors, true)
    }

    /// Run the application event loop.
    ///
    /// With `TUI_LIPAN_SNAPSHOT` set, this instead renders one frame off-screen,
    /// writes a snapshot artifact to that path, and returns without entering raw
    /// mode. `TUI_LIPAN_SNAPSHOT_VIEWPORT`, `_VIEWPORTS`, `_FRAMES`, `_FOCUS`,
    /// `_ADVANCE_MS`, and `_DIAGNOSTIC` tune the capture; see `docs/testing.md`.
    pub fn run(mut self) -> Result<()> {
        if let Some(config) = headless_record::HeadlessRecordConfig::from_env() {
            return self.run_headless_record(config?);
        }
        if let Some(config) = headless_snapshot::HeadlessSnapshotConfig::from_env() {
            return self.run_headless_snapshot(config?);
        }
        if std::env::var_os(HEADLESS_AUTOMATION_ENV).is_some() {
            return self.run_headless_automation();
        }
        crate::debug::init_logging();
        #[cfg(feature = "devtools")]
        let _logs = self
            .devtools_config
            .logs
            .then(|| self.subscribe_terminal_logs());
        let debug_enabled = crate::debug::enabled();
        let panic_surface_mode = self.surface.mode();
        let mut exit_element: Option<Element> = None;
        let contrast_policy = self.contrast_policy;
        let panic_keyboard_enhancement = Arc::new(AtomicBool::new(false));
        let panic_theme_notifications = Arc::new(AtomicBool::new(false));
        let panic_input_control = crate::backend::terminal_handoff::input_handoff_slot();
        let hook_keyboard_enhancement = Arc::clone(&panic_keyboard_enhancement);
        let hook_theme_notifications = Arc::clone(&panic_theme_notifications);
        let hook_input_control = Arc::clone(&panic_input_control);
        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            crate::backend::terminal_handoff::pause_input_from_slot(&hook_input_control);
            crate::backend::restore_terminal_on_panic(
                panic_surface_mode,
                hook_keyboard_enhancement.load(Ordering::SeqCst),
                hook_theme_notifications.load(Ordering::SeqCst),
            );
            if debug_enabled {
                crate::debug::internal_log!("[tui-lipan] panic: {}", info);
            }
            default_hook(info);
        }));

        let result = (|| -> Result<()> {
            #[cfg(feature = "dev-reload")]
            let mut reload = dev_reload::Session::connect();
            #[cfg(feature = "dev-reload")]
            let resume_screen = reload.as_ref().and_then(dev_reload::Session::resume_screen);
            #[cfg(not(feature = "dev-reload"))]
            let resume_screen = None;
            let (mut terminal, guard, colors) = TerminalGuard::enter(
                self.surface.mode(),
                self.mouse_enabled,
                self.require_utf8,
                self.host_terminal_color_refresh_enabled(),
                panic_keyboard_enhancement.as_ref(),
                resume_screen,
            )?;
            #[cfg(feature = "dev-reload")]
            if let Some(session) = &reload {
                session.adopted_screen(self.surface.is_inline());
                #[cfg(unix)]
                if guard.silent {
                    session.note_silent_host();
                }
            }
            self.core
                .ctx
                .env()
                .host_cursor_style
                .set(guard.host_cursor_style);
            self.core.ctx.env().program_resume_host.set(true);
            self.core
                .ctx
                .env()
                .host_drag_and_drop
                .set_supported(crate::style::host_speaks_drag_and_drop());
            #[cfg(feature = "terminal")]
            {
                self.core.tree.host_cursor_style = guard.host_cursor_style;
            }
            let mut guard = guard;
            // Route the stop signals through the loop for as long as we own the
            // terminal, so a stop — ours, an external `kill -TSTP`, or a tty
            // access from the background — releases it first.
            let stop_signals = crate::app::job_control::install_stop_handler(
                !self.surface.mode().is_inline(),
                &self.core.command_wake,
            );
            if let Some(colors) = colors {
                self.apply_host_terminal_colors(colors, false);
            }
            let outbox = terminal_services::Outbox::default();
            let services = self
                .terminal_host_services
                .take()
                .unwrap_or_else(|| Box::new(TerminalServices::new(outbox.clone())));
            self.core.ctx.env().host.set_services(services);

            // Startup probing above deliberately finishes before the platform reader takes
            // ownership of terminal input.
            let platform_input = PlatformInputCoordinator::start(
                &self.surface,
                self.host_terminal_color_refresh_enabled(),
                self.core.ctx.host_terminal_colors(),
                Arc::clone(&panic_input_control),
            )?;
            if platform_input.owns_fullscreen_input() && self.host_terminal_color_refresh_enabled()
            {
                let notifications_enabled = guard.enable_theme_notifications()?;
                panic_theme_notifications.store(notifications_enabled, Ordering::SeqCst);
            }

            let size = terminal.size()?;
            #[cfg(feature = "ui-snapshot-json")]
            let recording = input_recording::Recording::from_env(
                size.width,
                size.height,
                self.surface.is_inline(),
            )?;
            self.core.note_layout_host_size(size.width, size.height);
            #[cfg(feature = "dev-reload")]
            let restore = reload.as_ref().map(|session| session.restore(&mut self));
            self.mount(self.content_bounds(size.width, size.height));
            #[cfg(feature = "dev-reload")]
            if let Some(restore) = restore {
                restore.finish(&mut self);
            }

            // Initial render.
            self.render(&mut terminal)?;

            // Held only for its Drop, which unlinks the socket when run() ends.
            #[cfg(unix)]
            let mut _control_guard = None;
            #[cfg(not(unix))]
            if control::control_path().is_some() && platform_input.sender().is_some() {
                return Err(control::unsupported().into());
            }
            #[cfg(unix)]
            if let Some(path) = control::control_path() {
                // Send into the channel the loop actually drains, so a request wakes it.
                match platform_input.sender() {
                    Some(sender) => {
                        _control_guard = Some(control::spawn(
                            path.clone(),
                            #[cfg(feature = "mcp")]
                            self.mcp.is_some(),
                            self.control_queue.clone(),
                            move || sender.send(RunnerEvent::Control).is_ok(),
                        )?);
                        crate::debug::internal_log!(
                            "[tui-lipan] control socket at {}",
                            path.display()
                        );
                    }
                    None => {
                        crate::debug::internal_log!(
                            "[tui-lipan] control socket disabled: no input channel to wake"
                        );
                    }
                }
            }

            #[cfg(feature = "dev-reload")]
            if let Some(session) = &reload {
                session.ready()?;
            }

            #[cfg(feature = "terminal")]
            let terminal_wake_pending = Rc::new(std::cell::Cell::new(false));
            #[cfg(feature = "terminal")]
            let terminal_waker: Option<Rc<dyn Fn()>> = platform_input.sender().map(|sender| {
                let pending = terminal_wake_pending.clone();
                Rc::new(move || {
                    if !pending.replace(true) && sender.send(RunnerEvent::TerminalMutation).is_err()
                    {
                        pending.set(false);
                    }
                }) as Rc<dyn Fn()>
            });
            #[cfg(all(unix, feature = "native-pane"))]
            let mut native_pane = platform_input
                .fullscreen
                .as_ref()
                .and_then(|input| input.attach_pane());
            let mut input = InputQueue::new(PlatformEvents {
                input: &platform_input,
                inline: self.surface.is_inline(),
            });
            #[cfg(feature = "ui-snapshot-json")]
            {
                input.recording = recording;
            }
            // Background commands wake the loop through its event channel; without this, their
            // messages would wait for the next unrelated event or idle timeout.
            let command_wake_pending = Arc::new(AtomicBool::new(false));
            let command_wake_hook = platform_input.waker().map(|wake| {
                CommandWakeHook::install(&self.core.command_wake, &command_wake_pending, wake)
            });
            // Something may have come before there was anyone to wake.
            self.core.command_wake.notify();
            // A reader that says when the window is resized leaves nothing to look for.
            let wakes_for_all = command_wake_hook.is_some() && platform_input.watches_window_size();
            #[cfg(feature = "image")]
            let _image_ready_wake =
                crate::render::renderers::image::wake_on_protocol_ready(&self.core.command_wake);
            #[cfg(unix)]
            let mut host_hung_up_at: Option<Instant> = None;

            let mut host_color_refresh_quiet_until: Option<Instant> = None;
            let mut turn = Turn::new(self.frame_interval);
            #[cfg(feature = "terminal")]
            {
                turn.terminal_waker = terminal_waker;
            }
            // Last terminal size we observed. Used as a fallback for missed
            // SIGWINCH/Resize events (see the size-poll check below).
            let mut last_known_size = terminal.size().unwrap_or_default();
            let mut last_size_poll = Instant::now();

            while !self.core.ctx.should_quit() {
                // Cleared before the pass takes up what a wake may have been for, which is before it
                // blocks: a wake in between is for something it will not miss, and a later one ends
                // the wait. Only the wait may be where a wake is noticed. An inline surface's is a
                // byte, and whatever else reads the terminal can swallow it.
                command_wake_pending.store(false, Ordering::Release);
                #[cfg(feature = "dev-reload")]
                if let Some(session) = &mut reload
                    && session.poll(&mut self)
                {
                    // Skip the exit view and transcript on supervised shutdown.
                    self.terminal.reset_cursor(terminal.backend_mut())?;
                    self.core.shutdown();
                    if !self.surface.is_inline() && session.hold_screen() {
                        guard.hold_screen = true;
                        terminal.preserve_cursor();
                    }
                    return Ok(());
                }
                let mut pass = self.start_pass();
                self.queue_commands();
                let modifier_reporting = self.wants_modifier_reporting();
                if guard.set_modifier_key_reporting(modifier_reporting)? {
                    self.modifier_reporting_changed(modifier_reporting, &mut pass.dirty);
                }
                self.advance_pass(&mut pass, &mut turn);

                // Fallback for missed Resize events. In fullscreen mode the
                // loop relies on the reader delivering a Resize event (driven by
                // SIGWINCH) to redraw. Some compositors — e.g. a tiling WM
                // reflowing our window after a neighbor closes — resize the PTY
                // without that event reaching us, so the UI stays at the old
                // size until the next unrelated input. Poll the real size and
                // force a full redraw when it drifts. Only relevant on the
                // background-reader (fullscreen) path; inline mode reads events
                // on the main thread and relies on the presenter to detect size changes.
                //
                // Poll on a timer to bound the number of system calls during pointer motion,
                // which can drive hundreds of passes a second. Readers that watch the window
                // size themselves need no extra poll.
                let size_poll_due = platform_input.receiver().is_some()
                    && !platform_input.watches_window_size()
                    && last_size_poll.elapsed() >= SIZE_POLL_INTERVAL;
                if size_poll_due {
                    last_size_poll = Instant::now();
                }
                if size_poll_due
                    && let Ok(size) = terminal.size()
                    && size != last_known_size
                {
                    last_known_size = size;
                    host_color_refresh_quiet_until =
                        Some(deferred_host_color_refresh_deadline(Instant::now()));
                    crate::debug::internal_log!("[tui-lipan] dirty: resize (size poll)");
                    pass.dirty.mark_full();
                }

                if self.sync_mouse_capture_preference(&mut terminal)? {
                    pass.dirty.mark_full();
                }
                #[cfg(feature = "terminal")]
                platform_input.sync_pixel_mouse(self.core.tree.has_terminal_pixel_mouse());

                // A host that hung up is given a while to come back.
                #[cfg(unix)]
                let hang_up_left =
                    host_hung_up_at.map(|at| HOST_HANG_UP_GRACE.saturating_sub(at.elapsed()));
                #[cfg(not(unix))]
                let hang_up_left = None;
                if hang_up_left == Some(Duration::ZERO) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "the host terminal hung up",
                    )
                    .into());
                }

                let now = self.clock_now();
                let wait = self.pass_wait(&pass, &mut turn, input.has_next(), now);
                let timeout = poll_timeout(
                    wait,
                    now,
                    [
                        hang_up_left,
                        host_color_refresh_wait_remaining(
                            host_color_refresh_quiet_until,
                            Instant::now(),
                        ),
                    ],
                    // A request that could not be carried out is tried again.
                    if wakes_for_all
                        && stop_signals.wakes()
                        && !crate::app::job_control::request_pending()
                    {
                        wait::UNTIL_WOKEN
                    } else {
                        wait::POLL
                    },
                );

                #[cfg(feature = "dev-reload")]
                let timeout = reload
                    .as_ref()
                    .map_or(timeout, |s| timeout.min(s.next_poll()));
                let mut event = input.wait(timeout)?;
                turn.unsettled |= event.is_some();
                // Wakes say nothing more than that there is something to do. Under a flood there are
                // several for each pass, and what comes behind them is not to wait for as many.
                //
                // This ends. A command wake is sent by the thread that sets `command_wake_pending`, which
                // only the start of a pass clears: one can be set and sent meanwhile, besides those
                // that were set in earlier passes by a thread that has yet to send. A terminal's is sent
                // on this thread, which runs nothing in here that does.
                while event.as_ref().is_some_and(RunnerEvent::is_wake) {
                    #[cfg(feature = "terminal")]
                    if event == Some(RunnerEvent::TerminalMutation) {
                        terminal_wake_pending.set(false);
                        pass.dirty.mark_terminal_graphics();
                    }
                    event = input.wait(Duration::ZERO)?;
                }
                let handled_input = matches!(event, Some(RunnerEvent::Host(_)));
                #[cfg(all(unix, feature = "native-pane"))]
                if let Some(pane) = &native_pane {
                    pane.sync_profile(&mut self, &mut pass.dirty);
                }
                match event {
                    #[cfg(unix)]
                    Some(RunnerEvent::HostTerminalColorRefreshRequested) => {
                        host_color_refresh_quiet_until =
                            Some(deferred_host_color_refresh_deadline(Instant::now()));
                        self.request_host_terminal_color_refresh_from_event();
                    }
                    Some(RunnerEvent::InputError(message)) => {
                        return Err(std::io::Error::other(message).into());
                    }
                    #[cfg(unix)]
                    Some(RunnerEvent::HostHungUp) => {
                        host_hung_up_at.get_or_insert_with(Instant::now);
                    }
                    #[cfg(unix)]
                    Some(RunnerEvent::Control) => {
                        if self.drain_control_requests() {
                            pass.dirty.mark_full();
                        }
                    }
                    Some(RunnerEvent::Host(event)) => {
                        if host_colors_may_follow(&event) {
                            host_color_refresh_quiet_until =
                                Some(deferred_host_color_refresh_deadline(Instant::now()));
                        }
                        #[cfg(feature = "ui-snapshot-json")]
                        if let Some(recording) = &mut input.recording {
                            recording.observe(&event, &self);
                        }
                        self.handle_event(event, &mut terminal, &mut input, &mut pass, &mut turn)?;
                    }
                    Some(RunnerEvent::Command) | None => {}
                    #[cfg(feature = "terminal")]
                    Some(RunnerEvent::TerminalMutation) => {}
                }

                let intake = turn
                    .pacer
                    .intake(self.messages_taken, handled_input && pass.dirty.is_dirty());
                self.run_updates(&mut pass, intake)?;
                #[cfg(feature = "ui-snapshot-json")]
                if handled_input
                    && self.core.ctx.should_quit()
                    && let Some(recording) = &mut input.recording
                {
                    recording.omit_exit();
                }

                // A FocusIn refresh is commonly followed by resize events. Keep
                // the request pending until queued events drain and focus/resize
                // activity has been quiet briefly, then pause whichever input
                // reader owns the terminal and perform one complete OSC 4/10/11
                // probe.
                // A lookahead can poll the tty. Leave it to keyboard batching
                // unless a probe actually depends on the input queue being empty.
                let host_color_refresh =
                    if host_color_refresh_quiet_until.is_some_and(|until| Instant::now() < until) {
                        false
                    } else {
                        host_color_refresh_quiet_until = None;
                        self.core
                            .ctx
                            .env()
                            .host_terminal_color_refresh_requested
                            .get()
                            && input.peek()?.is_none()
                            && self.take_host_terminal_color_refresh_request()
                            && self.refresh_host_terminal_colors(&platform_input)
                    };

                // Suspend between frames, before anything is drawn. The resume
                // arms the handoff repaint, so the next iteration redraws over
                // whatever the shell left behind.
                if self.run_pending_suspend() {
                    turn.unsettled = true;
                    continue;
                }

                self.update_mouse_pointer(terminal.backend_mut())?;
                self.flush_host_drag_and_drop(terminal.backend_mut())?;
                self.flush_program_resume(terminal.backend_mut())?;
                if !outbox.borrow().is_empty() {
                    terminal.backend_mut().write_all(&outbox.take())?;
                    terminal.backend_mut().flush()?;
                }
                if take_handoff_full_repaint_request() {
                    // Basic capture comes back with the terminal, but all-motion
                    // tracking (1003) does not: forget it so the next render
                    // re-enables it and hover keeps working.
                    self.mouse_all_motion_enabled = false;
                    self.terminal.pointer.invalidate();
                    pass.redraw(Redraw::Handoff);
                }
                if host_color_refresh {
                    pass.redraw(Redraw::HostColors);
                }
                if terminal
                    .backend()
                    .default_background_differs(self.core.ctx.host_default_background())
                {
                    pass.dirty.mark_paint();
                }
                if self.sync_mouse_capture_preference(&mut terminal)? {
                    pass.dirty.mark_full();
                }
                self.settle_pass(&mut pass, &mut turn);

                if self.batches_pass(&pass, &mut input, &turn)? {
                    self.batch_pass(&mut terminal, &pass, &mut turn)?;
                    continue;
                }
                if turn.pacer.hold(pass.frame(), pass.behind, self.clock_now()) {
                    continue;
                }
                self.draw_pass(&mut terminal, &pass, &mut turn)?;
                #[cfg(all(unix, feature = "native-pane"))]
                if let Some(pane) = &mut native_pane {
                    pane.publish(&self);
                }
            }
            #[cfg(all(unix, feature = "native-pane"))]
            drop(native_pane);

            if let Some(f) = &self.exit_view_fn {
                exit_element = Some((f)(&self.core.component, &self.core.ctx));
            }

            // Exit path has two branches:
            // - Transcript mode: finish_inline_exit replays the full committed
            //   document (history only, no live viewport), then if an exit view
            //   was provided it is appended as the final transcript entry.
            // - Ephemeral / Fullscreen: finish_inline_exit positions the cursor
            //   below the viewport and prints a newline to scroll it into view.
            let include_live_viewport = exit_element.is_none();

            self.terminal.reset_cursor(terminal.backend_mut())?;
            self.finish_inline_exit(&mut terminal, include_live_viewport)?;

            if self.surface.is_transcript()
                && let Some(element) = exit_element.take()
            {
                self.clear_inline_transcript_surface_for_exit(&mut terminal)?;
                self.flush_inline_element_commit(&mut terminal, element)?;
                terminal.backend_mut().flush()?;
            }

            self.core.shutdown();
            #[cfg(feature = "ui-snapshot-json")]
            if let Some(recording) = input.recording {
                recording.finish()?;
            }
            Ok(())
        })();

        panic_keyboard_enhancement.store(false, Ordering::SeqCst);
        panic_theme_notifications.store(false, Ordering::SeqCst);

        if result.is_ok()
            && let Some(element) = exit_element
            && let Err(err) = exit_view::render(element, contrast_policy, self.terminal_bg)
        {
            crate::debug::internal_log!("[tui-lipan] exit view error: {}", err);
        }

        if let Err(err) = &result {
            crate::debug::internal_log!("[tui-lipan] error: {}", err);
        }

        result
    }

    fn finish_inline_exit(
        &mut self,
        terminal: &mut crate::backend::Terminal,
        include_live_viewport: bool,
    ) -> Result<()> {
        if !self.surface.is_inline() || self.surface.inline.viewport_metrics.height == 0 {
            return Ok(());
        }

        if self.surface.is_transcript() {
            self.replay_inline_transcript_document(terminal, include_live_viewport)?;
            terminal.backend_mut().flush()?;
            return Ok(());
        }

        let size = terminal.size()?;
        if size.height == 0 {
            return Ok(());
        }

        let below_viewport = self
            .surface
            .inline
            .viewport_metrics
            .y
            .saturating_add(self.surface.inline.viewport_metrics.height);
        let row = below_viewport.min(size.height.saturating_sub(1));

        vt::move_to(terminal.backend_mut(), 0, row)?;
        vt::send(terminal.backend_mut(), "\n")?;
        terminal.backend_mut().flush()?;
        Ok(())
    }
}
