//! Non-blocking extension child process lifecycle, coalescing delivery and cleanup.

use std::collections::{HashMap, VecDeque};
use std::io::{BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use super::protocol::{
    EmbedError, HostMessage, IncomingWire, Init, LineRead, MAX_LINE_BYTES, MAX_STDERR_LINE_BYTES,
    PROTOCOL_VERSION, ProcessEvent, RateLimiter, SurfaceView, encode_host_message, encode_init,
    parse_incoming, read_bounded_line, read_truncated_stderr_line,
};

const OUTGOING_QUEUE_CAP: usize = 128;
const INCOMING_QUEUE_CAP: usize = 256;
const STDERR_QUEUE_CAP: usize = 64;
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const CHILD_WATCH_INTERVAL: Duration = Duration::from_millis(50);
const IO_DRAIN_TIMEOUT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy)]
pub(crate) struct ProcessLimits {
    pub(crate) ready_timeout: Duration,
    pub(crate) flood_rate_per_sec: usize,
    pub(crate) flood_window: Duration,
    pub(crate) shutdown_grace: Duration,
    pub(crate) max_line_bytes: usize,
    pub(crate) max_stderr_line_bytes: usize,
}

impl Default for ProcessLimits {
    fn default() -> Self {
        Self {
            ready_timeout: Duration::from_secs(10),
            flood_rate_per_sec: 200,
            flood_window: Duration::from_secs(5),
            shutdown_grace: Duration::from_millis(250),
            max_line_bytes: MAX_LINE_BYTES,
            max_stderr_line_bytes: MAX_STDERR_LINE_BYTES,
        }
    }
}

/// Running extension child process with non-blocking I/O and bounded queues.
pub struct ExtensionProcess {
    shared: Arc<Shared>,
}

struct Shared {
    tx_out: Mutex<Option<SyncSender<Vec<u8>>>>,
    lifecycle: Mutex<Lifecycle>,
    lifecycle_cv: Condvar,
    queue: Arc<EventQueue>,
}

#[derive(Default)]
struct Lifecycle {
    ready: bool,
    stdout_done: bool,
    stderr_done: bool,
    dropped: bool,
    reaped: bool,
    failure: Option<String>,
}

impl Shared {
    fn close_stdin(&self) {
        self.tx_out.lock().unwrap_or_else(|e| e.into_inner()).take();
    }

    fn record_failure(&self, error: String) {
        let mut state = self.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
        if state.failure.is_none() {
            state.failure = Some(error);
        }
        self.close_stdin();
        self.queue.abort_producers();
        self.lifecycle_cv.notify_all();
    }
}

enum QueuedItem {
    Ready,
    View(Arc<str>),
    Message {
        name: String,
        data: serde_json::Value,
    },
    Stderr(String),
}

struct QueueState {
    items: VecDeque<QueuedItem>,
    latest_views: HashMap<Arc<str>, Option<Arc<SurfaceView>>>,
    stderr_count: usize,
    producers_aborted: bool,
    closed: bool,
    exit_error: Option<Option<String>>,
}

struct EventQueue {
    state: Mutex<QueueState>,
    not_empty: Condvar,
    not_full: Condvar,
}

