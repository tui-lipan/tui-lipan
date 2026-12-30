#![allow(unsafe_code)]

use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use crate::app::input::pixel_mouse;
use crate::backend::host_input::is_hang_up;
use crate::backend::terminal_handoff::{
    InputHandoffControl, InputHandoffSlot, register_input_handoff_control,
    unregister_input_handoff_control,
};
use crate::backend::unix_input::{Decoder, Report, tty::*};
use crate::host::{HostEvent, HostPointerKind, HostSize};
use crate::style::HostTerminalColors;
use crate::style::terminal_colors::{HostColorResponseParser, build_live_color_query_batch};

use super::RunnerEvent;

const INPUT_POLL_INTERVAL: Duration = Duration::from_millis(100);
const HOST_COLOR_QUERY_TIMEOUT: Duration = Duration::from_millis(200);
/// How often the reader asks the host for its size. `SIGWINCH` reports a resize as it happens; this
/// only backs up a signal that never arrived, and asking after every read would cost a system call
/// per pointer report.
const SIZE_CHECK_INTERVAL: Duration = Duration::from_millis(100);
/// How long a switch of the pointer encoding waits for the host to confirm it before asking again.
/// Only an answer that went missing waits this long.
const PIXEL_SWITCH_TIMEOUT: Duration = Duration::from_millis(500);
/// Asks the host which way it reports the pointer, for [`PixelSwitch`] to find the answer.
const PIXEL_MODE_QUERY: &[u8] = b"\x1b[?1016$p";
/// Asks the host for its cell size in pixels, reported by [`Report::CellSize`].
const CELL_SIZE_QUERY: &[u8] = b"\x1b[16t";

/// The fullscreen reader and its callers share one FIFO. Every producer that
/// can run while the UI thread sleeps also wakes the descriptor wait.
pub(super) struct UnixInputCoordinator {
    events: mpsc::Receiver<RunnerEvent>,
    control: Arc<InputControl>,
    panic_control: InputHandoffSlot,
}

#[derive(Clone)]
pub(super) struct EventSender {
    events: mpsc::Sender<RunnerEvent>,
    wake: Arc<UnixStream>,
}

impl EventSender {
    pub(super) fn send(&self, event: RunnerEvent) -> Result<(), ()> {
        self.events.send(event).map_err(|_| ())?;
        self.wake();
        Ok(())
    }

    fn wake(&self) {
        // A full pipe already wakes the reader. Publish the event before writing
        // so the reader can always find it after draining the pipe.
        loop {
            match (&*self.wake).write(&[1]) {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                _ => return,
            }
        }
    }
}

impl UnixInputCoordinator {
    pub(super) fn start(panic_control: InputHandoffSlot) -> io::Result<Self> {
        Self::with_terminal(
            open_terminal_input()?,
            panic_control,
            &crate::style::startup_input::take(),
        )
    }

    fn with_terminal(
        terminal: File,
        panic_control: InputHandoffSlot,
        early: &[u8],
    ) -> io::Result<Self> {
        let (wake, writer) = wake_pipe()?;
        let (event_tx, events) = mpsc::channel();
        let mut reader = Reader {
            size: WindowSizeWatch::new(&terminal),
            terminal,
            wake,
            input: FullscreenInput::default(),
            settle_at: None,
            query: None,
            stopped: false,
        };
        reader.input.sync_pixel_mouse(&mut QueryWriter::default());
        if !early.is_empty() {
            reader.input.push(early, &event_tx);
            reader.note_read();
        }
        let control = Arc::new(InputControl {
            reader: Mutex::new(reader),
            sender: EventSender {
                events: event_tx,
                wake: Arc::new(writer),
            },
            paused: AtomicBool::new(false),
            #[cfg(feature = "native-pane")]
            pane: Default::default(),
            ui_thread: std::thread::current().id(),
        });
        let handoff_control: Arc<dyn InputHandoffControl + Send + Sync> = control.clone();
        let weak_control = Arc::downgrade(&handoff_control);
        register_input_handoff_control(weak_control.clone());
        if let Ok(mut slot) = panic_control.lock() {
            *slot = Some(weak_control);
        }
        Ok(Self {
            events,
            control,
            panic_control,
        })
    }

    pub(super) fn receiver(&self) -> &mpsc::Receiver<RunnerEvent> {
        &self.events
    }

    #[cfg(feature = "native-pane")]
    pub(super) fn attach_pane(&self) -> Option<super::native_pane::NativePane> {
        let pane = super::native_pane::NativePane::attach(self.sender())?;
        self.control.pane.set(pane.control.clone()).ok()?;
        Some(pane)
    }

    pub(super) fn sender(&self) -> EventSender {
        self.control.sender.clone()
    }

    pub(super) fn read(&self, timeout: Duration) -> crate::Result<Option<RunnerEvent>> {
        use super::terminal_loop::{recv_channel, try_recv_channel};
        let queued = try_recv_channel(Some(&self.events))?;
        // Drain a decoded batch in order. Other producers can keep the
        // queue full indefinitely, so poll behind each of their wakes.
        // Any ready input joins the FIFO ahead of later producers.
        if matches!(queued, Some(RunnerEvent::Host(_))) {
            return Ok(queued);
        }
        // Drain the active connection with the ordinary pointer coalescer
        // and keyboard update passes. Still poll the PTY for each report.
        #[cfg(feature = "native-pane")]
        let queued =
            queued.or_else(|| self.control.pane.get()?.next_input().map(RunnerEvent::Host));
        let mut reader = self.control.reader();
        if reader.stopped || self.control.is_paused() {
            // A hung-up descriptor stays readable. Only application wakes and
            // the runner's hang-up grace deadline still matter.
            drop(reader);
            return match queued {
                Some(event) => Ok(Some(event)),
                None => recv_channel(Some(&self.events), timeout),
            };
        }
        let events = &self.control.sender.events;
        // Internal deadlines (such as the fallback size check) must not
        // advance an idle application. Keep the runner's original deadline.
        let deadline = Instant::now() + timeout;
        let mut remaining = if queued.is_some() {
            Duration::ZERO
        } else {
            timeout
        };
        loop {
            contain_reader_panic(events, || {
                if let Err(err) = reader.wait(remaining, events, &self.control.paused) {
                    reader.stopped = true;
                    let event = if is_hang_up(&err) {
                        RunnerEvent::HostHungUp
                    } else {
                        RunnerEvent::InputError(err.to_string())
                    };
                    let _ = events.send(event);
                }
            });
            if queued.is_some() {
                return Ok(queued);
            }
            let next = try_recv_channel(Some(&self.events))?;
            if next.is_some() || timeout.is_zero() || self.control.is_paused() {
                return Ok(next);
            }
            remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
        }
    }

    pub(super) fn request_host_colors(&self, previous: Option<HostTerminalColors>) {
        queue_color_refresh(&mut self.control.reader().query, previous);
    }

    #[cfg(feature = "terminal")]
    pub(super) fn sync_pixel_mouse(&self) {
        let mut reader = self.control.reader();
        if !reader.stopped && !self.control.is_paused() {
            reader.input.sync_pixel_mouse(&mut QueryWriter::default());
        }
    }
}

impl Drop for UnixInputCoordinator {
    fn drop(&mut self) {
        unregister_input_handoff_control();
        if let Ok(mut slot) = self.panic_control.lock() {
            *slot = None;
        }
    }
}

struct InputControl {
    reader: Mutex<Reader>,
    sender: EventSender,
    paused: AtomicBool,
    #[cfg(feature = "native-pane")]
    pane: std::sync::OnceLock<super::native_pane::PaneControl>,
    ui_thread: std::thread::ThreadId,
}

impl InputControl {
    fn reader(&self) -> std::sync::MutexGuard<'_, Reader> {
        self.reader.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl InputHandoffControl for InputControl {
    fn pause(&self) -> io::Result<()> {
        self.paused.store(true, Ordering::SeqCst);
        #[cfg(feature = "native-pane")]
        if let Some(pane) = self.pane.get() {
            pane.pause(true);
        }
        // Handoff normally runs between reads on the UI thread. A panic
        // elsewhere must wake and join any read in flight before restoring
        // the terminal. A panic inside the reader must never wait on itself.
        if self.ui_thread != std::thread::current().id() {
            self.sender.wake();
            drop(self.reader());
        }
        Ok(())
    }

    fn resume(&self) -> io::Result<()> {
        if self.is_paused() {
            let mut reader = self.reader();
            reader.terminal = open_terminal_input()?;
            reader.input = FullscreenInput::default();
            reader.settle_at = None;
            reader.query = None;
            // Suspend turned pixel reporting off. The host may also have
            // changed fonts while the external application was running.
            reader.input.ask_cell_size(&mut QueryWriter::default());
            reader.input.sync_pixel_mouse(&mut QueryWriter::default());
            self.paused.store(false, Ordering::SeqCst);
            #[cfg(feature = "native-pane")]
            if let Some(pane) = self.pane.get() {
                pane.pause(false);
            }
            let _ = self
                .sender
                .events
                .send(RunnerEvent::HostTerminalColorRefreshRequested);
        }
        Ok(())
    }

    fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }
}

