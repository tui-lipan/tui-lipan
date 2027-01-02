#![allow(unsafe_code)]

use std::io::{Read, Write};
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering},
};
use std::thread::JoinHandle;
use std::time::Duration;

use lipan_pty::{Child as PtyChild, ChildKiller, Command as CommandBuilder, Master, PtySize};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};

#[cfg(all(test, any(unix, windows)))]
mod native_tests;
#[cfg(target_os = "linux")]
mod reaper;
#[cfg(all(windows, test))]
mod windows_tests;

use super::keys::{TerminalKeyModes, key_event_to_bytes};
#[cfg(any(unix, test))]
use super::read_gate::PTY_READ_BUFFER_SIZE;
use super::read_gate::{ReadBudget, TerminalReadGate};

use super::screen::TerminalCellSize;
use crate::core::event::KeyEvent;

#[cfg(unix)]
const INITIAL_READ_BUFFER_SIZE: usize = PTY_READ_BUFFER_SIZE;
#[cfg(not(unix))]
const INITIAL_READ_BUFFER_SIZE: usize = super::read_gate::MAXIMUM_CREDIT;

/// Consecutive short reads this close together suggest a flood unless input intervened.
#[cfg(unix)]
const FLOOD_WINDOW: Duration = Duration::from_millis(1);
/// A read shorter than this in a flood means output is trickling in a few lines at a time. Output
/// that already arrives in larger reads is read at once: a pause would only hold its writer back.
#[cfg(unix)]
const FLOOD_SHORT_READ: usize = 1024;
/// How long a flooding reader waits before its next read. With `ONLCR` the line discipline hands
/// output to the master a line at a time, so a reader that never waits wakes for every few lines;
/// this lets a flood gather into reads of many kilobytes. Kept well below the time a fast writer
/// takes to fill the PTY's buffer, so the writer never stalls on it.
#[cfg(unix)]
const FLOOD_PAUSE: Duration = Duration::from_micros(250);

/// A raw write may combine several keys. Limit the hint to a small input burst
/// so a large paste or an escape-prefixed terminal reply won't suppress batching.
#[cfg(unix)]
const KEY_BURST: usize = 16;
/// Allow up to one four-byte Unicode scalar in reply to each input byte.
#[cfg(unix)]
const MAX_ECHO: usize = KEY_BURST * 4;

#[cfg(unix)]
#[derive(Default)]
struct PendingInput(AtomicUsize);

#[cfg(unix)]
impl PendingInput {
    fn before_write(&self, bytes: &[u8]) {
        if bytes.len() == 1 || (2..=KEY_BURST).contains(&bytes.len()) && bytes[0] != 0x1b {
            // Publish before writing since the line discipline can echo immediately.
            self.0
                .update(Ordering::Relaxed, Ordering::Relaxed, |pending| {
                    (pending + bytes.len() * 4).min(MAX_ECHO)
                });
        }
    }
}

/// Several key writes can precede one read, and their echoes can span several
/// reads. Allow a small response across those reads, bounded even if the child
/// sends unrelated output instead. A quiet spell ends the burst.
#[cfg(unix)]
#[derive(Default)]
struct ReadBatching {
    last_short_read: Option<std::time::Instant>,
    echo_remaining: usize,
}

#[cfg(unix)]
impl ReadBatching {
    fn should_batch(&mut self, input: &PendingInput, now: std::time::Instant) -> bool {
        let rapid = self
            .last_short_read
            .is_some_and(|at| now.duration_since(at) < FLOOD_WINDOW);
        if !rapid {
            self.echo_remaining = 0;
        }
        let pending = input.0.swap(0, Ordering::Relaxed);
        self.echo_remaining = (self.echo_remaining + pending).min(MAX_ECHO);
        rapid && self.echo_remaining == 0
    }

    fn observe(&mut self, short_read: Option<std::time::Instant>, delivered: usize) {
        // The first read detects a flood. Further reads drained under the same
        // credit also count against the echo allowance.
        self.last_short_read = short_read;
        self.echo_remaining = self.echo_remaining.saturating_sub(delivered);
    }
}

/// PTY launch error.
#[derive(thiserror::Error, Debug)]
pub enum TerminalPtyError {
    /// Could not initialize PTY pair.
    #[error("pty initialization failed: {0}")]
    Setup(String),
    /// Could not clone master reader.
    #[error("failed to clone pty reader: {0}")]
    Reader(String),
    /// Could not acquire writer.
    #[error("failed to acquire pty writer: {0}")]
    Writer(String),
    /// Child spawn failed.
    #[error("failed to spawn pty command: {0}")]
    Spawn(String),
}

/// Resolve the generic fallback shell for [`TerminalPtyConfig::default`].
///
/// Unix: `$SHELL`, falling back to `/bin/sh` when unset/empty. Windows has no `$SHELL`
/// equivalent and `/bin/sh` does not exist, so the fallback there is `%COMSPEC%` (normally
/// `cmd.exe`), falling back to a bare `cmd.exe` lookup via `PATH` when even that is unset.
///
/// This is a last-resort generic default for library consumers that never configure a command;
/// app-level shell resolution (respecting user config, `pwsh.exe`/`powershell.exe` preference,
/// etc.) belongs to the host application, not this widget.
fn default_shell_command() -> String {
    #[cfg(windows)]
    {
        std::env::var("COMSPEC")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "cmd.exe".to_string())
    }
    #[cfg(not(windows))]
    {
        std::env::var("SHELL")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "/bin/sh".to_string())
    }
}

/// Environment markers that advertise an enclosing terminal multiplexer.
///
/// A child spawned into a tui-lipan terminal pane is hosted by *this* process,
/// not by whatever multiplexer launched it, so these are removed by default.
/// See [`TerminalPtyConfig::inherit_multiplexer_env`].
pub(crate) const MULTIPLEXER_ENV: [&str; 4] = ["TMUX", "TMUX_PANE", "STY", "WINDOW"];

/// Apply the configured environment to a spawn builder.
///
/// `CommandBuilder::new` seeds the child from this process's environment, so
/// anything the host inherited leaks into the pane unless removed here.
/// Removals run first so an explicitly configured value still wins.
fn configure_env(
    builder: &mut CommandBuilder,
    term: &str,
    env_remove: &[Arc<str>],
    env: &[(Arc<str>, Arc<str>)],
) {
    for key in env_remove {
        builder.env_remove(key.as_ref());
    }
    // A program resume token belongs to the one terminal that issued it, never to a terminal
    // nested inside it; a pane gets its own through `program_resume_token`.
    builder.env_remove(crate::program_resume::TOKEN_ENV);
    builder.env("TERM", term);
    for (key, value) in env {
        builder.env(key.as_ref(), value.as_ref());
    }
}

/// PTY spawn options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalPtyConfig {
    pub(crate) command: Arc<str>,
    pub(crate) args: Vec<Arc<str>>,
    pub(crate) cols: u16,
    pub(crate) rows: u16,
    pub(crate) cwd: Option<Arc<str>>,
    pub(crate) term: Arc<str>,
    pub(crate) env: Vec<(Arc<str>, Arc<str>)>,
    pub(crate) env_remove: Vec<Arc<str>>,
    pub(crate) cell: TerminalCellSize,
    pub(crate) flow_control: bool,
}

impl Default for TerminalPtyConfig {
    fn default() -> Self {
        let shell = default_shell_command();

        Self {
            command: shell.into(),
            args: Vec::new(),
            cols: 120,
            rows: 32,
            cwd: None,
            term: Arc::from("xterm-256color"),
            env: vec![(Arc::from("COLORTERM"), Arc::from("truecolor"))],
            env_remove: MULTIPLEXER_ENV.iter().copied().map(Arc::from).collect(),
            cell: TerminalCellSize::default(),
            flow_control: true,
        }
    }
}