impl EventQueue {
    fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                items: VecDeque::new(),
                latest_views: HashMap::new(),
                stderr_count: 0,
                producers_aborted: false,
                closed: false,
                exit_error: None,
            }),
            not_empty: Condvar::new(),
            not_full: Condvar::new(),
        }
    }

    fn push_ready(&self) -> bool {
        self.push_blocking(QueuedItem::Ready)
    }

    fn push_message(&self, name: String, data: serde_json::Value) -> bool {
        self.push_blocking(QueuedItem::Message { name, data })
    }

    fn push_view(&self, surface: Arc<str>, view: Option<Arc<SurfaceView>>) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if state.producers_aborted || state.closed {
                return false;
            }
            if let Some(slot) = state.latest_views.get_mut(&surface) {
                *slot = view;
                return true;
            }
            if state.items.len() < INCOMING_QUEUE_CAP {
                state.latest_views.insert(surface.clone(), view);
                state.items.push_back(QueuedItem::View(surface));
                self.not_empty.notify_one();
                return true;
            }
            state = self.not_full.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn push_stderr(&self, line: String) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.closed
            || state.producers_aborted
            || state.stderr_count >= STDERR_QUEUE_CAP
            || state.items.len() >= INCOMING_QUEUE_CAP
        {
            return;
        }
        state.stderr_count += 1;
        state.items.push_back(QueuedItem::Stderr(line));
        self.not_empty.notify_one();
    }

    fn push_blocking(&self, item: QueuedItem) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if state.producers_aborted || state.closed {
                return false;
            }
            if state.items.len() < INCOMING_QUEUE_CAP {
                state.items.push_back(item);
                self.not_empty.notify_one();
                return true;
            }
            state = self.not_full.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn abort_producers(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.producers_aborted = true;
        self.not_full.notify_all();
    }

    fn finish(&self, error: Option<String>) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !state.closed {
            state.closed = true;
            state.exit_error = Some(error);
            state.producers_aborted = true;
            self.not_empty.notify_all();
            self.not_full.notify_all();
        }
    }

    fn pop(&self) -> ProcessEvent {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(item) = state.items.pop_front() {
                let event = match item {
                    QueuedItem::Ready => ProcessEvent::Ready,
                    QueuedItem::View(surface) => {
                        let view = state.latest_views.remove(&surface).flatten();
                        ProcessEvent::View { surface, view }
                    }
                    QueuedItem::Message { name, data } => ProcessEvent::Message { name, data },
                    QueuedItem::Stderr(line) => {
                        state.stderr_count = state.stderr_count.saturating_sub(1);
                        ProcessEvent::Stderr(line)
                    }
                };
                self.not_full.notify_one();
                return event;
            }
            if let Some(error) = state.exit_error.take() {
                return ProcessEvent::Exited { error };
            }
            state = self
                .not_empty
                .wait(state)
                .unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl ExtensionProcess {
    /// Spawns with piped stdio. `on_event` runs on background threads.
    pub fn spawn(
        command: Command,
        init: Init,
        on_event: impl Fn(ProcessEvent) + Send + Sync + 'static,
    ) -> Result<Self, EmbedError> {
        Self::spawn_with_limits(command, init, ProcessLimits::default(), on_event)
    }

    pub(crate) fn spawn_with_limits(
        mut command: Command,
        init: Init,
        limits: ProcessLimits,
        on_event: impl Fn(ProcessEvent) + Send + Sync + 'static,
    ) -> Result<Self, EmbedError> {
        let init_bytes = encode_init(&init)?;

        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }

        let mut child = command.spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "missing child stdin")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "missing child stdout")
        })?;
        let stderr = child.stderr.take().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::BrokenPipe, "missing child stderr")
        })?;

        let (tx_out, rx_out) = mpsc::sync_channel::<Vec<u8>>(OUTGOING_QUEUE_CAP);
        let _ = tx_out.try_send(init_bytes);

        let queue = Arc::new(EventQueue::new());
        let shared = Arc::new(Shared {
            tx_out: Mutex::new(Some(tx_out)),
            lifecycle: Mutex::new(Lifecycle::default()),
            lifecycle_cv: Condvar::new(),
            queue: queue.clone(),
        });

        spawn_writer(stdin, rx_out);
        spawn_dispatcher(queue, on_event);
        spawn_stderr(stderr, shared.clone(), limits.max_stderr_line_bytes);
        spawn_stdout(stdout, shared.clone(), limits);
        spawn_supervisor(child, shared.clone(), limits);

        Ok(Self { shared })
    }

    /// Never blocks. Errors when the bounded outgoing queue is full or the process is gone.
    pub fn send(&self, message: HostMessage) -> Result<(), EmbedError> {
        let bytes = encode_host_message(&message)?;
        let guard = self.shared.tx_out.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tx) = guard.as_ref() else {
            return Err(EmbedError::Closed);
        };
        match tx.try_send(bytes) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(EmbedError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(EmbedError::Closed),
        }
    }

    /// Stops every process and waits until all are gone, for at most `timeout` in total.
    ///
    /// Use this before the host exits. Dropping returns at once and leaves the 250 ms grace period
    /// to a background thread, so a child that ignores its closed stdin would outlive a host that
    /// exits right after. Returns whether every process was reaped in time.
    pub fn shutdown_all(processes: impl IntoIterator<Item = Self>, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        // Dropping each one first lets all grace periods run at the same time.
        let stopping: Vec<_> = processes
            .into_iter()
            .map(|process| process.shared.clone())
            .collect();
        stopping.iter().all(|shared| {
            let state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
            let wait = deadline.saturating_duration_since(Instant::now());
            shared
                .lifecycle_cv
                .wait_timeout_while(state, wait, |state| !state.reaped)
                .unwrap_or_else(|e| e.into_inner())
                .0
                .reaped
        })
    }
}