fn contain_reader_panic(events: &mpsc::Sender<RunnerEvent>, read: impl FnOnce()) {
    if let Err(payload) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read)) {
        let message = if let Some(message) = payload.downcast_ref::<&str>() {
            *message
        } else if let Some(message) = payload.downcast_ref::<String>() {
            message.as_str()
        } else {
            "unknown panic payload"
        };
        let _ = events.send(RunnerEvent::InputError(format!(
            "Unix input reader panicked: {message}"
        )));
    }
}

struct Reader {
    terminal: File,
    wake: UnixStream,
    size: WindowSizeWatch,
    input: FullscreenInput,
    settle_at: Option<Instant>,
    query: Option<ActiveColorQuery>,
    stopped: bool,
}

impl Reader {
    fn note_read(&mut self) {
        // A complete key needs no second wake to disambiguate Escape.
        self.settle_at = (!self.input.decoder.at_input_boundary() || self.query.is_some())
            .then(|| Instant::now() + ESCAPE_DISAMBIGUATION);
    }

    /// Wait for input or a runner wake. A zero-duration peek still polls
    /// once, so a burst can be coalesced across reads.
    fn wait(
        &mut self,
        timeout: Duration,
        events: &mpsc::Sender<RunnerEvent>,
        paused: &AtomicBool,
    ) -> io::Result<()> {
        if self.input.pixel.deadline.is_some() {
            self.input
                .pixel
                .recheck(Instant::now(), &mut QueryWriter::default());
        }
        // Before starting an OSC probe read any input already waiting on
        // the tty. In particular it might begin a split escape sequence.
        let probe = self.query.as_ref().is_some_and(|q| q.deadline.is_none())
            && self.settle_at.is_none()
            && self.input.decoder.at_input_boundary();
        let wait = if probe || timeout.is_zero() {
            Duration::ZERO
        } else {
            timeout.min(next_poll_timeout(
                self.settle_at,
                self.query.as_ref(),
                [self.input.pixel.deadline, Some(self.size.next_check)],
            ))
        };
        let ready =
            match poll_terminal_input(&self.terminal, &self.wake, self.size.signal_fd(), wait) {
                Ok(ready) => ready,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => return Ok(()),
                Err(err) => return Err(err),
            };
        if ready.wake {
            drain_wake(&mut self.wake)?;
        }
        if paused.load(Ordering::SeqCst) {
            return Ok(());
        }
        if ready.resized {
            self.size.on_signal(&self.terminal, events, &mut self.input);
        }
        if ready.terminal {
            read_terminal_bytes(&mut self.terminal, &mut self.input, events)?;
            self.note_read();
        } else {
            if self.settle_at.is_some_and(|at| Instant::now() >= at) {
                self.input.settle(events);
                self.settle_at = None;
            }
            start_color_query_if_ready(
                &mut QueryWriter::default(),
                &mut self.input,
                &mut self.query,
                self.settle_at.is_none(),
            )?;
        }
        finish_color_query_if_ready(events, &mut self.input, &mut self.query);
        self.size.refresh(&self.terminal, events, &mut self.input);
        Ok(())
    }
}

#[derive(Default)]
struct FullscreenInput {
    decoder: Decoder,
    colors: HostColorResponseParser,
    pending_motion: Option<HostEvent>,
    pixel: PixelSwitch,
    drag_and_drop_events: crate::dnd::EventDecoder,
}

fn is_plain_motion(event: &HostEvent) -> bool {
    matches!(event, HostEvent::Pointer(pointer) if pointer.kind == HostPointerKind::Moved)
}

impl FullscreenInput {
    fn push(&mut self, bytes: &[u8], events: &mpsc::Sender<RunnerEvent>) -> bool {
        for &byte in bytes {
            let Some(report) = self.decoder.advance(byte) else {
                continue;
            };
            match report {
                Report::Host(event) => {
                    if self.pixel.unsure && matches!(event, HostEvent::Pointer(_)) {
                        continue;
                    }
                    if !self.send(event, events) {
                        return false;
                    }
                }
                Report::PixelMode(setting) => {
                    if !self.flush_motion(events) {
                        return false;
                    }
                    if let Some(pixels) = self.pixel.confirm(setting) {
                        pixel_mouse::note_mode_enabled(pixels);
                    }
                }
                Report::CellSize(width, height) => {
                    if !self.flush_motion(events) {
                        return false;
                    }
                    pixel_mouse::note_cell_size(width, height);
                    self.sync_pixel_mouse(&mut QueryWriter::default());
                }
                Report::Osc(body) => {
                    if let Some(body) = body.strip_prefix(b"72;") {
                        for event in self.drag_and_drop_events.push_body(body) {
                            if !self.send(HostEvent::DragAndDrop(event), events) {
                                return false;
                            }
                        }
                    } else {
                        self.colors.capture_body(body);
                    }
                }
                Report::Cursor(..) => {}
            }
        }
        self.flush_motion(events)
    }

    /// Ask the host how big its cells are now, after something that may have changed them.
    ///
    /// The window size cannot say on a host that pads its window, and the size asked at startup
    /// goes stale with a font zoom. Only a host that implements mode 1016 is asked: pixel reports
    /// are what read the answer.
    fn ask_cell_size(&mut self, out: &mut impl Write) {
        if pixel_mouse::host_supports() {
            let _ = out.write_all(CELL_SIZE_QUERY).and_then(|()| out.flush());
        }
    }

    fn settle(&mut self, events: &mpsc::Sender<RunnerEvent>) -> bool {
        self.decoder
            .settle()
            .is_none_or(|event| self.send(event, events))
    }

    /// Bring the host's SGR-pixels mode in line with what this run can make sense of and has a
    /// use for.
    ///
    /// Both halves of `pixel_mouse::is_active` can turn true after startup, because the cell size
    /// is re-derived from every resize, and a program can ask for pixels at any time. So the mode
    /// is synced whenever either may have changed, not only at startup.
    ///
    /// Only the fullscreen reader requests pixel mode. The switch takes effect once its input
    /// reaches the host's answer. See [`PixelSwitch`].
    fn sync_pixel_mouse(&mut self, out: &mut impl Write) {
        let wanted = pixel_mouse::should_request();
        if wanted == self.pixel.requested() {
            return;
        }
        let switch: &[u8] = if wanted {
            b"\x1b[?1016h"
        } else {
            crate::backend::terminal_transition::PIXEL_MOUSE_OFF.as_bytes()
        };
        // A host that never heard the escape keeps sending what it sent, and is read that way.
        if out
            .write_all(switch)
            .and_then(|()| out.write_all(PIXEL_MODE_QUERY))
            .and_then(|()| out.flush())
            .is_ok()
        {
            self.pixel.request(wanted);
        }
    }

    /// Send one event to the runner, keeping only the newest plain motion of a read.
    ///
    /// A host can hand over a whole frame's worth of pointer motion in one read - every pixel the
    /// pointer crossed. Each report sent wakes the UI thread for a pass of its loop, and the runner
    /// only ever wants where the pointer is now, so the reports behind the newest one are dropped
    /// here instead. Nothing is held across reads: the newest position goes out with the read that
    /// brought it, so coalescing never makes a hover arrive later.
    ///
    /// Only motion with no button held is merged. A press, a release, a drag, a wheel notch or a
    /// key each mean something on their own, so they go in order - behind the motion that came
    /// before them, so the runner still learns where the pointer was first.
    fn send(&mut self, event: HostEvent, events: &mpsc::Sender<RunnerEvent>) -> bool {
        if is_plain_motion(&event) {
            self.pending_motion = Some(event);
            return true;
        }
        self.flush_motion(events) && events.send(RunnerEvent::Host(event)).is_ok()
    }

    fn flush_motion(&mut self, events: &mpsc::Sender<RunnerEvent>) -> bool {
        self.pending_motion
            .take()
            .is_none_or(|motion| events.send(RunnerEvent::Host(motion)).is_ok())
    }
}

