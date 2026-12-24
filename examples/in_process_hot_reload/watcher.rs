use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tui_lipan::CommandLink;

use super::spec::{SpecError, ViewSpec};

/// Default trailing-edge debounce for filesystem save bursts.
pub const DEFAULT_DEBOUNCE: Duration = Duration::from_millis(15);

/// Grace period for transient mid-write states (truncated/empty file or brief
/// `NotFound` during atomic delete-then-recreate saves) before reporting an error.
pub const DEFAULT_TRANSIENT_GRACE: Duration = Duration::from_millis(150);

/// Event delivered from the background spec watcher into the native component.
#[derive(Clone, Debug)]
pub enum WatchUpdate {
    Ready,
    Applied(Box<ReloadPayload>),
    Rejected(ReloadFailure),
}

#[derive(Clone, Debug)]
pub struct ReloadPayload {
    pub spec: ViewSpec,
    pub io_duration: Duration,
    pub parse_duration: Duration,
    pub byte_len: usize,
}

#[derive(Clone, Debug)]
pub struct ReloadFailure {
    pub error: SpecError,
    pub transient_retries: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WatchConfig {
    pub debounce: Duration,
    pub transient_grace: Duration,
}

impl Default for WatchConfig {
    fn default() -> Self {
        Self {
            debounce: DEFAULT_DEBOUNCE,
            transient_grace: DEFAULT_TRANSIENT_GRACE,
        }
    }
}

/// Active watcher backend name shown in telemetry.
pub fn watcher_backend_name() -> &'static str {
    #[cfg(feature = "file-tree-watch")]
    {
        "notify"
    }
    #[cfg(not(feature = "file-tree-watch"))]
    {
        "poll"
    }
}

/// Identify the last result shown by the component, including failed reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FileState {
    Contents(u64),
    Unreadable(io::ErrorKind),
}

fn read_spec(path: &Path) -> (FileState, io::Result<Vec<u8>>, Duration) {
    let start = Instant::now();
    let read = fs::read(path);
    let elapsed = start.elapsed();
    let state = match &read {
        Ok(bytes) => FileState::Contents(fingerprint(bytes)),
        Err(err) => FileState::Unreadable(err.kind()),
    };
    (state, read, elapsed)
}

/// Initial and manual loads report errors immediately, without a retry window.
pub fn load_spec_file(path: &Path) -> (FileState, Result<ReloadPayload, SpecError>) {
    let (state, read, duration) = read_spec(path);
    let result = parse_spec(path, read, duration).map_err(|err| match err {
        ReadFailure::Transient(error) | ReadFailure::Invalid(error) => error,
    });
    (state, result)
}

/// Stops the dedicated watcher thread when dropped with component state.
#[derive(Debug)]
pub struct WatcherStopHandle {
    stop: Arc<AtomicBool>,
}

impl WatcherStopHandle {
    pub fn new() -> (Self, Arc<AtomicBool>) {
        let stop = Arc::new(AtomicBool::new(false));
        (
            Self {
                stop: Arc::clone(&stop),
            },
            stop,
        )
    }
}

impl Drop for WatcherStopHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

/// Start a dedicated background watcher thread that pushes updates into `link`.
///
/// Using a dedicated thread avoids occupying a thread in the framework's shared
/// `TaskExecutor` pool and keeps automation idle between file saves while still
/// waking the native event loop immediately on `link.send_if_not_cancelled(...)`.
pub fn spawn_spec_watcher<Msg, F>(
    path: PathBuf,
    initial_state: FileState,
    config: WatchConfig,
    stop: Arc<AtomicBool>,
    link: CommandLink<Msg>,
    map_msg: F,
) -> io::Result<()>
where
    Msg: Send + 'static,
    F: Fn(WatchUpdate) -> Msg + Send + 'static,
{
    std::thread::Builder::new()
        .name("hot-reload-spec-watch".to_string())
        .spawn(move || {
            run_watcher_loop(path, initial_state, config, stop, link, map_msg);
        })?;
    Ok(())
}

enum ReadFailure {
    Transient(SpecError),
    Invalid(SpecError),
}