impl TerminalPtyConfig {
    /// Report `cell` as the host's cell size in the PTY's `TIOCGWINSZ` pixel fields.
    ///
    /// A program that draws pictures reads those fields to learn how many pixels a cell is worth.
    /// Pass `host_cell_size` (with `terminal-images`), and give the same value to
    /// [`TerminalScreen::set_cell_size`](super::TerminalScreen::set_cell_size) so both ends agree.
    pub fn cell_size(mut self, cell: TerminalCellSize) -> Self {
        self.cell = cell;
        self
    }

    /// Create config with an explicit executable.
    pub fn new(command: impl Into<Arc<str>>) -> Self {
        Self {
            command: command.into(),
            ..Self::default()
        }
    }

    /// Add one CLI argument.
    pub fn arg(mut self, arg: impl Into<Arc<str>>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// Set CLI arguments.
    pub fn args<I>(mut self, args: I) -> Self
    where
        I: IntoIterator<Item = Arc<str>>,
    {
        self.args = args.into_iter().collect();
        self
    }

    /// Set initial PTY size (columns x rows).
    pub fn size(mut self, cols: u16, rows: u16) -> Self {
        self.cols = cols.max(1);
        self.rows = rows.max(1);
        self
    }

    /// Set child process working directory.
    pub fn cwd(mut self, cwd: impl Into<Arc<str>>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// Set `TERM` passed to the child process.
    pub fn term(mut self, term: impl Into<Arc<str>>) -> Self {
        self.term = term.into();
        self
    }

    /// Add one environment variable.
    pub fn env(mut self, key: impl Into<Arc<str>>, value: impl Into<Arc<str>>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Remove one variable from the environment the child inherits.
    ///
    /// The child otherwise inherits this process's environment. Removals are
    /// applied before [`env`](Self::env), so setting a variable you also remove
    /// still wins.
    pub fn env_remove(mut self, key: impl Into<Arc<str>>) -> Self {
        self.env_remove.push(key.into());
        self
    }

    /// Whether the PTY honours XON/XOFF output flow control (`IXON`). On by default, as in a fresh
    /// PTY.
    ///
    /// With it on, `Ctrl+S` (`0x13`) pauses everything the child writes until `Ctrl+Q` resumes it,
    /// so a stray keypress leaves the pane looking frozen. A legacy keyboard encoding also sends
    /// `Ctrl+Shift+S` as `0x13`. Pass `false` to clear `IXON` before the child starts: the byte then
    /// reaches the child like any other key, and readline's forward history search works. A child
    /// can still turn flow control back on with `stty ixon`. Has no effect on Windows.
    pub fn flow_control(mut self, enabled: bool) -> Self {
        self.flow_control = enabled;
        self
    }

    /// Give the child `token` as [`TOKEN_ENV`](crate::program_resume::TOKEN_ENV), announcing
    /// program resume support (OSC 7577).
    ///
    /// Without this the child has no token, whatever this process inherited: a token is never
    /// passed through to a nested terminal. Verify the child's reports by giving the same token to
    /// [`TerminalScreen::set_program_resume_token`](super::TerminalScreen::set_program_resume_token),
    /// and generate a new one for every spawn.
    pub fn program_resume_token(self, token: &crate::program_resume::ProgramResumeToken) -> Self {
        self.env(crate::program_resume::TOKEN_ENV, token.expose())
    }

    /// Keep the host's multiplexer markers in the child environment.
    ///
    /// By default `TMUX`, `TMUX_PANE`, `STY`, and `WINDOW` are removed: a child
    /// in this pane is hosted by this process, and a child that believes it is
    /// inside tmux behaves accordingly - wrapping its `OSC 52` clipboard writes
    /// in tmux's DCS passthrough (which this widget's parser does not unwrap)
    /// and suppressing inline-image protocols. Pass `true` only if the host
    /// genuinely wants the enclosing multiplexer to handle those.
    pub fn inherit_multiplexer_env(mut self, inherit: bool) -> Self {
        if inherit {
            self.env_remove
                .retain(|key| !MULTIPLEXER_ENV.contains(&key.as_ref()));
        } else if !MULTIPLEXER_ENV
            .iter()
            .all(|marker| self.env_remove.iter().any(|key| key.as_ref() == *marker))
        {
            for marker in MULTIPLEXER_ENV {
                if !self.env_remove.iter().any(|key| key.as_ref() == marker) {
                    self.env_remove.push(Arc::from(marker));
                }
            }
        }
        self
    }
}

/// Handle to a running PTY process.
///
/// Cloning shares the same underlying child process; see [`Drop`](#impl-Drop-for-TerminalPty) for
/// why dropping one clone must not affect the others.
pub struct TerminalPty {
    inner: Arc<TerminalPtyInner>,
}

impl Clone for TerminalPty {
    fn clone(&self) -> Self {
        // Track *logical* handles separately from `Arc::strong_count`: the reader thread and the
        // exit waiter each hold their own internal clone of `inner` for as long as they run,
        // so `Arc::strong_count` alone can never reach 1 while the PTY is still connected and
        // would make `Drop` unable to ever kill a live child. `handle_count` counts only
        // `TerminalPty` values a caller can see (this one, `TerminalPtyHandoff`'s keepalive,
        // etc.), independent of that internal bookkeeping.
        self.inner.handle_count.fetch_add(1, Ordering::AcqRel);
        Self {
            inner: self.inner.clone(),
        }
    }
}

/// How long the exit waiter lets the reader thread finish draining before it delivers
/// [`TerminalPtyEvent::Exited`] itself.
///
/// Only a backstop: on every platform the reader delivers the exit itself as soon as the stream is
/// drained, so this elapses only when the reader can neither reach end-of-stream nor observe an
/// idle master - a child that exited while a grandchild still holds the PTY open on a platform
/// without readiness polling. Generous on purpose, because expiring early is what truncates output.
pub(crate) const EXIT_DRAIN_GRACE: Duration = Duration::from_secs(2);

/// More than a PTY holds of what a child wrote before it exited. Output beyond it is someone else's.
const UNREAD_LIMIT: usize = 1024 * 1024;

/// Handshake that keeps [`TerminalPtyEvent::Exited`] behind the output the child already wrote.
///
/// `child.wait()` returns the moment the child dies, which is typically *before* the reader thread
/// has been scheduled to pick up the bytes still sitting in the master's buffer. Consumers
/// reasonably treat `Exited` as "this PTY is finished" and drop the handle, and dropping kills the
/// reader - so an unordered exit event silently truncates the output of any command that writes and
/// exits immediately. Whichever thread can prove the stream is drained emits the event; this pairs
/// them so it is emitted exactly once.
#[derive(Default)]
struct ExitSync {
    state: Mutex<ExitState>,
    signal: Condvar,
}

#[derive(Default)]
struct ExitState {
    /// Set once `child.wait()` has returned.
    code: Option<i32>,
    /// The reader reached EOF and is waiting to claim the status.
    drained: bool,
    /// Set once `Exited` has been handed to the callback, so only one thread ever emits it.
    emitted: bool,
    /// The reader is handing over output, for which the callback may wait for its consumer.
    delivering: bool,
    /// How much the reader has handed over since the child exited.
    delivered: usize,
    /// Set when the PTY is being torn down (`kill`/`handoff`). Both waits below give up on it,
    /// because a deactivated reader will never reach the end of the stream to report a drain.
    stopped: bool,
}

impl ExitSync {
    /// Publish the child's status. A reader already waiting at EOF will deliver it.
    fn publish(&self, code: i32) -> bool {
        let mut state = self.state.lock().unwrap();
        state.code = Some(code);
        self.signal.notify_all();
        state.drained
    }

    /// Release both waits: the PTY is being torn down, so no drain is coming.
    fn stop(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.stopped = true;
        }
        self.signal.notify_all();
    }

    /// Take ownership of emitting `Exited`, if the status is known and nobody has emitted it yet.
    ///
    /// Returns the code to emit; the caller must emit it *outside* the lock, because the event
    /// callback can block on a full consumer queue.
    fn claim(&self) -> Option<i32> {
        let mut state = self.state.lock().ok()?;
        let code = state.code?;
        if state.emitted {
            return None;
        }
        state.emitted = true;
        self.signal.notify_all();
        Some(code)
    }

    /// Reader side: the stream is drained, so wait (briefly) for the status and claim it.
    fn claim_when_known(&self, timeout: Duration) -> Option<i32> {
        let mut state = self.state.lock().ok()?;
        state.drained = true;
        let (mut state, _) = self
            .signal
            .wait_timeout_while(state, timeout, |state| {
                !state.stopped && state.code.is_none()
            })
            .ok()?;
        // Never leave the waiter expecting this reader to deliver a later exit.
        state.drained = false;
        drop(state);
        self.claim()
    }

    /// Wait side: give the reader a chance to claim the exit once it has drained, then step in. A
    /// reader whose consumer is behind is waited for while the child's own output can be left.
    fn claim_after_drain(&self, timeout: Duration) -> Option<i32> {
        let mut state = self.state.lock().ok()?;
        loop {
            let waited = self
                .signal
                .wait_timeout_while(state, timeout, |state| !state.stopped && !state.emitted)
                .ok()?;
            state = waited.0;
            if !waited.1.timed_out() || !state.delivering || state.delivered > UNREAD_LIMIT {
                break;
            }
        }
        drop(state);
        self.claim()
    }

    /// Hand `len` bytes of output over with `deliver`.
    fn deliver(&self, len: usize, deliver: impl FnOnce()) {
        self.set_delivering(true, 0);
        deliver();
        self.set_delivering(false, len);
    }

    fn set_delivering(&self, delivering: bool, len: usize) {
        if let Ok(mut state) = self.state.lock() {
            state.delivering = delivering;
            if state.code.is_some() {
                state.delivered = state.delivered.saturating_add(len);
            }
        }
    }
}

struct ChildWaiter {
    child: PtyChild,
    inner: Arc<TerminalPtyInner>,
    on_event: Arc<dyn Fn(TerminalPtyEvent) + Send + Sync>,
}

impl ChildWaiter {
    fn start_thread(self) {
        std::thread::spawn(move || self.wait(false));
    }

    fn wait(mut self, shared: bool) {
        let code = wait_for_exit_code(&mut self.child);
        self.inner.read_gate.finish();
        // In the usual case the slave has closed, so the reader is already
        // waiting for this status and will deliver it after all the output.
        if self.inner.exit.publish(code) {
            return;
        }
        self.inner.reader_wake.wake();
        // Killing the PTY, a descendant holding the slave open, or output
        // still in flight can require a separate drain wait and callback.
        // Neither may block another child's reaping.
        let drain = move || {
            if let Some(code) = self.inner.exit.claim_after_drain(EXIT_DRAIN_GRACE) {
                (self.on_event)(TerminalPtyEvent::Exited(code));
            }
        };
        // If the OS cannot create another thread, keep delivering exits
        // synchronously rather than leave every other PTY without a reaper.
        if !shared || std::thread::Builder::new().spawn(drain.clone()).is_err() {
            drain();
        }
    }
}

struct TerminalPtyInner {
    backend: Mutex<Master>,
    writer: Mutex<Option<Master>>,
    killer: ChildKiller,
    reader_thread: Mutex<Option<JoinHandle<()>>>,
    /// Orders `Exited` behind the child's final output; see [`ExitSync`].
    exit: ExitSync,
    read_gate: TerminalReadGate,
    #[cfg(unix)]
    pending_input: PendingInput,
    active: AtomicBool,
    /// Interrupts the reader's wait for output when it has something else to do.
    reader_wake: ReaderWake,
    kill_on_drop: AtomicBool,
    /// Number of live `TerminalPty` handles sharing this child (see [`Clone`] above).
    handle_count: AtomicUsize,
    /// OS process id of the spawned child, captured at spawn time (`None` if unavailable).
    pid: Option<u32>,
    /// Cell size last reported to the child, so a plain `resize` keeps it.
    cell: AtomicCellSize,
}

/// The cell size a PTY last reported, kept lock-free because a resize can come from any thread.
///
/// Packed as `width << 16 | height`; both axes are `u16` and neither is ever zero.
struct AtomicCellSize(AtomicU32);

impl AtomicCellSize {
    fn new(cell: TerminalCellSize) -> Self {
        let slot = Self(AtomicU32::new(0));
        slot.store(cell);
        slot
    }

    fn load(&self) -> TerminalCellSize {
        let packed = self.0.load(Ordering::Acquire);
        TerminalCellSize::new((packed >> 16) as u16, packed as u16)
    }

    fn store(&self, cell: TerminalCellSize) {
        let packed = (u32::from(cell.width) << 16) | u32::from(cell.height);
        self.0.store(packed, Ordering::Release);
    }
}

/// A PTY window size that carries the pixel dimensions a graphics-drawing child needs.
fn pty_size(cols: u16, rows: u16, cell: TerminalCellSize) -> PtySize {
    let cols = cols.max(1);
    let rows = rows.max(1);
    PtySize {
        rows,
        cols,
        pixel_width: cols.saturating_mul(cell.width),
        pixel_height: rows.saturating_mul(cell.height),
    }
}

#[cfg(unix)]
/// A live PTY master fd prepared for transfer to another process.
pub struct TerminalPtyHandoff {
    /// Raw master PTY fd kept open by this token until it is dropped.
    pub master_fd: RawFd,
    /// Child process id, if the platform reported one at spawn time.
    pub pid: Option<u32>,
    _keepalive: TerminalPty,
}

impl TerminalPty {
    /// Spawn a PTY process and stream events through `on_event`.
    pub fn spawn(
        config: TerminalPtyConfig,
        on_event: impl Fn(TerminalPtyEvent) + Send + Sync + 'static,
    ) -> Result<Self, TerminalPtyError> {
        let size = pty_size(config.cols, config.rows, config.cell);
        let (master, slave) =
            lipan_pty::open(size).map_err(|err| TerminalPtyError::Setup(err.to_string()))?;
        #[cfg(unix)]
        if !config.flow_control {
            slave
                .set_flow_control(false)
                .map_err(|err| TerminalPtyError::Setup(err.to_string()))?;
        }
        let reader = master
            .try_clone()
            .map_err(|err| TerminalPtyError::Reader(err.to_string()))?;
        let writer = master
            .try_clone()
            .map_err(|err| TerminalPtyError::Writer(err.to_string()))?;

        let mut builder = CommandBuilder::new(config.command.as_ref());
        for arg in config.args {
            builder.arg(arg.as_ref());
        }
        configure_env(
            &mut builder,
            config.term.as_ref(),
            &config.env_remove,
            &config.env,
        );
        if let Some(cwd) = config.cwd {
            builder.current_dir(cwd.as_ref());
        }
        let child = slave
            .spawn(builder)
            .map_err(|err| TerminalPtyError::Spawn(err.to_string()))?;
        let (pid, killer) = (Some(child.id()), child.killer());
        let inner = Arc::new(TerminalPtyInner {
            backend: Mutex::new(master),
            writer: Mutex::new(Some(writer)),
            killer,
            reader_thread: Mutex::new(None),
            exit: ExitSync::default(),
            read_gate: TerminalReadGate::default(),
            #[cfg(unix)]
            pending_input: PendingInput::default(),
            active: AtomicBool::new(true),
            reader_wake: ReaderWake::new(),
            kill_on_drop: AtomicBool::new(true),
            handle_count: AtomicUsize::new(1),
            pid,
            cell: AtomicCellSize::new(config.cell),
        });

        let on_event = Arc::new(on_event);

        {
            let on_event = on_event.clone();
            let inner = inner.clone();
            let thread_inner = inner.clone();
            let reader_thread = std::thread::spawn(move || {
                let mut reader = reader;
                let mut buffer = [0u8; INITIAL_READ_BUFFER_SIZE];
                let mut pending = Vec::new();
                // Whether the loop ended because the stream itself ended, as opposed to the PTY
                // being deactivated under it. Only the former proves there is nothing left to read.
                let mut stream_ended = false;
                #[cfg(unix)]
                let mut batching = ReadBatching::default();
                loop {
                    if !thread_inner.active.load(Ordering::Acquire) {
                        break;
                    }
                    #[cfg(unix)]
                    match unix_wait_readable(
                        reader.as_raw_fd(),
                        &thread_inner.reader_wake,
                        &thread_inner.active,
                    ) {
                        PtyReadiness::Readable => {}
                        PtyReadiness::Idle => {
                            // The master has nothing pending. If the child is already gone, every
                            // byte it wrote has been delivered, so its status can be released now.
                            // Keep reading afterwards: a grandchild may still hold the PTY open.
                            if let Some(code) = thread_inner.exit.claim() {
                                on_event(TerminalPtyEvent::Exited(code));
                            }
                            continue;
                        }
                        PtyReadiness::Stop => break,
                    }
                    #[cfg(unix)]
                    let flooding = batching
                        .should_batch(&thread_inner.pending_input, std::time::Instant::now());
                    #[cfg(unix)]
                    if flooding {
                        std::thread::sleep(FLOOD_PAUSE);
                    }
                    let budget = thread_inner.read_gate.read_budget();
                    #[cfg(unix)]
                    let budget = if flooding {
                        budget.after_flood_pause()
                    } else {
                        budget
                    };
                    if !thread_inner.active.load(Ordering::Acquire) {
                        break;
                    }
                    match read_with_budget(&mut reader, &mut buffer, budget) {
                        Ok(0) => {
                            stream_ended = true;
                            break;
                        }
                        Ok(read) => {
                            if !thread_inner.active.load(Ordering::Acquire) {
                                break;
                            }
                            #[cfg(unix)]
                            let short_read =
                                (read < FLOOD_SHORT_READ).then(std::time::Instant::now);
                            // Deliver a single read directly. Only combined reads
                            // need staging, and that buffer stays with this PTY.
                            let output: Arc<[u8]> = if budget.drain && read < budget.bytes {
                                pending.clear();
                                pending.extend_from_slice(&buffer[..read]);
                                drain_pending(&mut reader, &mut buffer, &mut pending, budget.bytes);
                                Arc::from(pending.as_slice())
                            } else {
                                Arc::from(&buffer[..read])
                            };
                            #[cfg(unix)]
                            batching.observe(short_read, output.len());
                            thread_inner.exit.deliver(output.len(), || {
                                on_event(TerminalPtyEvent::Output(output));
                            });
                        }
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(err) => {
                            stream_ended = true;
                            on_event(TerminalPtyEvent::Error(err.to_string().into()));
                            break;
                        }
                    }
                }
                // End of stream: no further output can arrive on this PTY, so deliver the exit as
                // soon as the status is known rather than making the consumer wait out the exit
                // thread's grace. This is the ordering guarantee - `Exited` is emitted from the
                // same thread as, and after, the child's last `Output`.
                if stream_ended
                    && let Some(code) = thread_inner.exit.claim_when_known(EXIT_DRAIN_GRACE)
                {
                    on_event(TerminalPtyEvent::Exited(code));
                }
            });
            if let Ok(mut slot) = inner.reader_thread.lock() {
                *slot = Some(reader_thread);
            }
        }

        let waiter = ChildWaiter {
            child,
            inner: inner.clone(),
            on_event,
        };
        #[cfg(target_os = "linux")]
        reaper::watch(waiter);
        #[cfg(not(target_os = "linux"))]
        waiter.start_thread();

        Ok(Self { inner })
    }

    #[cfg(unix)]
    /// Prepare this PTY for transfer to another process.
    pub fn handoff(&self) -> std::io::Result<TerminalPtyHandoff> {
        self.inner.active.store(false, Ordering::Release);
        self.inner.reader_wake.wake();
        self.inner.read_gate.finish();
        // The reader is about to stop without reaching end of stream, so nothing will ever report
        // a drain; release the exit waits so joining it below cannot stall on the drain grace.
        self.inner.exit.stop();
        self.inner.kill_on_drop.store(false, Ordering::Release);
        if let Some(handle) = self
            .inner
            .reader_thread
            .lock()
            .map_err(|_| std::io::Error::other("pty reader thread lock poisoned"))?
            .take()
        {
            let _ = handle.join();
        }
        let mut writer = self
            .inner
            .writer
            .lock()
            .map_err(|_| std::io::Error::other("pty writer lock poisoned"))?;
        writer.take();
        drop(writer);

        let backend = self
            .inner
            .backend
            .lock()
            .map_err(|_| std::io::Error::other("pty master lock poisoned"))?;
        let fd = backend.as_raw_fd();
        Ok(TerminalPtyHandoff {
            master_fd: fd,
            pid: self.inner.pid,
            _keepalive: self.clone(),
        })
    }

    /// OS process id of the spawned child process, if the platform reports one.
    pub fn pid(&self) -> Option<u32> {
        self.inner.pid
    }

    #[cfg(unix)]
    /// Foreground process-group id currently attached to this PTY (`tcgetpgrp(3)`).
    ///
    /// This is the building block a Linux/macOS foreground-executable fallback needs (e.g. to
    /// resolve which process a shell handed the terminal to) without exposing the underlying
    /// master file descriptor to callers. Returns `None` once the PTY has been killed or handed
    /// off, or if the ioctl fails (e.g. no foreground group is currently set).
    pub fn foreground_process_group_id(&self) -> Option<i32> {
        if !self.inner.active.load(Ordering::Acquire) {
            return None;
        }
        let backend = self.inner.backend.lock().ok()?;
        backend.foreground_process_group_id().ok().flatten()
    }

    #[cfg(unix)]
    /// Whether the foreground program reads whole lines, the mode a shell gives every command it
    /// starts (`ICANON` in `tcgetattr(3)`).
    ///
    /// `Some(false)` means a program took over the keyboard: an editor, a pager, a shell or REPL
    /// editing its own line, or `ssh`. A build, a test run or a server normally leaves lines on,
    /// so this tells work running in the terminal from a program someone is using. Returns `None`
    /// once the PTY has been killed or handed off, or if the call fails.
    pub fn line_input(&self) -> Option<bool> {
        if !self.inner.active.load(Ordering::Acquire) {
            return None;
        }
        let backend = self.inner.backend.lock().ok()?;
        // SAFETY: zero is a valid initial value for the termios out-parameter.
        let mut mode = unsafe { std::mem::zeroed::<libc::termios>() };
        // SAFETY: the backend lock keeps the master descriptor open for the call, and `mode` is
        // valid writable storage. The master reports the mode of the terminal it controls.
        if unsafe { libc::tcgetattr(backend.as_raw_fd(), &mut mode) } != 0 {
            return None;
        }
        Some(mode.c_lflag & libc::ICANON != 0)
    }

    /// Send raw bytes to child stdin.
    pub fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        if !self.inner.active.load(Ordering::Acquire) {
            return Err(std::io::Error::other("pty has been handed off"));
        }
        let mut writer = self
            .inner
            .writer
            .lock()
            .map_err(|_| std::io::Error::other("pty writer lock poisoned"))?;
        let writer = writer
            .as_mut()
            .ok_or_else(|| std::io::Error::other("pty writer unavailable"))?;
        #[cfg(unix)]
        self.inner.pending_input.before_write(bytes);
        writer.write_all(bytes)?;
        writer.flush()
    }

    /// Per-instance reader credits. Other PTYs and the UI event pump remain independent.
    pub fn read_gate(&self) -> TerminalReadGate {
        self.inner.read_gate.clone()
    }

    /// Encode key and send it to child stdin.
    ///
    /// Pass the modes the child has enabled, from `TerminalScreen::key_modes()`. Returns `false`
    /// when the key has no terminal encoding and nothing was written.
    pub fn send_key(&self, key: KeyEvent, modes: TerminalKeyModes) -> std::io::Result<bool> {
        let Some(bytes) = key_event_to_bytes(key, modes) else {
            return Ok(false);
        };
        self.write(&bytes)?;
        Ok(true)
    }

    /// Resize PTY dimensions, keeping the cell size the child was last told.
    ///
    /// Equivalent to [`resize_with_cell_size`](Self::resize_with_cell_size) with the size from
    /// [`TerminalPtyConfig::cell_size`].
    pub fn resize(&self, cols: u16, rows: u16) -> std::io::Result<()> {
        self.resize_with_cell_size(cols, rows, self.inner.cell.load())
    }

    /// Resize PTY dimensions and report the host's cell size in pixels.
    ///
    /// The pixel fields of `TIOCGWINSZ` are how a program that draws pictures learns how big a
    /// cell is; a terminal that leaves them zero forces it to guess or to fall back to `CSI 14 t`.
    /// Pass the same size the screen was given through
    /// [`TerminalScreen::set_cell_size`](super::TerminalScreen::set_cell_size).
    pub fn resize_with_cell_size(
        &self,
        cols: u16,
        rows: u16,
        cell: TerminalCellSize,
    ) -> std::io::Result<()> {
        if !self.inner.active.load(Ordering::Acquire) {
            return Err(std::io::Error::other("pty has been handed off"));
        }
        let backend = self
            .inner
            .backend
            .lock()
            .map_err(|_| std::io::Error::other("pty master lock poisoned"))?;
        backend
            .resize(pty_size(cols, rows, cell))
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        self.inner.cell.store(cell);
        Ok(())
    }

    /// Request a hangup on Unix or terminate the session job on Windows.
    pub fn kill(&self) -> std::io::Result<()> {
        if !self.inner.kill_on_drop.load(Ordering::Acquire) {
            return Ok(());
        }
        self.inner.active.store(false, Ordering::Release);
        self.inner.reader_wake.wake();
        self.inner.read_gate.finish();
        // An explicit kill stops the reader mid-stream, so the exit must not wait for a drain that
        // will never be reported - it is delivered as soon as the child is reaped.
        self.inner.exit.stop();
        #[cfg(unix)]
        {
            self.inner.killer.hangup()
        }
        #[cfg(windows)]
        {
            self.inner.killer.kill_group()
        }
    }
}

/// What [`unix_wait_readable`] observed about the master.
#[cfg(unix)]
enum PtyReadiness {
    /// Data (or a hangup) is pending; read it.
    Readable,
    /// Nothing is pending right now - which, once the child has exited, means fully drained.
    Idle,
    /// The PTY was deactivated, or the master can no longer be polled.
    Stop,
}

/// Append bytes the master already holds, until `limit` or the first read that would wait.
///
/// End of stream and errors end the drain; the read loop observes them on its next pass.
#[cfg(unix)]
fn drain_pending(
    reader: &mut (impl Read + AsRawFd),
    buffer: &mut [u8],
    output: &mut Vec<u8>,
    limit: usize,
) {
    while output.len() < limit {
        let mut pollfd = libc::pollfd {
            fd: reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut pollfd, 1, 0) } <= 0 || pollfd.revents & libc::POLLIN == 0 {
            return;
        }
        let len = (limit - output.len()).min(buffer.len());
        match reader.read(&mut buffer[..len]) {
            Ok(0) => return,
            Ok(read) => output.extend_from_slice(&buffer[..read]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// ConPTY uses a byte-mode pipe: one ReadFile fills the requested budget from queued bytes
/// and returns a short read when fewer bytes are available. A second read could block.
#[cfg(not(unix))]
fn drain_pending(_: &mut impl Read, _: &mut [u8], _: &mut Vec<u8>, _: usize) {}

fn read_with_budget(
    reader: &mut impl Read,
    buffer: &mut [u8],
    budget: ReadBudget,
) -> std::io::Result<usize> {
    let len = budget.bytes.min(buffer.len());
    reader.read(&mut buffer[..len])
}

#[cfg(unix)]
fn unix_wait_readable(fd: RawFd, wake: &ReaderWake, active: &AtomicBool) -> PtyReadiness {
    if !active.load(Ordering::Acquire) {
        return PtyReadiness::Stop;
    }
    let mut fds = [
        libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake.fd().unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // Without a wake pipe, look again every 100 ms for a stop or an exit to claim.
    let timeout = if wake.fd().is_some() { -1 } else { 100 };
    // SAFETY: `fds` is a live array of `fds.len()` pollfd entries.
    let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
    if rc > 0 {
        let [master, woken] = fds;
        // Output first. A wake stays pending until the master is drained, so the reader still
        // answers it (an exit to claim, say) once nothing is left to read.
        if master.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
            return PtyReadiness::Readable;
        }
        if woken.revents != 0 {
            wake.drain();
        }
        // `POLLNVAL` means the master is no longer a valid descriptor: it would be signalled again
        // immediately, so reporting it as idle would spin.
        if master.revents & libc::POLLNVAL != 0 {
            return PtyReadiness::Stop;
        }
        return PtyReadiness::Idle;
    }
    if rc == 0 {
        return PtyReadiness::Idle;
    }
    if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
        return PtyReadiness::Idle;
    }
    PtyReadiness::Stop
}

/// A wake descriptor the reader waits on beside the master, so it can sleep until output arrives and
/// still notice at once that the PTY was stopped or its child's exit is ready to claim.
struct ReaderWake {
    #[cfg(target_os = "linux")]
    event: Option<OwnedFd>,
    #[cfg(all(unix, not(target_os = "linux")))]
    pipe: Option<(OwnedFd, OwnedFd)>,
}

impl ReaderWake {
    fn new() -> Self {
        #[cfg(target_os = "linux")]
        {
            // SAFETY: eventfd returns a new descriptor on success.
            let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
            // SAFETY: a successful eventfd call transfers ownership to this process.
            let event = (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) });
            Self { event }
        }
        #[cfg(all(unix, not(target_os = "linux")))]
        {
            let mut fds = [0; 2];
            let created = unix_pipe(&mut fds) == 0;
            // SAFETY: on success `pipe` returned two descriptors that nothing else owns.
            let pipe = created
                .then(|| unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) });
            Self { pipe }
        }
        #[cfg(not(unix))]
        Self {}
    }

    #[cfg(unix)]
    fn fd(&self) -> Option<RawFd> {
        #[cfg(target_os = "linux")]
        return self.event.as_ref().map(AsRawFd::as_raw_fd);
        #[cfg(not(target_os = "linux"))]
        self.pipe.as_ref().map(|(read, _)| read.as_raw_fd())
    }

    /// Interrupt the reader's wait. A full pipe already holds a pending wake.
    fn wake(&self) {
        #[cfg(target_os = "linux")]
        let fd = self.fd();
        #[cfg(all(unix, not(target_os = "linux")))]
        let fd = self.pipe.as_ref().map(|(_, write)| write.as_raw_fd());
        #[cfg(unix)]
        if let Some(fd) = fd {
            let value = 1u64;
            // SAFETY: write a single eventfd counter or a pipe wake from a live local.
            unsafe { libc::write(fd, (&raw const value).cast(), 8) };
        }
    }

    #[cfg(unix)]
    fn drain(&self) {
        if let Some(fd) = self.fd() {
            let mut buffer = [0u8; 64];
            // SAFETY: reads into a live local buffer of the length passed, from an owned descriptor.
            while unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) } > 0 {}
        }
    }
}