/// Switches of the host's pointer encoding (DEC 1016) that the host has not confirmed yet.
///
/// The mode changes what the coordinates in a report mean without changing its shape, and the host
/// goes on reporting the old way until it reads the switch. Reports already queued on the tty, or
/// sent while the escape was on its way, still carry the old coordinates when they arrive, and
/// reading them the new way would put a click on the wrong cell. So the decoder does not change when
/// the escape is written. A query of the mode follows every switch, and the host answers only after
/// acting on it: reports before the answer are read the old way, reports after it the new way.
///
/// Every answer says what the host reports from that point on, so each one is applied, whichever
/// query it answers. The count of answers still owed only decides how long to wait. Time never
/// stands in for an answer: one that went missing leaves no point in the input where the
/// coordinates change, so pointer reports are dropped until the host answers a fresh query.
#[derive(Default)]
struct PixelSwitch {
    /// This reader has queried the mode, so answers are its own rather than a startup probe's.
    asked: bool,
    /// Answers still owed. A retry resets this to one: a fresh answer settles everything before it.
    owed: usize,
    /// The encoding last asked for, while an answer is owed. `true` is pixels.
    last_asked: Option<bool>,
    /// When to stop waiting for an owed answer and ask again.
    deadline: Option<Instant>,
    /// An answer is overdue, so the reports arriving could be in either encoding.
    unsure: bool,
}

impl PixelSwitch {
    /// What the host will be sending once every switch written so far has taken effect.
    fn requested(&self) -> bool {
        self.last_asked.unwrap_or_else(pixel_mouse::reports_pixels)
    }

    fn request(&mut self, pixels: bool) {
        self.asked = true;
        self.owed += 1;
        self.last_asked = Some(pixels);
        self.deadline
            .get_or_insert_with(|| Instant::now() + PIXEL_SWITCH_TIMEOUT);
    }

    /// The host answered: whether reports from here on carry pixels, or `None` for an answer
    /// nothing here asked for, such as a late reply to a startup probe.
    fn confirm(&mut self, setting: u16) -> Option<bool> {
        if !self.asked {
            return None;
        }
        // An answer also says what every report after it carries, which ends any doubt an overdue
        // one raised.
        self.unsure = false;
        self.owed = self.owed.saturating_sub(1);
        if self.owed == 0 {
            self.last_asked = None;
            self.deadline = None;
        } else {
            self.deadline = Some(Instant::now() + PIXEL_SWITCH_TIMEOUT);
        }
        // The host's word decides rather than the request, so one that refused the mode stays read
        // as cells. 1 and 3 are set and permanently set.
        Some(matches!(setting, 1 | 3))
    }

    /// An overdue answer may have been lost, so ask again; until some answer arrives, pointer
    /// reports could be in either encoding.
    fn recheck(&mut self, now: Instant, out: &mut impl Write) {
        if self.deadline.is_none_or(|deadline| now < deadline) {
            return;
        }
        self.unsure = true;
        self.deadline = Some(now + PIXEL_SWITCH_TIMEOUT);
        if out
            .write_all(PIXEL_MODE_QUERY)
            .and_then(|()| out.flush())
            .is_ok()
        {
            // The answers owed before are presumed lost. Any that do still arrive are applied too.
            self.owed = 1;
        }
    }
}

/// Read what `poll` reported ready, without ever blocking.
///
/// A read is the usual way the app finds out it has lost the terminal: it
/// raises `SIGTTIN`, and the process stops until the job is foregrounded. The
/// read is then restarted, but the shell has typically consumed the bytes that
/// were waiting in the meantime, and a blocking read would sit there until the
/// next keypress before the runner could take the terminal back.
/// Nonblocking input lets the loop return to the pending job-control request.
fn read_terminal_bytes(
    terminal: &mut impl Read,
    input: &mut FullscreenInput,
    events: &mpsc::Sender<RunnerEvent>,
) -> io::Result<bool> {
    let mut bytes = [0; 1024];
    loop {
        match terminal.read(&mut bytes) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "terminal input reached end-of-file",
                ));
            }
            Ok(read) => return Ok(input.push(&bytes[..read], events)),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(true),
            Err(err) => return Err(err),
        }
    }
}

struct ActiveColorQuery {
    deadline: Option<Instant>,
    previous: Option<HostTerminalColors>,
    refresh_pending: bool,
}

fn queue_color_refresh(query: &mut Option<ActiveColorQuery>, previous: Option<HostTerminalColors>) {
    match query {
        Some(active) if active.deadline.is_some() => active.refresh_pending = true,
        Some(active) => active.previous = previous,
        None => {
            *query = Some(ActiveColorQuery {
                deadline: None,
                previous,
                refresh_pending: false,
            });
        }
    }
}

fn start_color_query_if_ready(
    terminal: &mut impl Write,
    input: &mut FullscreenInput,
    query: &mut Option<ActiveColorQuery>,
    input_is_quiet: bool,
) -> io::Result<()> {
    let Some(active) = query.as_mut() else {
        return Ok(());
    };
    if active.deadline.is_some() || !input_is_quiet || !input.decoder.at_input_boundary() {
        return Ok(());
    }
    terminal.write_all(&build_live_color_query_batch())?;
    terminal.flush()?;
    input.colors.start_query();
    active.deadline = Some(Instant::now() + HOST_COLOR_QUERY_TIMEOUT);
    Ok(())
}

fn finish_color_query_if_ready(
    events: &mpsc::Sender<RunnerEvent>,
    input: &mut FullscreenInput,
    query: &mut Option<ActiveColorQuery>,
) -> bool {
    let Some(active) = query.as_ref() else {
        return false;
    };
    let Some(deadline) = active.deadline else {
        return false;
    };
    if !input.colors.query_complete() && Instant::now() < deadline {
        return false;
    }
    let Some(active) = query.take() else {
        return false;
    };
    if let Some(colors) = input.colors.finish_query(active.previous.as_ref()) {
        let _ = events.send(RunnerEvent::Host(HostEvent::Palette(colors)));
    }
    if active.refresh_pending {
        let _ = events.send(RunnerEvent::HostTerminalColorRefreshRequested);
    }
    true
}

fn next_poll_timeout(
    settle_at: Option<Instant>,
    query: Option<&ActiveColorQuery>,
    other: [Option<Instant>; 2],
) -> Duration {
    let now = Instant::now();
    [settle_at, query.and_then(|query| query.deadline)]
        .into_iter()
        .chain(other)
        .flatten()
        .map(|deadline| deadline.saturating_duration_since(now))
        .fold(INPUT_POLL_INTERVAL, Duration::min)
}

/// The host size as last seen.
///
/// The kernel signals the terminal's foreground process group with `SIGWINCH` on every
/// resize, and [`ResizeSignal`] turns that into a readable pipe the reader polls alongside its
/// input, so a resize is seen as soon as it happens. The size is also asked for on a cadence of its
/// own, in case the signal could not be watched or was taken by another handler. Asking after every
/// read instead would cost a system call per pointer report.
struct WindowSizeWatch {
    last: Option<WindowSize>,
    next_check: Instant,
    signal: Option<ResizeSignal>,
}

impl WindowSizeWatch {
    fn new(terminal: &impl AsRawFd) -> Self {
        Self::with_signal(terminal, ResizeSignal::register().ok())
    }

    fn with_signal(terminal: &impl AsRawFd, signal: Option<ResizeSignal>) -> Self {
        Self {
            last: window_size(terminal).ok(),
            next_check: Instant::now() + SIZE_CHECK_INTERVAL,
            signal,
        }
    }

    /// The pipe that becomes readable when the host is resized, if the signal is watched.
    fn signal_fd(&self) -> Option<RawFd> {
        self.signal.as_ref().map(|signal| signal.reader.as_raw_fd())
    }

    /// Check the size straight away after a `SIGWINCH`. False when the runner is gone.
    fn on_signal(
        &mut self,
        terminal: &impl AsRawFd,
        events: &mpsc::Sender<RunnerEvent>,
        input: &mut FullscreenInput,
    ) -> bool {
        if let Some(signal) = &mut self.signal
            && signal.drain().is_err()
        {
            // A pipe that cannot be read would stay ready and spin the reader. The cadence check
            // still sees every resize, only later.
            self.signal = None;
        }
        self.check(terminal, events, input)
    }

    /// Check the size if the cadence is due. False when the runner is gone.
    fn refresh(
        &mut self,
        terminal: &impl AsRawFd,
        events: &mpsc::Sender<RunnerEvent>,
        input: &mut FullscreenInput,
    ) -> bool {
        if Instant::now() < self.next_check {
            return true;
        }
        self.check(terminal, events, input)
    }