impl Drop for ExtensionProcess {
    fn drop(&mut self) {
        {
            let mut state = self
                .shared
                .lifecycle
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.dropped = true;
        }
        self.shared.close_stdin();
        self.shared.queue.abort_producers();
        self.shared.lifecycle_cv.notify_all();
    }
}

fn spawn_writer(mut stdin: std::process::ChildStdin, rx: mpsc::Receiver<Vec<u8>>) {
    let _ = thread::Builder::new()
        .name("lipan-ext-writer".into())
        .spawn(move || {
            while let Ok(bytes) = rx.recv() {
                if stdin.write_all(&bytes).is_err() || stdin.flush().is_err() {
                    break;
                }
            }
            drop(stdin);
        });
}

fn spawn_dispatcher(
    queue: Arc<EventQueue>,
    on_event: impl Fn(ProcessEvent) + Send + Sync + 'static,
) {
    let _ = thread::Builder::new()
        .name("lipan-ext-dispatch".into())
        .spawn(move || {
            loop {
                let event = queue.pop();
                let is_exit = matches!(event, ProcessEvent::Exited { .. });
                on_event(event);
                if is_exit {
                    break;
                }
            }
        });
}

fn spawn_stderr(stderr: std::process::ChildStderr, shared: Arc<Shared>, max_line_bytes: usize) {
    let _ = thread::Builder::new()
        .name("lipan-ext-stderr".into())
        .spawn(move || {
            let mut reader = BufReader::new(stderr);
            while let Ok(Some(line)) = read_truncated_stderr_line(&mut reader, max_line_bytes) {
                shared.queue.push_stderr(line);
            }
            let mut state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
            state.stderr_done = true;
            shared.lifecycle_cv.notify_all();
        });
}

fn spawn_stdout(stdout: std::process::ChildStdout, shared: Arc<Shared>, limits: ProcessLimits) {
    let _ = thread::Builder::new()
        .name("lipan-ext-stdout".into())
        .spawn(move || {
            run_stdout_loop(stdout, &shared, limits);
            let mut state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
            if !state.ready && !state.dropped && state.failure.is_none() {
                state.failure = Some("extension exited before sending ready".into());
            }
            state.stdout_done = true;
            drop(state);
            shared.close_stdin();
            shared.lifecycle_cv.notify_all();
        });
}

fn run_stdout_loop(stdout: std::process::ChildStdout, shared: &Shared, limits: ProcessLimits) {
    let mut reader = BufReader::new(stdout);
    let mut ready = false;
    let mut limiter = RateLimiter::new(
        limits.flood_rate_per_sec,
        limits.flood_window,
        Instant::now(),
    );

    loop {
        let line = match read_bounded_line(&mut reader, limits.max_line_bytes) {
            Ok(LineRead::Eof) => break,
            Ok(LineRead::TooLong) => {
                shared.record_failure(format!(
                    "extension message exceeds {} bytes",
                    limits.max_line_bytes
                ));
                break;
            }
            Ok(LineRead::Line(line)) => line,
            Err(err) => {
                shared.record_failure(format!("failed reading extension stdout: {err}"));
                break;
            }
        };

        if limiter.record(Instant::now()) {
            shared.record_failure(format!(
                "extension exceeded {} messages/s for {} s",
                limits.flood_rate_per_sec,
                limits.flood_window.as_secs_f32()
            ));
            break;
        }

        let parsed = match parse_incoming(&line) {
            Ok(msg) => msg,
            Err(err) => {
                shared.record_failure(err);
                break;
            }
        };

        match parsed {
            IncomingWire::Ready { protocol } => {
                if ready {
                    shared.record_failure("extension sent ready more than once".into());
                    break;
                }
                if protocol != PROTOCOL_VERSION {
                    shared.record_failure(format!(
                        "protocol version mismatch: expected {PROTOCOL_VERSION}, got {protocol}"
                    ));
                    break;
                }
                ready = true;
                {
                    let mut state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
                    state.ready = true;
                    shared.lifecycle_cv.notify_all();
                }
                if !shared.queue.push_ready() {
                    break;
                }
            }
            IncomingWire::View { surface, ack, root } => {
                if !ready {
                    shared.record_failure("extension sent view before ready".into());
                    break;
                }
                let view = root.map(|root| Arc::new(SurfaceView { root, ack }));
                if !shared.queue.push_view(surface, view) {
                    break;
                }
            }
            IncomingWire::Message { name, data } => {
                if !ready {
                    shared.record_failure("extension sent message before ready".into());
                    break;
                }
                if !shared.queue.push_message(name, data) {
                    break;
                }
            }
        }
    }
}