/// A non-blocking pipe that children do not inherit. Without `pipe2` the flags follow creation;
/// PTY children are spawned with their descriptors closed, so the gap cannot leak one into them.
#[cfg(all(unix, not(target_os = "linux")))]
fn unix_pipe(fds: &mut [libc::c_int; 2]) -> libc::c_int {
    // SAFETY: `fds` has room for the two descriptors `pipe` writes, and the fcntl calls below
    // only change flags on those new descriptors.
    if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
        return -1;
    }
    for &fd in fds.iter() {
        unsafe {
            libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(
                fd,
                libc::F_SETFL,
                libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK,
            );
        }
    }
    0
}

/// Wait for the child and return the status a shell would report: its exit code, or `128` plus the
/// signal number when a signal ended it, so an interrupted command reads `130` rather than `1`.
/// `-1` when the status cannot be read.
fn wait_for_exit_code(child: &mut PtyChild) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        child.wait().map_or(-1, |status| {
            status
                .code()
                .or_else(|| status.signal().map(|signal| 128 + signal))
                .unwrap_or(-1)
        })
    }
    #[cfg(not(unix))]
    child
        .wait()
        .ok()
        .and_then(|status| status.code())
        .unwrap_or(-1)
}

/// PTY runtime event.
///
/// `Exited` is delivered after every `Output` the child produced, so a consumer can treat it as
/// "this PTY is finished" and drop the handle without losing bytes still in flight. An explicit
/// [`TerminalPty::kill`] is the exception: it stops the reader deliberately, so anything buffered
/// at that moment is discarded and the exit is reported as soon as the child is reaped.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalPtyEvent {
    /// Raw bytes emitted by PTY stdout/stderr stream.
    Output(Arc<[u8]>),
    /// Child process exited with status code, `128` plus the signal number when a signal ended
    /// it, or -1 when unavailable.
    Exited(i32),
    /// Runtime error message.
    Error(Arc<str>),
}