    /// Send a resize if the host size changed since the last check. False when the runner is gone.
    fn check(
        &mut self,
        terminal: &impl AsRawFd,
        events: &mpsc::Sender<RunnerEvent>,
        input: &mut FullscreenInput,
    ) -> bool {
        self.next_check = Instant::now() + SIZE_CHECK_INTERVAL;
        let Ok(size) = window_size(terminal) else {
            return true;
        };
        if self.last == Some(size) {
            return true;
        }
        let (columns, rows, width, height) = (size.columns, size.rows, size.width, size.height);
        self.last = Some(size);
        pixel_mouse::note_window_size(columns, rows, Some(width), Some(height));
        input.ask_cell_size(&mut QueryWriter::default());
        input.sync_pixel_mouse(&mut QueryWriter::default());
        events
            .send(RunnerEvent::Host(HostEvent::Resize(HostSize::new(
                columns, rows,
            ))))
            .is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::event::KeyEvent;
    use crate::core::event::{KeyCode, KeyEventKind, KeyLocks, KeyMods, ModifierKey, MouseButton};
    use crate::host::HostPointer;
    #[cfg(target_os = "linux")]
    use web_time::Instant;

    fn parsed_event(bytes: &[u8]) -> Option<HostEvent> {
        let mut decoder = Decoder::default();
        bytes.iter().find_map(|&byte| match decoder.advance(byte)? {
            Report::Host(event) => Some(event),
            _ => None,
        })
    }

    /// The key as an app is told of it.
    #[cfg(all(target_os = "linux", feature = "terminal"))]
    fn key_name(key: KeyEvent) -> String {
        format!("{:?}", key.code)
    }

    #[test]
    fn exact_dark_and_light_theme_reports_carry_the_scheme() {
        use crate::style::ColorScheme;
        assert_eq!(
            parsed_event(b"\x1b[?997;1n"),
            Some(HostEvent::ColorScheme(ColorScheme::Dark))
        );
        assert_eq!(
            parsed_event(b"\x1b[?997;2n"),
            Some(HostEvent::ColorScheme(ColorScheme::Light))
        );
    }

    #[test]
    fn host_drag_and_drop_codes_become_events_in_input_order() {
        let stream = b"a\x1b]72;t=m:x=1:y=2:o=1;text/plain\x1b\\b\x1b]72;t=m:x=-1:y=-1\x07";
        for split in 0..stream.len() {
            let (events, receiver) = mpsc::channel();
            let mut input = FullscreenInput::default();
            assert!(input.push(&stream[..split], &events));
            assert!(input.push(&stream[split..], &events));
            assert!(input.settle(&events));
            drop(events);
            let received: Vec<_> = receiver
                .into_iter()
                .map(|event| match event {
                    RunnerEvent::Host(HostEvent::Key(KeyEvent { code, .. })) => {
                        format!("{code:?}")
                    }
                    RunnerEvent::Host(HostEvent::DragAndDrop(tagged)) => match tagged.event {
                        crate::dnd::TerminalEvent::DragOver { .. } => "over".into(),
                        crate::dnd::TerminalEvent::DragLeave => "leave".into(),
                        other => format!("{other:?}"),
                    },
                    other => format!("{other:?}"),
                })
                .collect();
            assert_eq!(
                received,
                ["Char('a')", "over", "Char('b')", "leave"],
                "split at {split}"
            );
        }
    }

    #[test]
    fn theme_report_wakes_runner_with_the_reported_scheme() {
        let (events, receiver) = mpsc::channel();

        let mut input = FullscreenInput::default();
        assert!(input.push(b"\x1b[?997;1n", &events));
        // The runner records the scheme and still re-probes the palette for it.
        assert_eq!(
            receiver.recv().unwrap(),
            RunnerEvent::Host(HostEvent::ColorScheme(crate::style::ColorScheme::Dark))
        );
    }

    #[test]
    fn palette_query_keeps_the_persistent_parser_across_split_input() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();

        assert!(input.push(b"\x1b[200~abc \x1b]4;1;rgb:1111/", &events));
        input.colors.start_query();
        assert!(input.push(b"1111/1111\x1b\\ def \xf0\x9f\x99\x82\x1b[201~", &events));

        let RunnerEvent::Host(HostEvent::Paste(text)) = receiver.recv().unwrap() else {
            panic!("the split bracketed paste should remain one input event");
        };
        assert_eq!(text, "abc \x1b]4;1;rgb:1111/1111/1111\x1b\\ def 🙂");
        let previous = HostTerminalColors {
            ansi: std::array::from_fn(|index| crate::style::Color::Rgb(index as u8, 1, 2)),
            fg: crate::style::Color::Rgb(230, 230, 230),
            bg: crate::style::Color::Rgb(20, 20, 20),
            ansi_reported: HostTerminalColors::ALL_ANSI_REPORTED,
            cursor: None,
        };
        let colors = input.colors.finish_query(Some(&previous)).unwrap();
        assert_eq!(
            colors.ansi[1], previous.ansi[1],
            "an OSC 4-looking string inside paste content is not a palette response"
        );
    }

    fn mouse_kind(event: RunnerEvent) -> (HostPointerKind, u16) {
        match event {
            RunnerEvent::Host(HostEvent::Pointer(mouse)) => (mouse.kind, mouse.column),
            other => panic!("expected a mouse event, got {other:?}"),
        }
    }

    #[test]
    fn a_read_of_motion_sends_only_its_newest_position() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();

        assert!(input.push(b"\x1b[<35;10;5M\x1b[<35;11;5M\x1b[<35;12;5M", &events));