fn spawn_supervisor(mut child: Child, shared: Arc<Shared>, limits: ProcessLimits) {
    let _ = thread::Builder::new()
        .name("lipan-ext-supervisor".into())
        .spawn(move || {
            let ready_deadline = Instant::now() + limits.ready_timeout;
            let mut child_already_exited = false;
            {
                let mut state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
                while !state.ready
                    && !state.stdout_done
                    && !state.dropped
                    && state.failure.is_none()
                    && !child_already_exited
                {
                    let now = Instant::now();
                    if now >= ready_deadline {
                        state.failure = Some(format!(
                            "extension did not send ready within {} s",
                            limits.ready_timeout.as_secs()
                        ));
                        shared.close_stdin();
                        shared.queue.abort_producers();
                        break;
                    }
                    let wait_for = (ready_deadline - now).min(CHILD_WATCH_INTERVAL);
                    let (next, _) = shared
                        .lifecycle_cv
                        .wait_timeout(state, wait_for)
                        .unwrap_or_else(|e| e.into_inner());
                    state = next;
                    if !state.ready
                        && !state.stdout_done
                        && !state.dropped
                        && state.failure.is_none()
                        && child_exited_unreaped(&mut child)
                    {
                        child_already_exited = true;
                    }
                }
                while !state.stdout_done
                    && !state.dropped
                    && state.failure.is_none()
                    && !child_already_exited
                {
                    let (next, _) = shared
                        .lifecycle_cv
                        .wait_timeout(state, CHILD_WATCH_INTERVAL)
                        .unwrap_or_else(|e| e.into_inner());
                    state = next;
                    if !state.stdout_done
                        && !state.dropped
                        && state.failure.is_none()
                        && child_exited_unreaped(&mut child)
                    {
                        child_already_exited = true;
                    }
                }
            }

            shared.close_stdin();

            let (dropped, has_failure) = {
                let state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
                (state.dropped, state.failure.is_some())
            };

            let status = terminate_and_reap(
                &mut child,
                limits.shutdown_grace,
                has_failure || child_already_exited,
            );
            {
                let mut state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
                state.reaped = true;
                shared.lifecycle_cv.notify_all();
            }

            // Wait briefly for stdout/stderr readers to drain buffered output. A descendant that
            // left the process group (e.g. via setsid) may keep pipes open; bound the wait so
            // Exited is always delivered and no events can follow it.
            let drain_deadline = Instant::now() + IO_DRAIN_TIMEOUT;
            {
                let mut state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
                while !(state.stdout_done && state.stderr_done) {
                    let now = Instant::now();
                    if now >= drain_deadline {
                        break;
                    }
                    let (next, _) = shared
                        .lifecycle_cv
                        .wait_timeout(state, drain_deadline - now)
                        .unwrap_or_else(|e| e.into_inner());
                    state = next;
                }
            }

            let (ready, failure) = {
                let state = shared.lifecycle.lock().unwrap_or_else(|e| e.into_inner());
                (state.ready, state.failure.clone())
            };

            let final_error = if let Some(err) = failure {
                Some(err)
            } else if dropped {
                None
            } else if !ready {
                Some("extension exited before sending ready".into())
            } else {
                match status {
                    Ok(exit) if exit.success() => None,
                    Ok(exit) => Some(format!("extension exited with {exit}")),
                    Err(err) => Some(format!("failed to wait for extension: {err}")),
                }
            };

            shared.queue.finish(final_error);
        });
}

#[cfg(unix)]
fn child_exited_unreaped(child: &mut Child) -> bool {
    let Ok(raw) = i32::try_from(child.id()) else {
        return false;
    };
    let Some(pid) = rustix::process::Pid::from_raw(raw) else {
        return false;
    };
    matches!(
        rustix::process::waitid(
            rustix::process::WaitId::Pid(pid),
            rustix::process::WaitIdOptions::EXITED
                | rustix::process::WaitIdOptions::NOHANG
                | rustix::process::WaitIdOptions::NOWAIT,
        ),
        Ok(Some(_))
    )
}