impl Drop for TerminalPty {
    fn drop(&mut self) {
        // Only kill the child when *this* drop removes the last outstanding logical handle
        // (`handle_count`, not `Arc::strong_count` - see the `Clone` impl above for why).
        if self.inner.handle_count.fetch_sub(1, Ordering::AcqRel) == 1 {
            // Ignore errors - the child may have already exited.
            let _ = self.kill();
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::mpsc;

    /// Spawn `script`, wait for it to print `READY`, write `input`, and collect what it prints
    /// until it exits or goes quiet for `quiet`.
    fn output_after_input(
        config: TerminalPtyConfig,
        script: &str,
        input: &[u8],
        quiet: Duration,
    ) -> String {
        let (sender, receiver) = mpsc::channel();
        let pty = TerminalPty::spawn(config.args(["-c", script].map(Arc::from)), move |event| {
            let _ = sender.send(event);
        })
        .unwrap();
        let mut bytes = Vec::new();
        while !bytes.windows(5).any(|window| window == b"READY") {
            match receiver.recv_timeout(Duration::from_secs(5)).unwrap() {
                TerminalPtyEvent::Output(output) => bytes.extend_from_slice(&output),
                other => panic!("child ended before READY: {other:?}"),
            }
        }
        pty.write(input).unwrap();
        while let Ok(event) = receiver.recv_timeout(quiet) {
            match event {
                TerminalPtyEvent::Output(output) => bytes.extend_from_slice(&output),
                TerminalPtyEvent::Exited(_) => break,
                TerminalPtyEvent::Error(error) => panic!("{error}"),
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn without_flow_control_ctrl_s_reaches_the_child_and_output_keeps_flowing() {
        let output = output_after_input(
            TerminalPtyConfig::new("/bin/sh").flow_control(false),
            "printf READY; read line; printf AFTER",
            b"\x13go\n",
            Duration::from_secs(5),
        );
        assert!(output.contains("AFTER"), "output stopped: {output:?}");
    }

    #[test]
    fn flow_control_is_on_unless_disabled() {
        let output = output_after_input(
            TerminalPtyConfig::new("/bin/sh"),
            "printf READY; stty -a",
            b"",
            Duration::from_secs(5),
        );
        assert!(
            output.split_whitespace().any(|flag| flag == "ixon"),
            "stty -a: {output:?}"
        );
    }

    fn removes(config: &TerminalPtyConfig, key: &str) -> bool {
        config.env_remove.iter().any(|k| k.as_ref() == key)
    }

    #[test]
    fn multiplexer_markers_are_scrubbed_by_default() {
        // `CommandBuilder::new` seeds the child from this process's environment,
        // so a host launched under tmux would otherwise tell every pane child it
        // is inside tmux.
        let config = TerminalPtyConfig::new("/bin/sh");
        for marker in MULTIPLEXER_ENV {
            assert!(removes(&config, marker), "{marker} should be removed");
        }
    }

    #[test]
    fn inherit_multiplexer_env_keeps_the_markers() {
        let config = TerminalPtyConfig::new("/bin/sh").inherit_multiplexer_env(true);
        for marker in MULTIPLEXER_ENV {
            assert!(!removes(&config, marker), "{marker} should be kept");
        }
    }

    #[test]
    fn inherit_multiplexer_env_round_trips() {
        let config = TerminalPtyConfig::new("/bin/sh")
            .inherit_multiplexer_env(true)
            .inherit_multiplexer_env(false);
        for marker in MULTIPLEXER_ENV {
            assert!(removes(&config, marker), "{marker} should be removed again");
        }
        // Re-enabling must not duplicate entries.
        assert_eq!(config.env_remove.len(), MULTIPLEXER_ENV.len());
    }

    #[test]
    fn inherit_multiplexer_env_preserves_custom_removals() {
        let config = TerminalPtyConfig::new("/bin/sh")
            .env_remove("SECRET_TOKEN")
            .inherit_multiplexer_env(true);
        assert!(removes(&config, "SECRET_TOKEN"));
        assert!(!removes(&config, "TMUX"));
    }

    #[test]
    fn env_remove_is_additive() {
        let config = TerminalPtyConfig::new("/bin/sh").env_remove("SECRET_TOKEN");
        assert!(removes(&config, "SECRET_TOKEN"));
        assert!(removes(&config, "TMUX"), "defaults are kept");
    }

    fn configured_env<'a>(builder: &'a CommandBuilder, key: &str) -> Option<&'a std::ffi::OsStr> {
        builder
            .get_envs()
            .find(|&(name, _)| name == key)
            .and_then(|(_, value)| value)
    }

    #[test]
    fn configure_env_strips_inherited_markers_from_the_builder() {
        // Seed the marker on the builder rather than on this process: mutating
        // the real environment would race the other tests in this binary.
        let mut builder = CommandBuilder::new("/bin/sh");
        builder.env("TMUX", "/tmp/fake,1,0");
        builder.env("STY", "1234.pts-0.host");
        builder.env(
            crate::program_resume::TOKEN_ENV,
            "outer-terminal-token-value",
        );

        // Keeping the multiplexer markers never keeps the enclosing terminal's resume token.
        let config = TerminalPtyConfig::new("/bin/sh").inherit_multiplexer_env(true);
        configure_env(
            &mut builder,
            "xterm-256color",
            &config.env_remove,
            &config.env,
        );
        assert_eq!(
            configured_env(&builder, crate::program_resume::TOKEN_ENV),
            None
        );
        assert!(configured_env(&builder, "TMUX").is_some());

        let own = crate::program_resume::ProgramResumeToken::generate().unwrap();
        let config = TerminalPtyConfig::new("/bin/sh").program_resume_token(&own);
        configure_env(
            &mut builder,
            "xterm-256color",
            &config.env_remove,
            &config.env,
        );

        assert_eq!(
            configured_env(&builder, crate::program_resume::TOKEN_ENV),
            Some(std::ffi::OsStr::new(own.expose()))
        );
        assert_eq!(configured_env(&builder, "TMUX"), None);
        assert_eq!(configured_env(&builder, "STY"), None);
        assert_eq!(
            configured_env(&builder, "TERM"),
            Some(std::ffi::OsStr::new("xterm-256color"))
        );
    }

    #[test]
    fn configure_env_lets_an_explicit_value_win_over_a_removal() {
        let mut builder = CommandBuilder::new("/bin/sh");
        let config = TerminalPtyConfig::new("/bin/sh").env("TMUX", "kept");

        configure_env(
            &mut builder,
            "xterm-256color",
            &config.env_remove,
            &config.env,
        );

        assert_eq!(
            configured_env(&builder, "TMUX"),
            Some(std::ffi::OsStr::new("kept"))
        );
    }

    #[test]
    fn dropping_a_clone_does_not_kill_the_shared_pty() {
        let pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh").arg("-c").arg("sleep 5"),
            |_event| {},
        )
        .expect("spawn");

        let clone = pty.clone();
        assert_eq!(pty.inner.handle_count.load(Ordering::Acquire), 2);
        drop(clone);
        assert_eq!(pty.inner.handle_count.load(Ordering::Acquire), 1);

        // Before the fix, dropping any clone unconditionally killed the child; this must not
        // happen while another handle (`pty`) is still alive.
        assert!(
            pty.write(b"").is_ok(),
            "pty should still be alive after dropping a clone"
        );

        drop(pty);
    }

    /// A consumer that treats `Exited` as "this PTY is done" and drops the handle must still have
    /// been given everything the child wrote. Dropping kills the reader, so an exit event emitted
    /// ahead of the reader used to discard whatever was still sitting in the master's buffer: a
    /// command that wrote and exited immediately could lose its output entirely.
    #[test]
    fn an_exit_waits_for_a_consumer_that_is_behind_but_not_for_the_output_of_others() {
        let exit = Arc::new(ExitSync::default());
        exit.publish(3);
        let grace = Duration::from_millis(2);
        let (taking, taken) = mpsc::channel::<()>();
        let reader = {
            let exit = exit.clone();
            std::thread::spawn(move || {
                exit.deliver(1, || taken.recv().unwrap());
                exit.claim()
            })
        };
        while !exit.state.lock().unwrap().delivering {
            std::thread::yield_now();
        }
        let waiter = {
            let exit = exit.clone();
            std::thread::spawn(move || exit.claim_after_drain(grace))
        };
        std::thread::sleep(grace * 5);
        assert!(!waiter.is_finished());
        // Whoever is first reports it, and only they.
        taking.send(()).unwrap();
        assert!(reader.join().unwrap().is_some() ^ waiter.join().unwrap().is_some());

        let exit = ExitSync::default();
        exit.publish(3);
        exit.deliver(UNREAD_LIMIT + 1, || {});
        exit.set_delivering(true, 0);
        assert_eq!(exit.claim_after_drain(grace), Some(3));
    }

    #[test]
    fn a_fast_command_s_output_arrives_before_its_exit() {
        // The race needs the child to write and exit in one breath, so retry: a single run that
        // happens to schedule the reader first would pass either way.
        for attempt in 0..40 {
            let events = Arc::new(Mutex::new(Vec::new()));
            let sink = events.clone();
            let mut pty = Some(
                TerminalPty::spawn(
                    TerminalPtyConfig::new("/bin/sh")
                        .arg("-c")
                        .arg("printf 'fast output\\n'; exit 3"),
                    move |event| sink.lock().expect("events").push(event),
                )
                .expect("spawn"),
            );

            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                let exited = events
                    .lock()
                    .expect("events")
                    .iter()
                    .any(|event| matches!(event, TerminalPtyEvent::Exited(_)));
                if exited {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            // Exactly what a consumer does on exit, and exactly what used to truncate the output.
            drop(pty.take());

            let events = events.lock().expect("events");
            let text: String = events
                .iter()
                .filter_map(|event| match event {
                    TerminalPtyEvent::Output(bytes) => Some(String::from_utf8_lossy(bytes)),
                    _ => None,
                })
                .collect();
            assert!(
                text.contains("fast output"),
                "attempt {attempt}: the command's output was lost; events: {events:?}"
            );
            assert!(
                matches!(events.last(), Some(TerminalPtyEvent::Exited(3))),
                "attempt {attempt}: the exit must come last and carry the real status; \
                 events: {events:?}"
            );
        }
    }

    /// The exit event must still be delivered promptly when the reader cannot observe the end of
    /// the stream, rather than waiting out the drain grace or being lost.
    #[test]
    fn killing_a_pty_reports_the_exit_without_waiting_for_a_drain() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh").arg("-c").arg("sleep 30"),
            move |event| sink.lock().expect("events").push(event),
        )
        .expect("spawn");

        let started = std::time::Instant::now();
        pty.kill().expect("kill");
        let deadline = started + EXIT_DRAIN_GRACE;
        while std::time::Instant::now() < deadline {
            if events
                .lock()
                .expect("events")
                .iter()
                .any(|event| matches!(event, TerminalPtyEvent::Exited(_)))
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("a killed pty must report its exit without waiting out the drain grace");
    }

    /// A background job that ignores hangups keeps the PTY open after its shell exits, so the
    /// stream does not end. The idle reader must still hear of the exit at once rather than leave
    /// it to the drain grace.
    #[test]
    fn an_exit_is_reported_promptly_while_a_background_job_holds_the_pty() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh")
                .arg("-c")
                .arg("trap '' HUP; sleep 3 & exit 7"),
            move |event| {
                if let TerminalPtyEvent::Exited(code) = event {
                    let _ = sender.send(code);
                }
            },
        )
        .expect("spawn");
        assert_eq!(receiver.recv_timeout(EXIT_DRAIN_GRACE / 2), Ok(7));
    }