fn parse_spec(
    path: &Path,
    read: io::Result<Vec<u8>>,
    io_duration: Duration,
) -> Result<ReloadPayload, ReadFailure> {
    let bytes = read.map_err(|err| {
        let error = SpecError::io(format!("failed to read `{}`: {err}", path.display()));
        if err.kind() == io::ErrorKind::NotFound {
            ReadFailure::Transient(error)
        } else {
            ReadFailure::Invalid(error)
        }
    })?;
    if bytes.iter().all(|b| b.is_ascii_whitespace()) {
        return Err(ReadFailure::Transient(SpecError::syntax(
            "spec file is empty (mid-write truncation)",
        )));
    }

    let start = Instant::now();
    let text = std::str::from_utf8(&bytes).map_err(|err| {
        ReadFailure::Invalid(SpecError::syntax(format!(
            "spec file is not valid UTF-8: {err}"
        )))
    })?;
    let spec = serde_json::from_str::<ViewSpec>(text).map_err(|err| {
        if err.is_eof() {
            ReadFailure::Transient(SpecError::syntax(format!(
                "incomplete JSON (possible mid-write): {err}"
            )))
        } else {
            ReadFailure::Invalid(SpecError::syntax(format!("invalid JSON: {err}")))
        }
    })?;
    spec.validate().map_err(ReadFailure::Invalid)?;
    Ok(ReloadPayload {
        spec,
        io_duration,
        parse_duration: start.elapsed(),
        byte_len: bytes.len(),
    })
}

struct ReloadTracker {
    last_reported: FileState,
    transient_since: Option<Instant>,
    transient_retries: u32,
}

impl ReloadTracker {
    fn new(initial: FileState) -> Self {
        Self {
            last_reported: initial,
            transient_since: None,
            transient_retries: 0,
        }
    }

    fn evaluate(&mut self, path: &Path, grace: Duration) -> (Option<WatchUpdate>, bool) {
        let (state, read, duration) = read_spec(path);
        // Remember only published results. Returning to the last good bytes
        // after a rejection must apply them again to clear the error banner.
        let update = if self.last_reported == state {
            None
        } else {
            let update = match parse_spec(path, read, duration) {
                Ok(payload) => WatchUpdate::Applied(Box::new(payload)),
                Err(ReadFailure::Invalid(error)) => WatchUpdate::Rejected(ReloadFailure {
                    error,
                    transient_retries: 0,
                }),
                Err(ReadFailure::Transient(error)) => {
                    let now = Instant::now();
                    let started = *self.transient_since.get_or_insert(now);
                    self.transient_retries = self.transient_retries.saturating_add(1);
                    if now.saturating_duration_since(started) < grace {
                        return (None, true);
                    }
                    WatchUpdate::Rejected(ReloadFailure {
                        error,
                        transient_retries: self.transient_retries,
                    })
                }
            };
            self.last_reported = state;
            Some(update)
        };
        self.transient_since = None;
        self.transient_retries = 0;
        (update, false)
    }
}