#[cfg(not(unix))]
fn child_exited_unreaped(_child: &mut Child) -> bool {
    false
}

/// On Unix, wait for the leader to exit without reaping it, kill the entire process group while
/// the leader's PID/PGID is still reserved, then reap the leader.
fn terminate_and_reap(
    child: &mut Child,
    grace: Duration,
    immediate_kill: bool,
) -> std::io::Result<std::process::ExitStatus> {
    #[cfg(unix)]
    {
        if !immediate_kill {
            let deadline = Instant::now() + grace;
            while !child_exited_unreaped(child) {
                let now = Instant::now();
                if now >= deadline {
                    break;
                }
                thread::sleep((deadline - now).min(POLL_INTERVAL));
            }
        }
        kill_process_group(child);
        child.wait()
    }
    #[cfg(not(unix))]
    {
        if immediate_kill {
            let _ = child.kill();
            return child.wait();
        }
        let deadline = Instant::now() + grace;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            let now = Instant::now();
            if now >= deadline {
                let _ = child.kill();
                return child.wait();
            }
            thread::sleep((deadline - now).min(POLL_INTERVAL));
        }
    }
}

fn kill_process_group(child: &mut Child) {
    #[cfg(unix)]
    {
        if let Ok(raw) = i32::try_from(child.id())
            && let Some(pgid) = rustix::process::Pid::from_raw(raw)
        {
            let _ = rustix::process::kill_process_group(pgid, rustix::process::Signal::KILL);
        }
    }
    let _ = child.kill();
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::mpsc;

    use serde_json::json;

    use super::*;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c").arg(script);
        cmd
    }

    fn test_init() -> Init {
        Init {
            host: "test-host".into(),
            host_version: "1.2.3".into(),
            settings: json!({"theme": "dark"}),
        }
    }

    fn collect_until_exit(
        rx: &mpsc::Receiver<ProcessEvent>,
        timeout: Duration,
    ) -> Vec<ProcessEvent> {
        let deadline = Instant::now() + timeout;
        let mut events = Vec::new();
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let ev = rx
                .recv_timeout(remaining)
                .expect("timed out waiting for Exited");
            let done = matches!(ev, ProcessEvent::Exited { .. });
            events.push(ev);
            if done {
                break;
            }
        }
        assert!(
            rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "received event after Exited"
        );
        events
    }

    #[test]
    fn ready_view_message_and_stderr_truncation() {
        let script = r#"
read init_line
printf '{"op":"ready","protocol":1}\n'
printf '{"op":"message","name":"init-echo","data":%s}\n' "$init_line"
printf '{"op":"view","surface":"main","ack":0,"root":{"kind":"text","value":"hello","bold":false,"color":null}}\n'
head -c 3000 /dev/zero | tr '\0' 'e' >&2
printf '\n' >&2
read msg_line
printf '{"op":"message","name":"got","data":%s}\n' "$msg_line"
printf '{"op":"view","surface":"main","ack":0,"root":null}\n'
"#;
        let (tx, rx) = mpsc::channel();
        let proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();

        let mut saw_ready = false;
        let mut saw_view = false;
        let mut saw_init_echo = false;
        let mut stderr_lines = Vec::new();
        while !(saw_ready && saw_view && saw_init_echo) {
            match rx.recv_timeout(Duration::from_secs(3)).unwrap() {
                ProcessEvent::Ready => saw_ready = true,
                ProcessEvent::View { surface, view } => {
                    assert_eq!(surface.as_ref(), "main");
                    assert!(view.is_some());
                    saw_view = true;
                }
                ProcessEvent::Message { name, data } if name == "init-echo" => {
                    assert_eq!(data["op"], "init");
                    assert_eq!(data["protocol"], 1);
                    assert_eq!(data["host"]["name"], "test-host");
                    assert_eq!(data["host"]["version"], "1.2.3");
                    assert_eq!(data["settings"]["theme"], "dark");
                    saw_init_echo = true;
                }
                ProcessEvent::Stderr(line) => stderr_lines.push(line),
                other => panic!("unexpected event before send: {other:?}"),
            }
        }

        proc.send(HostMessage::Message {
            name: "ping".into(),
            data: json!({"n": 42}),
        })
        .unwrap();

        let rest = collect_until_exit(&rx, Duration::from_secs(3));
        for ev in &rest {
            if let ProcessEvent::Stderr(line) = ev {
                stderr_lines.push(line.clone());
            }
        }
        assert!(rest.iter().any(|e| matches!(
            e,
            ProcessEvent::Message { name, data }
                if name == "got" && data["op"] == "message" && data["name"] == "ping" && data["data"]["n"] == 42
        )));
        assert!(rest.iter().any(|e| matches!(
            e,
            ProcessEvent::View { surface, view: None } if surface.as_ref() == "main"
        )));
        assert!(matches!(
            rest.last(),
            Some(ProcessEvent::Exited { error: None })
        ));
        assert_eq!(stderr_lines.len(), 1);
        assert_eq!(stderr_lines[0].len(), MAX_STDERR_LINE_BYTES);
    }

    #[test]
    fn oversized_line_ends_process() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