    #[test]
    fn one_blocked_exit_callback_does_not_hold_up_another_pty() {
        let (entered, blocked) = mpsc::channel();
        let (wait, release) = mpsc::sync_channel(0);
        let slow = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh").arg("-c").arg("read line"),
            move |event| {
                if let TerminalPtyEvent::Exited(_) = event {
                    let _ = entered.send(());
                    let _ = wait.send(());
                }
            },
        )
        .unwrap();
        let (tx, rx) = mpsc::channel();
        let fast = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh")
                .arg("-c")
                .arg("read line; exit 9"),
            move |event| {
                if let TerminalPtyEvent::Exited(code) = event {
                    let _ = tx.send(code);
                }
            },
        )
        .unwrap();
        // The slow PTY's reader stops. Its exit callback must run elsewhere.
        slow.kill().unwrap();
        blocked.recv_timeout(EXIT_DRAIN_GRACE).unwrap();
        fast.write(b"\n").unwrap();
        assert_eq!(rx.recv_timeout(EXIT_DRAIN_GRACE), Ok(9));
        release.recv_timeout(EXIT_DRAIN_GRACE).unwrap();
    }

    /// The shell's last output and its exit reach the reader together.
    #[test]
    fn an_exit_right_after_output_is_reported_promptly_while_a_background_job_holds_the_pty() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let first = AtomicBool::new(true);
        let _pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh")
                .arg("-c")
                .arg("trap '' HUP; sleep 3 & echo first; sleep 0.1; echo last; exit 7"),
            move |event| match event {
                // Still delivering the first line when the shell writes its last and exits, so
                // the reader finds both waiting at once.
                TerminalPtyEvent::Output(_) if first.swap(false, Ordering::Relaxed) => {
                    std::thread::sleep(Duration::from_millis(300));
                }
                TerminalPtyEvent::Exited(code) => {
                    let _ = sender.send(code);
                }
                _ => {}
            },
        )
        .expect("spawn");
        assert_eq!(receiver.recv_timeout(EXIT_DRAIN_GRACE / 2), Ok(7));
    }

    #[test]
    fn an_interactive_burst_can_echo_across_several_reads() {
        let input = PendingInput::default();
        let mut reader = ReadBatching::default();
        let now = std::time::Instant::now();
        reader.observe(Some(now), 1);
        for bytes in [
            b"".as_slice(),
            b"\x1b[0n",
            b"\x1b[6;18;9t",
            b"large paste payload",
        ] {
            input.before_write(bytes);
            assert!(reader.should_batch(&input, now));
        }
        for bytes in [b"x".as_slice(), "界".as_bytes(), "🙂".as_bytes(), b"\r"] {
            input.before_write(bytes);
            assert!(!reader.should_batch(&input, now));
            reader.observe(Some(now), bytes.len() * 4);
            assert!(reader.should_batch(&input, now));
        }
        for writes in [1, 8] {
            for _ in 0..writes {
                input.before_write(if writes == 1 { b"abcdefgh" } else { b"x" });
            }
            // One three-byte echo per key can arrive in any partition.
            for read in [3, 6, 3, 3, 9] {
                assert!(!reader.should_batch(&input, now));
                reader.observe(Some(now), read);
            }
            assert!(!reader.should_batch(&input, now));
            reader.observe(Some(now), 8);
            assert!(reader.should_batch(&input, now));
        }
        // The input hint cannot exempt a sustained flood from batching.
        for _ in 0..100 {
            input.before_write(b"x");
        }
        assert!(!reader.should_batch(&input, now));
        reader.observe(Some(now), MAX_ECHO);
        assert!(reader.should_batch(&input, now));

        input.before_write(b"x");
        assert!(!reader.should_batch(&input, now));
        reader.observe(Some(now), 1);
        let later = now + FLOOD_WINDOW;
        assert!(!reader.should_batch(&input, later));
        reader.observe(Some(later), 1);
        assert!(reader.should_batch(&input, later));
    }

    /// The line discipline hands output to the master a line at a time, so a reader that never
    /// waits sees a few lines per read. A flood must still arrive in large reads.
    #[test]
    fn a_flood_of_short_lines_arrives_in_large_reads() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh")
                .arg("-c")
                .arg("seq 1 30000"),
            move |event| {
                let _ = sender.send(event);
            },
        )
        .expect("spawn");
        let (mut events, mut bytes) = (0, 0);
        loop {
            match receiver
                .recv_timeout(Duration::from_secs(20))
                .expect("event")
            {
                TerminalPtyEvent::Output(output) => {
                    events += 1;
                    bytes += output.len();
                }
                TerminalPtyEvent::Exited(_) => break,
                _ => {}
            }
        }
        assert!(bytes > 150_000, "{bytes} bytes");
        // A reader that wakes for every few lines averages under 20 bytes a read.
        assert!(bytes / events > 200, "{events} reads for {bytes} bytes");
    }

    #[test]
    fn a_child_a_signal_ends_reports_the_shell_status() {
        let (sender, receiver) = std::sync::mpsc::channel();
        let _pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh")
                .arg("-c")
                .arg("kill -TERM $$"),
            move |event| {
                if let TerminalPtyEvent::Exited(code) = event {
                    let _ = sender.send(code);
                }
            },
        )
        .expect("spawn");
        assert_eq!(receiver.recv_timeout(Duration::from_secs(5)), Ok(143));
    }

    #[test]
    fn foreground_process_group_id_reports_a_value_while_alive() {
        let pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh").arg("-c").arg("sleep 5"),
            |_event| {},
        )
        .expect("spawn");

        // The freshly spawned shell is its own foreground process group.
        assert!(pty.foreground_process_group_id().is_some());

        drop(pty);
    }
}