#[cfg(feature = "file-tree-watch")]
fn run_watcher_loop<Msg, F>(
    path: PathBuf,
    initial_state: FileState,
    config: WatchConfig,
    stop: Arc<AtomicBool>,
    link: CommandLink<Msg>,
    map_msg: F,
) where
    Msg: Send + 'static,
    F: Fn(WatchUpdate) -> Msg + Send + 'static,
{
    use notify::{EventKind, RecursiveMode, Watcher};
    use std::sync::mpsc;

    let watch_dir = watch_parent_dir(&path);
    let target_name = path.file_name().map(|name| name.to_os_string());
    let (tx, rx) = mpsc::channel();
    let Ok(mut watcher) = notify::recommended_watcher(tx) else {
        run_poll_loop(path, initial_state, config, stop, link, map_msg);
        return;
    };
    if watcher
        .watch(&watch_dir, RecursiveMode::NonRecursive)
        .is_err()
    {
        run_poll_loop(path, initial_state, config, stop, link, map_msg);
        return;
    }

    let mut tracker = ReloadTracker::new(initial_state);
    let mut pending_due: Option<Instant> = None;
    let retry_step = config.debounce.max(Duration::from_millis(10));

    // Check once right after subscribing so edits that raced with startup are never lost.
    let (initial_update, needs_retry) = tracker.evaluate(&path, config.transient_grace);
    if needs_retry {
        pending_due = Some(Instant::now() + retry_step);
    }
    if let Some(update) = initial_update
        && !link.send_if_not_cancelled(map_msg(update))
    {
        return;
    }
    if !link.send_if_not_cancelled(map_msg(WatchUpdate::Ready)) {
        return;
    }

    while !stop.load(Ordering::Acquire) && !link.is_cancelled() {
        let timeout = match pending_due {
            Some(due) => due.saturating_duration_since(Instant::now()),
            None => Duration::from_millis(100),
        };

        match rx.recv_timeout(timeout) {
            Ok(Ok(event)) => {
                if event_matches_target(&event, target_name.as_deref()) {
                    pending_due = Some(Instant::now() + config.debounce);
                }
            }
            Ok(Err(err)) => {
                let failure = WatchUpdate::Rejected(ReloadFailure {
                    error: SpecError::io(format!("filesystem watcher error: {err}")),
                    transient_retries: 0,
                });
                if !link.send_if_not_cancelled(map_msg(failure)) {
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        while let Ok(Ok(event)) = rx.try_recv() {
            if event_matches_target(&event, target_name.as_deref()) {
                pending_due = Some(Instant::now() + config.debounce);
            }
        }

        if let Some(due) = pending_due
            && Instant::now() >= due
        {
            let (update, needs_retry) = tracker.evaluate(&path, config.transient_grace);
            if needs_retry {
                pending_due = Some(Instant::now() + retry_step);
            } else {
                pending_due = None;
            }
            if let Some(update) = update
                && !link.send_if_not_cancelled(map_msg(update))
            {
                break;
            }
        }
    }

    fn event_matches_target(event: &notify::Event, target_name: Option<&std::ffi::OsStr>) -> bool {
        if matches!(event.kind, EventKind::Access(_)) {
            return false;
        }
        target_name.is_none_or(|expected| {
            event.paths.is_empty()
                || event
                    .paths
                    .iter()
                    .any(|candidate| candidate.file_name() == Some(expected))
        })
    }
}

#[cfg(not(feature = "file-tree-watch"))]
fn run_watcher_loop<Msg, F>(
    path: PathBuf,
    initial_state: FileState,
    config: WatchConfig,
    stop: Arc<AtomicBool>,
    link: CommandLink<Msg>,
    map_msg: F,
) where
    Msg: Send + 'static,
    F: Fn(WatchUpdate) -> Msg + Send + 'static,
{
    run_poll_loop(path, initial_state, config, stop, link, map_msg);
}

fn run_poll_loop<Msg, F>(
    path: PathBuf,
    initial_state: FileState,
    config: WatchConfig,
    stop: Arc<AtomicBool>,
    link: CommandLink<Msg>,
    map_msg: F,
) where
    Msg: Send + 'static,
    F: Fn(WatchUpdate) -> Msg + Send + 'static,
{
    let interval = config.debounce.max(Duration::from_millis(15));
    let mut tracker = ReloadTracker::new(initial_state);

    // Check immediately against `initial_state` so edits during startup are never skipped.
    let (initial_update, _) = tracker.evaluate(&path, config.transient_grace);
    if let Some(update) = initial_update
        && !link.send_if_not_cancelled(map_msg(update))
    {
        return;
    }
    if !link.send_if_not_cancelled(map_msg(WatchUpdate::Ready)) {
        return;
    }

    while !stop.load(Ordering::Acquire) && !link.is_cancelled() {
        std::thread::sleep(interval);
        if stop.load(Ordering::Acquire) || link.is_cancelled() {
            break;
        }
        let (update, _) = tracker.evaluate(&path, config.transient_grace);
        if let Some(update) = update
            && !link.send_if_not_cancelled(map_msg(update))
        {
            break;
        }
    }
}

#[cfg(feature = "file-tree-watch")]
fn watch_parent_dir(path: &Path) -> PathBuf {
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

pub fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}