head -c 1048600 /dev/zero | tr '\0' 'a'
printf '\n'
"#;
        let (tx, rx) = mpsc::channel();
        let _proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();
        let events = collect_until_exit(&rx, Duration::from_secs(3));
        match events.last() {
            Some(ProcessEvent::Exited { error: Some(err) }) => {
                assert!(err.contains("exceeds"), "unexpected error: {err}");
            }
            other => panic!("expected oversized line Exited, got {other:?}"),
        }
    }

    #[test]
    fn slow_child_times_out_before_ready() {
        let (tx, rx) = mpsc::channel();
        let limits = ProcessLimits {
            ready_timeout: Duration::from_millis(200),
            ..ProcessLimits::default()
        };
        let _proc =
            ExtensionProcess::spawn_with_limits(sh("sleep 30"), test_init(), limits, move |ev| {
                let _ = tx.send(ev);
            })
            .unwrap();

        let events = collect_until_exit(&rx, Duration::from_secs(3));
        assert_eq!(events.len(), 1);
        match &events[0] {
            ProcessEvent::Exited { error: Some(err) } => {
                assert!(err.contains("ready"), "unexpected error: {err}");
            }
            other => panic!("expected timeout Exited, got {other:?}"),
        }
    }

    #[test]
    fn flood_stops_extension() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
i=0
while true; do
    i=$((i + 1))
    printf '{"op":"message","name":"spam","data":%d}\n' "$i"
done
"#;
        let (tx, rx) = mpsc::channel();
        let limits = ProcessLimits {
            flood_rate_per_sec: 100,
            flood_window: Duration::from_millis(500),
            ..ProcessLimits::default()
        };
        let _proc =
            ExtensionProcess::spawn_with_limits(sh(script), test_init(), limits, move |ev| {
                let _ = tx.send(ev);
            })
            .unwrap();

        let events = collect_until_exit(&rx, Duration::from_secs(4));
        match events.last() {
            Some(ProcessEvent::Exited { error: Some(err) }) => {
                assert!(err.contains("exceeded"), "unexpected error: {err}");
            }
            other => panic!("expected flood Exited, got {other:?}"),
        }
    }

    #[test]
    fn bad_json_and_protocol_mismatch_end_process() {
        for script in [
            r#"printf 'not json\n'"#,
            r#"printf '{"op":"ready","protocol":99}\n'"#,
            r#"printf '{"op":"ready","protocol":1}\n{"op":"unknown"}\n'"#,
            r#"printf '{"op":"ready","protocol":1}\n{"op":"view","surface":"main","ack":0,"root":{"kind":"button","id":"bad id","label":"x","disabled":false}}\n'"#,
        ] {
            let (tx, rx) = mpsc::channel();
            let _proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
                let _ = tx.send(ev);
            })
            .unwrap();
            let events = collect_until_exit(&rx, Duration::from_secs(3));
            assert!(
                matches!(events.last(), Some(ProcessEvent::Exited { error: Some(_) })),
                "expected error Exited for script {script}, got {events:?}"
            );
        }
    }

    #[test]
    fn crash_reports_nonzero_exit() {
        let (tx, rx) = mpsc::channel();
        let _proc = ExtensionProcess::spawn(
            sh(r#"printf '{"op":"ready","protocol":1}\n'; exit 7"#),
            test_init(),
            move |ev| {
                let _ = tx.send(ev);
            },
        )
        .unwrap();

        let events = collect_until_exit(&rx, Duration::from_secs(3));
        assert!(matches!(events.first(), Some(ProcessEvent::Ready)));
        match events.last() {
            Some(ProcessEvent::Exited { error: Some(err) }) => {
                assert!(err.contains("7"), "unexpected error: {err}");
            }
            other => panic!("expected crash Exited, got {other:?}"),
        }
    }

    #[test]
    fn shutdown_all_returns_once_children_ignoring_stdin_close_are_gone() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
printf '{"op":"message","name":"pid","data":%d}\n' "$$"
exec sleep 60
"#;
        let (tx, rx) = mpsc::channel();
        let processes: Vec<_> = (0..3)
            .map(|_| {
                let tx = tx.clone();
                ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
                    let _ = tx.send(ev);
                })
                .unwrap()
            })
            .collect();
        let mut pids = Vec::new();
        while pids.len() < processes.len() {
            if let ProcessEvent::Message { data, .. } =
                rx.recv_timeout(Duration::from_secs(3)).unwrap()
            {
                pids.push(data.as_i64().unwrap() as i32);
            }
        }

        let started = Instant::now();
        assert!(ExtensionProcess::shutdown_all(
            processes,
            Duration::from_secs(5)
        ));
        // One shared grace period, not one per process.
        assert!(
            started.elapsed() < Duration::from_millis(700),
            "took {:?}",
            started.elapsed()
        );
        for pid in pids {
            let pid = rustix::process::Pid::from_raw(pid).unwrap();
            assert!(rustix::process::test_kill_process(pid).is_err());
        }
    }

    #[test]
    fn flood_stops_as_soon_as_the_window_allowance_is_used() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