#[cfg(all(test, unix))]
mod read_gate_tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn exiting_a_credit_held_child_drains_its_last_bytes_before_exit() {
        let (sender, receiver) = mpsc::channel();
        let pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh").args(
                [
                    "-c",
                    "printf READY; read first; printf BUFFERED; read last; printf TAIL",
                ]
                .map(Arc::from),
            ),
            move |event| {
                let _ = sender.send(event);
            },
        )
        .unwrap();
        let mut bytes = Vec::new();
        loop {
            let TerminalPtyEvent::Output(output) =
                receiver.recv_timeout(Duration::from_secs(1)).unwrap()
            else {
                panic!("child exited before READY");
            };
            bytes.extend_from_slice(&output);
            if bytes.windows(5).any(|window| window == b"READY") {
                break;
            }
        }
        let gate = pty.read_gate();
        gate.set_credit(128, false, Duration::from_millis(250));
        // On Darwin, closing the last controlling PTY slave during `exit()` blocks inside XNU's
        // `ttywait()` until the master drains queued output, so `child.wait()` cannot fire before
        // the bounded safety hold releases the reader. Keep the real 250 ms hold there; on Linux,
        // stretch it to prove `child.wait()` releases the gate ahead of the safety timer.
        if !cfg!(target_vendor = "apple") {
            gate.test_hold_limit(Duration::from_secs(30));
        }
        // Even writes short enough to signal interactive input must respect the hold.
        pty.write(b"a\n").unwrap();
        assert!(gate.wait_for_hold(), "reader must hold the pending output");
        pty.write(b"b\n").unwrap();
        loop {
            match receiver
                .recv_timeout(EXIT_DRAIN_GRACE + Duration::from_secs(1))
                .unwrap()
            {
                TerminalPtyEvent::Output(output) => bytes.extend_from_slice(&output),
                TerminalPtyEvent::Exited(code) => {
                    assert_eq!(code, 0);
                    break;
                }
                TerminalPtyEvent::Error(error) => panic!("{error}"),
            }
        }
        assert!(bytes.windows(8).any(|window| window == b"BUFFERED"));
        assert!(bytes.windows(4).any(|window| window == b"TAIL"));
        assert!(!gate.stats().held);
    }

    #[test]
    fn one_credit_drains_the_whole_held_backlog_as_one_event() {
        let directory = tempfile::tempdir().unwrap();
        let marker = directory.path().join("written");
        // The child has to finish writing before we give the reader credit. Darwin's
        // PTY has a 1 KiB output queue; Linux has room for a backlog spanning reads.
        let repetitions = if cfg!(target_vendor = "apple") {
            128
        } else {
            1000
        };
        let script = format!(
            "printf READY; read go; i=0; while [ $i -lt {repetitions} ]; do printf 'frame;'; \
             i=$((i+1)); done; printf DONE; touch '{}'; read wait",
            marker.display()
        );
        let (sender, receiver) = mpsc::channel();
        let pty = TerminalPty::spawn(
            TerminalPtyConfig::new("/bin/sh").args(["-c", script.as_str()].map(Arc::from)),
            move |event| {
                let _ = sender.send(event);
            },
        )
        .unwrap();
        let mut bytes = Vec::new();
        while !bytes.windows(5).any(|window| window == b"READY") {
            let TerminalPtyEvent::Output(output) =
                receiver.recv_timeout(Duration::from_secs(1)).unwrap()
            else {
                panic!("child exited before READY");
            };
            bytes.extend_from_slice(&output);
        }
        let gate = pty.read_gate();
        gate.set_credit(1, false, Duration::from_millis(250));
        gate.test_hold_limit(Duration::from_secs(30));
        // The echo of this line is the first held output.
        pty.write(b"go\n").unwrap();
        assert!(gate.wait_for_hold(), "reader must hold the pending output");
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !marker.exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "child never finished writing"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        gate.set_credit(
            super::super::read_gate::MAXIMUM_CREDIT,
            true,
            Duration::from_millis(250),
        );
        let TerminalPtyEvent::Output(output) =
            receiver.recv_timeout(Duration::from_secs(1)).unwrap()
        else {
            panic!("expected the backlog");
        };
        let frames = output
            .windows(b"frame;".len())
            .filter(|bytes| *bytes == b"frame;")
            .count();
        assert_eq!(frames, repetitions);
        assert!(
            output.ends_with(b"DONE"),
            "one credit delivers the newest output, not the oldest part of the backlog"
        );
        pty.kill().unwrap();
    }
}