        assert_eq!(
            mouse_kind(receiver.try_recv().unwrap()),
            (HostPointerKind::Moved, 11),
            "the newest position, not the first one of the read"
        );
        assert!(receiver.try_recv().is_err());
        assert!(
            input.pending_motion.is_none(),
            "nothing is held past its read"
        );
    }

    #[test]
    fn every_read_sends_its_motion_at_once() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();

        for column in [10, 11, 12] {
            assert!(input.push(format!("\x1b[<35;{column};5M").as_bytes(), &events));
            assert_eq!(
                mouse_kind(receiver.try_recv().unwrap()),
                (HostPointerKind::Moved, column - 1),
                "coalescing never makes a position wait for a later read"
            );
        }
    }

    #[test]
    fn a_press_sends_the_motion_before_it_first() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();

        assert!(input.push(
            b"\x1b[<35;10;5M\x1b[<35;20;5M\x1b[<0;20;5M\x1b[<35;30;5M",
            &events
        ));

        assert_eq!(
            mouse_kind(receiver.try_recv().unwrap()),
            (HostPointerKind::Moved, 19),
            "the runner learns where the pointer went before it learns of the press"
        );
        assert_eq!(
            mouse_kind(receiver.try_recv().unwrap()).0,
            HostPointerKind::Down(MouseButton::Left)
        );
        assert_eq!(
            mouse_kind(receiver.try_recv().unwrap()),
            (HostPointerKind::Moved, 29)
        );
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn drags_are_never_merged() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();

        assert!(input.push(b"\x1b[<32;10;5M\x1b[<32;11;5M\x1b[<32;12;5M", &events));

        assert_eq!(receiver.try_iter().count(), 3);
    }

    #[test]
    fn persistent_parser_keeps_a_split_utf8_character() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();

        assert!(input.push(&[0xc3], &events));
        assert!(receiver.try_recv().is_err());
        input.colors.start_query();
        assert!(input.push(&[0xa9], &events));

        std::assert_matches!(
            receiver.recv().unwrap(),
            RunnerEvent::Host(HostEvent::Key(event))
                if event.code == (KeyCode::Char('é')));
    }

    #[test]
    fn pending_palette_query_waits_for_a_split_ss3_key() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();
        let mut query = Some(ActiveColorQuery {
            deadline: None,
            previous: None,
            refresh_pending: false,
        });
        let mut output = Vec::new();

        assert!(input.push(b"\x1bO", &events));
        start_color_query_if_ready(&mut output, &mut input, &mut query, true).unwrap();
        assert!(output.is_empty());
        assert!(query.as_ref().unwrap().deadline.is_none());

        assert!(input.push(b"P", &events));
        std::assert_matches!(
            receiver.recv().unwrap(),
            RunnerEvent::Host(HostEvent::Key(event))
                if event.code == (KeyCode::F(1)));
        start_color_query_if_ready(&mut output, &mut input, &mut query, true).unwrap();
        assert_eq!(output, build_live_color_query_batch());
        assert!(query.as_ref().unwrap().deadline.is_some());
    }

    #[test]
    fn refresh_during_active_query_rearms_after_applying_completed_colors() {
        let previous = HostTerminalColors {
            ansi: std::array::from_fn(|index| crate::style::Color::Rgb(index as u8, 1, 2)),
            fg: crate::style::Color::Rgb(230, 230, 230),
            bg: crate::style::Color::Rgb(20, 20, 20),
            ansi_reported: HostTerminalColors::ALL_ANSI_REPORTED,
            cursor: None,
        };
        let newer_baseline = HostTerminalColors {
            ansi: std::array::from_fn(|index| crate::style::Color::Rgb(index as u8, 3, 4)),
            fg: crate::style::Color::Rgb(240, 240, 240),
            bg: crate::style::Color::Rgb(10, 10, 10),
            ansi_reported: HostTerminalColors::ALL_ANSI_REPORTED,
            cursor: None,
        };
        let mut input = FullscreenInput::default();
        input.colors.start_query();
        let mut query = Some(ActiveColorQuery {
            deadline: Some(std::time::Instant::now() - Duration::from_millis(1)),
            previous: Some(previous),
            refresh_pending: false,
        });

        queue_color_refresh(&mut query, Some(newer_baseline));
        assert!(query.as_ref().unwrap().refresh_pending);

        let (events, receiver) = mpsc::channel();
        assert!(finish_color_query_if_ready(&events, &mut input, &mut query));
        assert_eq!(
            receiver.recv().unwrap(),
            RunnerEvent::Host(HostEvent::Palette(previous))
        );
        assert_eq!(
            receiver.recv().unwrap(),
            RunnerEvent::HostTerminalColorRefreshRequested
        );
        assert!(query.is_none());
    }

    #[test]
    fn maps_ordinary_events_without_casting_flags() {
        let Some(HostEvent::Key(mapped)) = parsed_event(b"\x1b[24;256:2~") else {
            panic!("key should map to input");
        };
        assert_eq!(mapped.code, (KeyCode::F(12)));
        assert_eq!(mapped.kind, KeyEventKind::Repeat);
        assert_eq!(
            mapped.mods,
            KeyMods {
                ctrl: true,
                alt: true,
                shift: true,
                super_key: true,
                hyper: true,
                meta: true,
            }
        );
        assert_eq!(
            mapped.locks,
            KeyLocks {
                caps_lock: true,
                num_lock: true,
            }
        );

        std::assert_matches!(
            parsed_event(b"\x1b[<38;8;10M"),
            Some(HostEvent::Pointer(HostPointer {
                kind: HostPointerKind::Drag(MouseButton::Right),
                column: 7,
                row: 9,
                sub_cell: None,
                text_hit: None,
                outside: false,
                modifiers: KeyMods::SHIFT,
            }))
        );
        assert_eq!(parsed_event(b"\x1b[I"), Some(HostEvent::Focus(true)));
        assert_eq!(parsed_event(b"\x1b[O"), Some(HostEvent::Focus(false)));
        assert_eq!(
            parsed_event(b"\x1b[200~hello\x1b[201~"),
            Some(HostEvent::Paste("hello".into()))
        );
    }

    #[test]
    fn malformed_shift_releases_map_back_to_shift() {
        let Some(HostEvent::Key(capslock_coded)) = parsed_event(b"\x1b[57358;130:3u") else {
            panic!("CapsLock-coded Shift release should map to input");
        };
        assert_eq!(
            capslock_coded.code,
            KeyCode::Modifier(ModifierKey::LeftShift)
        );
        assert_eq!(capslock_coded.kind, KeyEventKind::Release);

        let Some(HostEvent::Key(mapped)) = parsed_event(b"\x1b[57441:0;2:3u") else {
            panic!("Shift release should map to input");
        };

        assert_eq!(mapped.code, KeyCode::Modifier(ModifierKey::LeftShift));
        assert_eq!(mapped.kind, KeyEventKind::Release);
    }

    #[test]
    fn unrelated_protocol_responses_are_not_exposed_as_input() {
        assert_eq!(parsed_event(b"\x1b[?996n\x1b]0;ignored\x07"), None);
    }

    #[test]
    fn fullscreen_input_decodes_legacy_alt_shortcuts_before_typing_and_mouse() {
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();

        assert!(input.push(b"\x1bXa\x1b_b\x1b^\x1b[<0;7;9M", &events));
        assert!(input.decoder.at_input_boundary());
        assert!(input.settle(&events));
        drop(events);

        let received: Vec<_> = receiver.into_iter().collect();
        assert_eq!(received.len(), 6, "{received:?}");
        let alt_shift = KeyMods {
            alt: true,
            shift: true,
            ..KeyMods::NONE
        };
        std::assert_matches!(
            &received[0],
            RunnerEvent::Host(HostEvent::Key(k)) if k.code == KeyCode::Char('X') && k.mods == alt_shift
        );
        std::assert_matches!(
            &received[1],
            RunnerEvent::Host(HostEvent::Key(k)) if k.code == KeyCode::Char('a') && k.mods == KeyMods::NONE
        );
        std::assert_matches!(
            &received[2],
            RunnerEvent::Host(HostEvent::Key(k)) if k.code == KeyCode::Char('_') && k.mods == KeyMods::ALT
        );
        std::assert_matches!(
            &received[3],
            RunnerEvent::Host(HostEvent::Key(k)) if k.code == KeyCode::Char('b') && k.mods == KeyMods::NONE
        );
        std::assert_matches!(
            &received[4],
            RunnerEvent::Host(HostEvent::Key(k)) if k.code == KeyCode::Char('^') && k.mods == KeyMods::ALT
        );
        std::assert_matches!(
            &received[5],
            RunnerEvent::Host(HostEvent::Pointer(HostPointer {
                kind: HostPointerKind::Down(MouseButton::Left),
                column: 6,
                row: 8,
                ..
            }))
        );
    }

    #[test]
    fn sending_a_command_wakes_the_terminal_poll() {
        let (terminal_reader, _terminal_writer) = UnixStream::pair().unwrap();
        let (mut wake_reader, wake_writer) = wake_pipe().unwrap();
        let (events, receiver) = mpsc::channel();
        let sender = EventSender {
            events,
            wake: Arc::new(wake_writer),
        };
        sender.send(RunnerEvent::Command).unwrap();
        assert_eq!(
            poll_terminal_input(&terminal_reader, &wake_reader, None, INPUT_POLL_INTERVAL).unwrap(),
            InputReady {
                terminal: false,
                wake: true,
                resized: false,
            }
        );
        drain_wake(&mut wake_reader).unwrap();
        assert_eq!(receiver.try_recv().unwrap(), RunnerEvent::Command);
        assert_eq!(
            poll_terminal_input(&terminal_reader, &wake_reader, None, Duration::ZERO).unwrap(),
            InputReady::default()
        );
    }

    #[test]
    fn control_requests_cannot_keep_a_ready_key_out_of_the_queue() {
        use crate::backend::terminal_handoff::input_handoff_slot;
        use std::os::fd::OwnedFd;

        let (reader, mut writer) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let input = UnixInputCoordinator::with_terminal(
            File::from(OwnedFd::from(reader)),
            input_handoff_slot(),
            &[],
        )
        .unwrap();
        let sender = input.sender();
        writer.write_all(b"a").unwrap();
        sender.send(RunnerEvent::Control).unwrap();
        assert_eq!(
            input.read(Duration::ZERO).unwrap(),
            Some(RunnerEvent::Control)
        );
        sender.send(RunnerEvent::Control).unwrap();
        std::assert_matches!(
            input.read(Duration::ZERO).unwrap(),
            Some(RunnerEvent::Host(HostEvent::Key(key))) if key.code == KeyCode::Char('a')
        );
        assert_eq!(
            input.read(Duration::ZERO).unwrap(),
            Some(RunnerEvent::Control)
        );
    }

    /// A resize is reported when `SIGWINCH` arrives, not when the cadence check next comes due.
    #[test]
    #[cfg(target_os = "linux")]
    fn sigwinch_reports_a_resize_before_the_size_check_is_due() {
        use crate::backend::host_input::pty_test::open_pty;

        let (master, terminal) = open_pty();
        let (_wake_writer, wake_reader) = wake_pipe().unwrap();
        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput::default();
        let mut size = WindowSizeWatch::new(&terminal);
        assert!(size.signal_fd().is_some(), "SIGWINCH should be watched");

        let resized = libc::winsize {
            ws_row: 25,
            ws_col: 83,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: one valid descriptor and a `winsize` that outlives the call.
        assert_eq!(
            unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &resized) },
            0,
            "TIOCSWINSZ failed"
        );
        // The pty is no one's controlling terminal, so the kernel signals no one; raise it here.
        // The cadence check is not due yet, so only the signal can report this resize now.
        assert!(size.refresh(&terminal, &events, &mut input));
        assert!(receiver.try_recv().is_err());
        signal_hook::low_level::raise(signal_hook::consts::SIGWINCH).unwrap();

        let ready = poll_terminal_input(
            &terminal,
            &wake_reader,
            size.signal_fd(),
            INPUT_POLL_INTERVAL,
        )
        .unwrap();
        assert!(ready.resized, "{ready:?}");
        assert!(size.on_signal(&terminal, &events, &mut input));
        std::assert_matches!(
            receiver.try_recv(),
            Ok(RunnerEvent::Host(HostEvent::Resize(HostSize {
                columns: 83,
                rows: 25,
                ..
            })))
        );
        // Drained: the next poll waits for the next signal.
        assert!(
            !poll_terminal_input(&terminal, &wake_reader, size.signal_fd(), Duration::ZERO)
                .unwrap()
                .resized
        );
    }

    #[test]
    fn simultaneous_wake_and_tty_readiness_defers_probe_until_input_completes() {
        let (mut terminal_reader, mut terminal_writer) = UnixStream::pair().unwrap();
        let (mut wake_reader, wake_writer) = wake_pipe().unwrap();
        let (events, receiver) = mpsc::channel();
        let sender = EventSender {
            events: events.clone(),
            wake: Arc::new(wake_writer),
        };
        let mut query = None;
        queue_color_refresh(&mut query, None);
        terminal_writer.write_all(b"\x1bO").unwrap();
        sender.send(RunnerEvent::Command).unwrap();
        assert_eq!(
            poll_terminal_input(&terminal_reader, &wake_reader, None, Duration::ZERO).unwrap(),
            InputReady {
                terminal: true,
                wake: true,
                resized: false,
            }
        );
        drain_wake(&mut wake_reader).unwrap();

        assert_eq!(receiver.try_recv().unwrap(), RunnerEvent::Command);
        let mut input = FullscreenInput::default();
        assert_eq!(
            poll_terminal_input(&terminal_reader, &wake_reader, None, Duration::ZERO).unwrap(),
            InputReady {
                terminal: true,
                wake: false,
                resized: false,
            }
        );
        assert!(read_terminal_bytes(&mut terminal_reader, &mut input, &events).unwrap());
        assert!(receiver.try_recv().is_err());

        let mut output = Vec::new();
        start_color_query_if_ready(&mut output, &mut input, &mut query, false).unwrap();
        assert!(input.settle(&events));
        start_color_query_if_ready(&mut output, &mut input, &mut query, true).unwrap();
        assert!(output.is_empty());

        terminal_writer.write_all(b"P").unwrap();
        assert!(
            poll_terminal_input(&terminal_reader, &wake_reader, None, Duration::ZERO)
                .unwrap()
                .terminal
        );
        assert!(read_terminal_bytes(&mut terminal_reader, &mut input, &events).unwrap());
        std::assert_matches!(
            receiver.recv().unwrap(),
            RunnerEvent::Host(HostEvent::Key(event))
                if event.code == (KeyCode::F(1)));
        assert!(input.settle(&events));
        start_color_query_if_ready(&mut output, &mut input, &mut query, true).unwrap();
        assert_eq!(output, build_live_color_query_batch());
    }

    #[test]
    #[cfg(panic = "unwind")]
    fn reader_panic_is_reported_as_input_error() {
        let (events, receiver) = mpsc::channel();

        contain_reader_panic(&events, || panic!("contained reader panic"));

        std::assert_matches!(
            receiver.recv().unwrap(),
            RunnerEvent::InputError(message) if message.contains("contained reader panic"));
    }

    #[test]
    fn the_hosts_answer_about_pixel_reports_is_found_across_reads() {
        let mut decoder = Decoder::default();
        let mut find = |bytes: &[u8]| {
            bytes
                .iter()
                .enumerate()
                .find_map(|(index, &byte)| match decoder.advance(byte)? {
                    Report::PixelMode(setting) => Some((index + 1, setting)),
                    _ => None,
                })
        };
        assert_eq!(
            find(b"\x1b[<35;4;2M\x1b[?1016;1$y\x1b[<35;40;20M"),
            Some((21, 1))
        );

        // Split anywhere, the answer still ends where its last byte arrives.
        assert_eq!(find(b"x\x1b[?10"), None);
        assert_eq!(find(b"16;"), None);
        assert_eq!(find(b"2$y\x1b[A"), Some((3, 2)));

        // Another mode's answer, or a broken one, is not it - but can be followed straight by it.
        assert_eq!(find(b"\x1b[?2026;2$y"), None);
        assert_eq!(find(b"\x1b[?1016;$y"), None);
        assert_eq!(find(b"\x1b[?1016;\x1b[?1016;4$y"), Some((19, 4)));
    }

    /// Input kept during a start that then fails belongs to nobody. Here the first start is refused
    /// for a terminal that draws UTF-8 as one cell per byte, with a key already kept, and the next
    /// start must not hand that key to its reader.
    #[test]
    #[cfg(all(target_os = "linux", feature = "terminal"))]
    fn input_kept_by_a_failed_start_is_not_the_next_runs() {
        use std::sync::atomic::AtomicBool;

        use crate::app::context::SurfaceMode;
        use crate::backend::TerminalGuard;
        use crate::backend::host_input::pty_test::{child_report, run_on_pty};
        use crate::backend::terminal_handoff::input_handoff_slot;

        let name = "input_kept_by_a_failed_start_is_not_the_next_runs";
        if let Some(report) = child_report() {
            report.line("ready", 1);
            // As if typed while an earlier query read the terminal.
            crate::style::startup_input::keep(b"s");
            let refused = TerminalGuard::enter(
                SurfaceMode::Fullscreen,
                true,
                true,
                false,
                &AtomicBool::new(false),
                None,
            );
            report.line("refused", refused.is_err());
            drop(refused);
            let (_terminal, guard, _) = TerminalGuard::enter(
                SurfaceMode::Fullscreen,
                true,
                false,
                false,
                &AtomicBool::new(false),
                None,
            )
            .expect("enter");
            let coordinator = UnixInputCoordinator::start(input_handoff_slot()).expect("start");
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(5) {
                if let Some(RunnerEvent::Host(HostEvent::Key(key))) =
                    coordinator.read(Duration::from_millis(100)).unwrap()
                {
                    report.line("first_key", key_name(key));
                    break;
                }
            }
            drop(coordinator);
            drop(guard);
            report.line("done", 1);
            return;
        }

        let module = module_path!();
        let module = module.split_once("::").map_or(module, |(_, rest)| rest);
        let report = run_on_pty(&format!("{module}::{name}"), |master| {
            let mut terminal = File::from(master);
            let mut output = Vec::new();
            // The first start's probe: the sample took two cells, so the host is not UTF-8.
            read_child_until(&mut terminal, &mut output, b"\x1b[c");
            terminal
                .write_all(b"\x1b[1;1R\x1b[1;3R\x1b[1;3R\x1b[?62;22c")
                .unwrap();
            // The second start enters; only then is the new key typed.
            read_child_until(&mut terminal, &mut output, b"\x1b[?1016l");
            terminal.write_all(b"n").unwrap();
            terminal
        });
        assert_eq!(
            report.get("refused").map(String::as_str),
            Some("true"),
            "{report:?}"
        );
        assert_eq!(
            report.get("first_key").map(String::as_str),
            Some("Char('n')"),
            "{report:?}"
        );
    }

    #[cfg(all(target_os = "linux", feature = "terminal"))]
    use crate::backend::host_input::pty_test::read_child_until;

    /// A run cannot know what the host was left in, by a teardown that failed or an app this one
    /// runs inside, nor inherit what an earlier run in the process learned. So entering turns pixel
    /// reporting off at the host and forgets the rest, and the first click is read as cells.
    #[test]
    #[cfg(all(target_os = "linux", feature = "terminal"))]
    fn entering_puts_the_host_back_to_reporting_cells() {
        use std::sync::atomic::AtomicBool;

        use crate::app::context::SurfaceMode;
        use crate::backend::TerminalGuard;
        use crate::backend::host_input::pty_test::{child_report, run_on_pty};
        use crate::backend::terminal_handoff::input_handoff_slot;

        let name = "entering_puts_the_host_back_to_reporting_cells";
        if let Some(report) = child_report() {
            // What an earlier run that had pixels on, wanted, would leave behind.
            pixel_mouse::note_host_support(true);
            pixel_mouse::note_window_size(80, 24, Some(800), Some(480));
            pixel_mouse::note_mode_enabled(true);
            pixel_mouse::note_wanted(true);
            let (_terminal, guard, _) = TerminalGuard::enter(
                SurfaceMode::Fullscreen,
                true,
                false,
                false,
                &AtomicBool::new(false),
                None,
            )
            .expect("enter");
            let coordinator = UnixInputCoordinator::start(input_handoff_slot()).expect("start");
            report.line("ready", 1);
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(10) {
                let read = match coordinator.read(Duration::from_millis(100)).unwrap() {
                    Some(RunnerEvent::Host(HostEvent::Pointer(mouse)))
                        if mouse.sub_cell.is_none() =>
                    {
                        format!("cells {},{}", mouse.column, mouse.row)
                    }
                    Some(RunnerEvent::Host(HostEvent::Pointer(mouse))) => {
                        format!("pixels {},{}", mouse.column, mouse.row)
                    }
                    _ => continue,
                };
                report.line("report", read);
                break;
            }
            drop(coordinator);
            drop(guard);
            report.line("done", 1);
            return;
        }

        let module = module_path!();
        let module = module.split_once("::").map_or(module, |(_, rest)| rest);
        let report = run_on_pty(&format!("{module}::{name}"), |master| {
            let mut terminal = File::from(master);
            let mut output = Vec::new();
            // Nothing wants pixels yet, so the only `1016l` before a click is the enter plan's.
            read_child_until(&mut terminal, &mut output, b"\x1b[?1016l");
            terminal.write_all(b"\x1b[<0;11;6M").unwrap();
            terminal
        });
        assert_eq!(
            report.get("done").map(String::as_str),
            Some("1"),
            "{report:?}"
        );
        assert_eq!(
            report.get("report").map(String::as_str),
            Some("cells 10,5"),
            "{report:?}"
        );
    }

    /// Startup reads the terminal for the host's replies before the input reader owns it. A key
    /// and a click made meanwhile land in those reads, and must still reach the app, in order,
    /// rather than be thrown away with the replies. Here the host answers none of the questions, so
    /// every startup read runs to its deadline with the input already queued.
    ///
    /// The input is typed as it would be ahead of a real launch: at a shell, while the terminal is
    /// still reading lines. And the app asks for the host's colors before entering, as the docs
    /// suggest, so that query is the read that finds the input.
    #[test]
    #[cfg(all(target_os = "linux", feature = "terminal"))]
    fn input_made_during_startup_reaches_the_app() {
        use std::sync::atomic::AtomicBool;

        use crate::app::context::SurfaceMode;
        use crate::backend::TerminalGuard;
        use crate::backend::host_input::pty_test::{child_report, run_on_pty};
        use crate::backend::terminal_handoff::input_handoff_slot;

        let name = "input_made_during_startup_reaches_the_app";
        if let Some(report) = child_report() {
            report.line("ready", 1);
            std::thread::sleep(Duration::from_millis(300));
            let _ = crate::style::query_host_colors();
            let (_terminal, guard, _) = TerminalGuard::enter(
                SurfaceMode::Fullscreen,
                true,
                false,
                false,
                &AtomicBool::new(false),
                None,
            )
            .expect("enter");
            let coordinator = UnixInputCoordinator::start(input_handoff_slot()).expect("start");
            let started = Instant::now();
            let mut seen = Vec::new();
            while seen.len() < 2 && started.elapsed() < Duration::from_secs(5) {
                match coordinator.read(Duration::from_millis(100)).unwrap() {
                    Some(RunnerEvent::Host(HostEvent::Key(key))) => {
                        seen.push(format!("key {}", key_name(key)));
                    }
                    Some(RunnerEvent::Host(HostEvent::Pointer(mouse))) => {
                        seen.push(format!("click {},{}", mouse.column, mouse.row));
                    }
                    _ => {}
                }
            }
            report.line("seen", seen.join(" / "));
            drop(coordinator);
            drop(guard);
            report.line("done", 1);
            return;
        }

        let module = module_path!();
        let module = module.split_once("::").map_or(module, |(_, rest)| rest);
        let report = run_on_pty(&format!("{module}::{name}"), |master| {
            let mut terminal = File::from(master);
            // Typed while the child has yet to start: it is queued for startup's first read.
            terminal.write_all(b"x\x1b[<0;11;6M").unwrap();
            let mut output = Vec::new();
            // Kept open until the child is reading; its probe is the first thing it writes.
            read_child_until(&mut terminal, &mut output, b"\x1b[6n");
            terminal
        });
        assert_eq!(
            report.get("done").map(String::as_str),
            Some("1"),
            "{report:?}"
        );
        assert_eq!(
            report.get("seen").map(String::as_str),
            Some("key Char('x') / click 10,5"),
            "{report:?}"
        );
    }

    /// A missing answer is never made up for by waiting: the switch asks again, and pointer
    /// reports stop being placed until an answer says what they carry.
    #[test]
    fn an_overdue_answer_is_asked_again_and_reports_wait_for_it() {
        let mut switch = PixelSwitch::default();
        assert_eq!(
            switch.confirm(1),
            None,
            "a startup probe's late reply is not ours"
        );
        switch.request(true);
        let deadline = switch.deadline.expect("a switch waits for its answer");

        let mut written = Vec::new();
        switch.recheck(deadline - Duration::from_millis(1), &mut written);
        assert!(written.is_empty() && !switch.unsure, "not overdue yet");

        switch.recheck(deadline, &mut written);
        assert_eq!(written, PIXEL_MODE_QUERY, "asked again");
        assert!(switch.unsure);
        assert!(switch.deadline.is_some_and(|next| next > deadline));

        let (events, receiver) = mpsc::channel();
        let mut input = FullscreenInput {
            pixel: switch,
            ..FullscreenInput::default()
        };
        assert!(input.push(b"\x1b[<0;11;6M\x1b[<0;11;6ma", &events));
        let received: Vec<_> = receiver.try_iter().collect();
        assert!(
            !received
                .iter()
                .any(|event| matches!(event, RunnerEvent::Host(HostEvent::Pointer(_)))),
            "a click whose cell is unknown is not delivered: {received:?}"
        );
        std::assert_matches!(
            received.as_slice(),
            [RunnerEvent::Host(HostEvent::Key(_))],
            "keys still are"
        );

        // The first answer was lost; the retry's answer settles everything, and nothing is owed.
        let mut switch = input.pixel;
        assert_eq!(switch.confirm(1), Some(true));
        assert!(!switch.unsure);
        assert_eq!(switch.owed, 0);
        assert_eq!(switch.deadline, None);
        written.clear();
        switch.recheck(deadline + PIXEL_SWITCH_TIMEOUT * 10, &mut written);
        assert!(written.is_empty(), "a settled switch never asks again");
    }

    /// Answers that were only late still arrive, after a retry was sent. Each says what the reports
    /// after it carry, so each is applied, and the bookkeeping settles all the same.
    #[test]
    fn late_answers_and_several_switches_still_settle() {
        let mut switch = PixelSwitch::default();
        switch.request(true);
        let deadline = switch.deadline.unwrap();
        switch.recheck(deadline, &mut Vec::new());
        assert_eq!(switch.confirm(1), Some(true), "the late original");
        assert_eq!(switch.deadline, None);
        assert_eq!(switch.confirm(1), Some(true), "the retry's, applied too");
        assert_eq!(switch.owed, 0);

        // Switches made back to back are each answered in turn, and the last says where it ends.
        switch.request(false);
        switch.request(true);
        assert!(
            switch.requested(),
            "the newest request is where the host is headed"
        );
        assert_eq!(switch.confirm(2), Some(false));
        assert!(switch.deadline.is_some(), "one answer is still owed");
        assert_eq!(switch.confirm(1), Some(true));
        assert_eq!((switch.owed, switch.deadline), (0, None));
    }

    /// The host keeps sending its old coordinates until it reads a switch of mode 1016, and a
    /// report already on its way still carries them. Played here by a real pty: the "host" sends
    /// one report the old way after the switch was written, then its answer, then one the new way.
    #[test]
    #[cfg(all(target_os = "linux", feature = "terminal"))]
    fn a_pixel_switch_takes_effect_where_the_host_confirms_it() {
        use crate::backend::host_input::pty_test::{child_report, run_on_pty};
        use crate::backend::terminal_handoff::input_handoff_slot;

        let name = "a_pixel_switch_takes_effect_where_the_host_confirms_it";
        if let Some(report) = child_report() {
            enable_raw_mode().expect("raw mode");
            pixel_mouse::note_host_support(true);
            // Cells of 10 by 20 pixels.
            pixel_mouse::note_window_size(80, 24, Some(800), Some(480));
            pixel_mouse::note_wanted(true);
            let coordinator = UnixInputCoordinator::start(input_handoff_slot()).expect("start");
            report.line("ready", 1);
            let started = Instant::now();
            let mut seen = 0;
            while seen < 4 && started.elapsed() < Duration::from_secs(10) {
                let read = match coordinator.read(Duration::from_millis(100)).unwrap() {
                    Some(RunnerEvent::Host(HostEvent::Pointer(mouse)))
                        if mouse.sub_cell.is_none() =>
                    {
                        format!("cells {},{}", mouse.column, mouse.row)
                    }
                    Some(RunnerEvent::Host(HostEvent::Pointer(
                        mouse @ HostPointer {
                            sub_cell: Some(sub_cell),
                            ..
                        },
                    ))) => format!(
                        "pixels {},{} +{},{}",
                        mouse.column, mouse.row, sub_cell.0, sub_cell.1
                    ),
                    _ => continue,
                };
                report.line(&format!("report{seen}"), read);
                seen += 1;
                if seen == 2 {
                    // The program that wanted pixels is gone.
                    pixel_mouse::note_wanted(false);
                    coordinator.sync_pixel_mouse();
                }
            }
            let _ = disable_raw_mode();
            report.line("done", 1);
            return;
        }

        let module = module_path!();
        let module = module.split_once("::").map_or(module, |(_, rest)| rest);
        let report = run_on_pty(&format!("{module}::{name}"), |master| {
            let mut terminal = File::from(master);
            let mut output = Vec::new();
            let mut wait_for = |terminal: &mut File, wanted: &[u8]| {
                read_child_until(terminal, &mut output, wanted);
            };
            // Cell (10, 5) is `11;6` on the wire; pixel (105, 45) is `106;46`, cell (10, 2).
            wait_for(&mut terminal, b"\x1b[?1016h\x1b[?1016$p");
            terminal.write_all(b"\x1b[<0;11;6M").unwrap();
            std::thread::sleep(Duration::from_millis(50));
            terminal
                .write_all(b"\x1b[?1016;1$y\x1b[<0;106;46M")
                .unwrap();
            // Dropping the mode asks for SGR again: a host that keeps one encoding falls back to
            // X10 on `1016l`, which cannot report past column 223.
            wait_for(&mut terminal, b"\x1b[?1016l\x1b[?1006h\x1b[?1016$p");
            terminal
                .write_all(b"\x1b[<0;106;46M\x1b[?1016;2$y\x1b[<0;11;6M")
                .unwrap();
            terminal
        });
        assert_eq!(
            report.get("done").map(String::as_str),
            Some("1"),
            "{report:?}"
        );
        let reports: Vec<_> = (0..4)
            .map(|index| report[&format!("report{index}")].as_str())
            .collect();
        assert_eq!(
            reports,
            [
                "cells 10,5",
                "pixels 10,2 +5,5",
                "pixels 10,2 +5,5",
                "cells 10,5"
            ],
            "each report is read as the host sent it"
        );
    }

    /// A font zoom on a host that pads its window changes the cells without the window size ever
    /// dividing, so the size asked at startup would go on dividing every pixel report: the pointer
    /// lands too far out, and the far corner of the screen never receives it. The reader asks the
    /// host again when its size changes, and the answer divides the reports after it.
    #[test]
    #[cfg(all(target_os = "linux", feature = "terminal"))]
    fn a_font_zoom_redivides_pixel_reports_from_the_hosts_answer() {
        use crate::backend::host_input::pty_test::{child_report, run_on_pty};
        use crate::backend::terminal_handoff::input_handoff_slot;

        let name = "a_font_zoom_redivides_pixel_reports_from_the_hosts_answer";
        if let Some(report) = child_report() {
            enable_raw_mode().expect("raw mode");
            pixel_mouse::note_host_support(true);
            // Cells of 10 by 20 pixels.
            pixel_mouse::note_window_size(80, 24, Some(800), Some(480));
            pixel_mouse::note_wanted(true);
            let coordinator = UnixInputCoordinator::start(input_handoff_slot()).expect("start");
            report.line("ready", 1);
            let started = Instant::now();
            let mut seen = 0;
            while seen < 3 && started.elapsed() < Duration::from_secs(10) {
                match coordinator.read(Duration::from_millis(100)).unwrap() {
                    Some(RunnerEvent::Host(HostEvent::Pointer(
                        mouse @ HostPointer {
                            sub_cell: Some(sub_cell),
                            ..
                        },
                    ))) => {
                        let read = format!(
                            "{},{} +{},{}",
                            mouse.column, mouse.row, sub_cell.0, sub_cell.1
                        );
                        report.line(&format!("report{seen}"), read);
                        seen += 1;
                    }
                    // The answer is the host's, not something typed.
                    Some(RunnerEvent::Host(HostEvent::Key(key))) => {
                        report.line("stray_key", format!("{key:?}"));
                    }
                    _ => {}
                }
            }
            let _ = disable_raw_mode();
            report.line("done", 1);
            return;
        }

        let module = module_path!();
        let module = module.split_once("::").map_or(module, |(_, rest)| rest);
        let report = run_on_pty(&format!("{module}::{name}"), |master| {
            let mut terminal = File::from(master);
            let mut output = Vec::new();
            let mut wait_for = |terminal: &mut File, wanted: &[u8]| {
                read_child_until(terminal, &mut output, wanted);
            };
            // Pixel (105, 45) is `106;46` on the wire.
            wait_for(&mut terminal, b"\x1b[?1016h\x1b[?1016$p");
            terminal
                .write_all(b"\x1b[?1016;1$y\x1b[<0;106;46M")
                .unwrap();
            // Zoomed to cells of 15 by 30, padded so that nothing divides.
            let size = libc::winsize {
                ws_row: 25,
                ws_col: 83,
                ws_xpixel: 1254,
                ws_ypixel: 766,
            };
            // SAFETY: one valid descriptor and a `winsize` that outlives the call.
            let resized = unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCSWINSZ, &size) };
            assert_eq!(resized, 0, "TIOCSWINSZ failed");
            wait_for(&mut terminal, b"\x1b[16t");
            terminal
                .write_all(b"\x1b[<0;106;46M\x1b[6;30;15t\x1b[<0;106;46M")
                .unwrap();
            terminal
        });
        assert_eq!(
            report.get("done").map(String::as_str),
            Some("1"),
            "{report:?}"
        );
        let reports: Vec<_> = (0..3)
            .map(|index| report[&format!("report{index}")].as_str())
            .collect();
        assert_eq!(
            reports,
            ["10,2 +5,5", "10,2 +5,5", "7,1 +0,15"],
            "a report is divided by the cell size the host had given when it was sent"
        );
        assert_eq!(report.get("stray_key"), None, "{report:?}");
    }

    #[test]
    fn the_hosts_cell_size_answer_is_found_across_reads() {
        let mut scanner = Decoder::default();
        let find = |scanner: &mut Decoder, bytes: &[u8]| {
            bytes
                .iter()
                .enumerate()
                .find_map(|(index, &byte)| match scanner.advance(byte)? {
                    Report::CellSize(w, h) => Some((index + 1, (w, h))),
                    _ => None,
                })
        };
        assert_eq!(
            find(&mut scanner, b"\x1b[<35;4;2M\x1b[6;18;8t\x1b[A"),
            Some((19, (8, 18)))
        );

        // Split anywhere, the answer still ends where its last byte arrives.
        assert_eq!(find(&mut scanner, b"\x1b[6;1"), None);
        assert_eq!(find(&mut scanner, b"8;"), None);
        assert_eq!(find(&mut scanner, b"9t"), Some((2, (9, 18))));

        // The window's pixel size, or an answer missing a field, is not it.
        assert_eq!(find(&mut scanner, b"\x1b[4;702;968t"), None);
        assert_eq!(find(&mut scanner, b"\x1b[6;18t\x1b[6;;8t"), None);
        assert_eq!(
            find(&mut scanner, b"\x1b[6;\x1b[6;20;10t"),
            Some((14, (10, 20)))
        );
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn reader_stops_cleanly_when_the_terminal_hangs_up_during_a_read() {
        use crate::backend::host_input::pty_test::{child_report, cpu_time, run_and_hang_up};
        use crate::backend::terminal_handoff::input_handoff_slot;

        let name = "reader_stops_cleanly_when_the_terminal_hangs_up_during_a_read";
        if let Some(report) = child_report() {
            let coordinator = UnixInputCoordinator::start(input_handoff_slot()).expect("start");
            report.line("ready", 1);
            let started = Instant::now();
            loop {
                match coordinator.read(Duration::from_millis(100)).unwrap() {
                    Some(RunnerEvent::HostHungUp) => break,
                    Some(RunnerEvent::InputError(message)) => {
                        report.line("input_error", message);
                        return;
                    }
                    _ => {}
                }
                if started.elapsed() > Duration::from_secs(10) {
                    report.line("error", "no hang-up within 10s");
                    return;
                }
            }
            report.line("hung_up", 1);
            let cpu_before = cpu_time();
            assert_eq!(coordinator.read(Duration::from_millis(500)).unwrap(), None);
            report.line("cpu_ms", (cpu_time() - cpu_before).as_millis());
            let drop_started = Instant::now();
            drop(coordinator);
            report.line("drop_ms", drop_started.elapsed().as_millis());
            report.line("done", 1);
            return;
        }

        let module = module_path!();
        let module = module.split_once("::").map_or(module, |(_, rest)| rest);
        let report = run_and_hang_up(&format!("{module}::{name}"));
        assert_eq!(report.get("input_error"), None, "{report:?}");
        assert_eq!(report.get("error"), None, "{report:?}");
        assert_eq!(
            report.get("done").map(String::as_str),
            Some("1"),
            "{report:?}"
        );
        let cpu_ms: u64 = report["cpu_ms"].parse().unwrap();
        assert!(
            cpu_ms < 100,
            "the stopped reader used {cpu_ms}ms of CPU in 500ms"
        );
        let drop_ms: u64 = report["drop_ms"].parse().unwrap();
        assert!(drop_ms < 1_000, "dropping the reader took {drop_ms}ms");
    }
}