while true; do printf '{"op":"message","name":"spam","data":1}\n'; done
"#;
        let (tx, rx) = mpsc::channel();
        let _proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();
        let events = collect_until_exit(&rx, Duration::from_secs(4));
        assert!(matches!(
            events.last(),
            Some(ProcessEvent::Exited { error: Some(err) }) if err.contains("exceeded")
        ));
        assert!(events.len() <= 1002, "{} events", events.len());
    }

    #[test]
    fn drop_does_not_block_and_kills_child_ignoring_stdin_close() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
printf '{"op":"message","name":"pid","data":%d}\n' "$$"
trap '' HUP PIPE TERM
while true; do sleep 1; done
"#;
        let (tx, rx) = mpsc::channel();
        let proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();

        let mut pid = None;
        while pid.is_none() {
            match rx.recv_timeout(Duration::from_secs(3)).unwrap() {
                ProcessEvent::Message { name, data } if name == "pid" => {
                    pid = data.as_i64().map(|v| v as i32);
                }
                ProcessEvent::Ready => {}
                other => panic!("unexpected event: {other:?}"),
            }
        }
        let child_pid = rustix::process::Pid::from_raw(pid.unwrap()).unwrap();

        let started = Instant::now();
        drop(proc);
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "Drop blocked for {:?}",
            started.elapsed()
        );

        let events = collect_until_exit(&rx, Duration::from_secs(3));
        assert!(matches!(
            events.last(),
            Some(ProcessEvent::Exited { error: None })
        ));
        assert!(
            rustix::process::test_kill_process(child_pid).is_err(),
            "child process {child_pid:?} survived Drop"
        );
    }

    #[test]
    fn drop_kills_grandchild_process_group_on_unix() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
sleep 60 &
gc=$!
printf '{"op":"message","name":"gc","data":%d}\n' "$gc"
wait
"#;
        let (tx, rx) = mpsc::channel();
        let proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();

        let mut gc_pid = None;
        while gc_pid.is_none() {
            match rx.recv_timeout(Duration::from_secs(3)).unwrap() {
                ProcessEvent::Message { name, data } if name == "gc" => {
                    gc_pid = data.as_i64().map(|v| v as i32);
                }
                ProcessEvent::Ready => {}
                other => panic!("unexpected event: {other:?}"),
            }
        }
        let gc = rustix::process::Pid::from_raw(gc_pid.unwrap()).unwrap();
        assert!(rustix::process::test_kill_process(gc).is_ok());

        drop(proc);
        let events = collect_until_exit(&rx, Duration::from_secs(3));
        assert!(matches!(
            events.last(),
            Some(ProcessEvent::Exited { error: None })
        ));
        let deadline = Instant::now() + Duration::from_millis(500);
        while rustix::process::test_kill_process(gc).is_ok() {
            assert!(Instant::now() < deadline, "grandchild {gc:?} survived Drop");
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn view_coalescing_keeps_only_newest_for_same_surface() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
i=1
while [ "$i" -le 30 ]; do
    printf '{"op":"view","surface":"main","ack":%d,"root":{"kind":"text","value":"v%d","bold":false,"color":null}}\n' "$i" "$i"
    i=$((i + 1))
done
"#;
        let (tx, rx) = mpsc::channel();
        let _proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            if matches!(ev, ProcessEvent::View { .. }) {
                thread::sleep(Duration::from_millis(20));
            }
            let _ = tx.send(ev);
        })
        .unwrap();

        let events = collect_until_exit(&rx, Duration::from_secs(5));
        let acks: Vec<u64> = events
            .iter()
            .filter_map(|e| match e {
                ProcessEvent::View {
                    view: Some(view), ..
                } => Some(view.ack),
                _ => None,
            })
            .collect();
        assert!(!acks.is_empty());
        assert_eq!(acks.last().copied(), Some(30));
        assert!(
            acks.len() < 30,
            "expected coalesced views, received all {}: {acks:?}",
            acks.len()
        );
    }

    #[test]
    fn clean_exit_kills_background_grandchild_with_redirected_stdio() {
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
sleep 60 </dev/null >/dev/null 2>&1 &
gc=$!
printf '{"op":"message","name":"gc","data":%d}\n' "$gc"
exit 0
"#;
        let (tx, rx) = mpsc::channel();
        let _proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();

        let events = collect_until_exit(&rx, Duration::from_secs(3));
        assert!(matches!(
            events.last(),
            Some(ProcessEvent::Exited { error: None })
        ));
        let gc_pid = events
            .iter()
            .find_map(|e| match e {
                ProcessEvent::Message { name, data } if name == "gc" => {
                    data.as_i64().map(|v| v as i32)
                }
                _ => None,
            })
            .expect("missing grandchild pid");
        let gc = rustix::process::Pid::from_raw(gc_pid).unwrap();
        let deadline = Instant::now() + Duration::from_millis(500);
        while rustix::process::test_kill_process(gc).is_ok() {
            assert!(
                Instant::now() < deadline,
                "redirected grandchild {gc:?} survived clean exit"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn setsid_descendant_holding_stdout_still_yields_exited_with_no_trailing_events() {
        if !Command::new("/bin/sh")
            .arg("-c")
            .arg("command -v setsid >/dev/null 2>&1")
            .status()
            .is_ok_and(|s| s.success())
        {
            return;
        }
        let script = r#"
printf '{"op":"ready","protocol":1}\n'
setsid /bin/sh -c 'sleep 0.45; printf "{\"op\":\"message\",\"name\":\"late\",\"data\":1}\n"' </dev/null &
sid=$!
printf '{"op":"message","name":"sid","data":%d}\n' "$sid"
exit 0
"#;
        let (tx, rx) = mpsc::channel();
        let _proc = ExtensionProcess::spawn(sh(script), test_init(), move |ev| {
            let _ = tx.send(ev);
        })
        .unwrap();

        let started = Instant::now();
        let events = collect_until_exit(&rx, Duration::from_secs(3));
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "Exited waited too long for setsid descendant: {:?}",
            started.elapsed()
        );
        assert!(matches!(
            events.last(),
            Some(ProcessEvent::Exited { error: None })
        ));
        let sid_raw = events
            .iter()
            .find_map(|e| match e {
                ProcessEvent::Message { name, data } if name == "sid" => {
                    data.as_i64().map(|v| v as i32)
                }
                _ => None,
            })
            .expect("missing setsid descendant pid");
        let sid = rustix::process::Pid::from_raw(sid_raw).unwrap();
        assert!(
            rustix::process::test_kill_process(sid).is_ok(),
            "expected setsid descendant {sid:?} to still be alive holding stdout when Exited arrived"
        );
        // Nothing may arrive after Exited (and dispatcher has already exited).
        assert!(
            rx.recv_timeout(Duration::from_millis(600)).is_err(),
            "received event after Exited from setsid descendant"
        );
        let _ = rustix::process::kill_process_group(sid, rustix::process::Signal::KILL);
    }
}
