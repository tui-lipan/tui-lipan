//! The thread behind [`WatchedFile::watch`](super::WatchedFile::watch).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use super::{
    FileChange, FileRead, FileState, Latest, Loaded, Parser, Signal, WatchedFileError, lock,
};

const MIN_POLL_INTERVAL: Duration = Duration::from_millis(15);
const MIN_RETRY_INTERVAL: Duration = Duration::from_millis(10);

pub(super) struct Watch<T> {
    pub(super) path: PathBuf,
    pub(super) parse: Parser<T>,
    pub(super) debounce: Duration,
    pub(super) retry_for: Duration,
    pub(super) latest: Arc<Mutex<Latest>>,
}

/// A load that keeps failing but is still within the retry window.
struct Failing {
    state: FileState,
    error: WatchedFileError,
    since: Instant,
}

enum Check {
    Settled,
    Retry,
    Disconnected,
}

impl<T: Send + 'static> Watch<T> {
    pub(super) fn spawn(
        self,
        signals: mpsc::Sender<Signal>,
        inbox: mpsc::Receiver<Signal>,
        send: impl Fn(FileChange<T>) -> bool + Send + Sync + 'static,
    ) {
        let send = Arc::new(send);
        let path = self.path.clone();
        let latest = Arc::clone(&self.latest);
        let thread_send = Arc::clone(&send);
        let spawned = std::thread::Builder::new()
            .name("tui-lipan-watched-file".to_owned())
            .spawn(move || self.run(signals, &inbox, &*thread_send));
        if let Err(err) = spawned {
            let state = FileState::Unreadable(err.kind());
            let sequence = lock(&latest).publish(state);
            send(FileChange {
                latest,
                sequence,
                loaded: Err(WatchedFileError {
                    path,
                    source: Arc::new(err),
                    retries: 0,
                }),
            });
        }
    }

    fn run(
        self,
        signals: mpsc::Sender<Signal>,
        inbox: &mpsc::Receiver<Signal>,
        send: &impl Fn(FileChange<T>) -> bool,
    ) {
        let mut notifications = Notifications::start(&self.path, signals);
        let mut failing = None;
        // Check right after subscribing, so an edit made during startup is not missed.
        let mut due = Some(Instant::now());
        loop {
            let signal = match due {
                Some(due) => {
                    match inbox.recv_timeout(due.saturating_duration_since(Instant::now())) {
                        Ok(signal) => Some(signal),
                        Err(mpsc::RecvTimeoutError::Timeout) => None,
                        Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                None => match inbox.recv() {
                    Ok(signal) => Some(signal),
                    Err(mpsc::RecvError) => return,
                },
            };
            match signal {
                Some(Signal::Stop) => return,
                #[cfg(any(feature = "file-tree-watch", feature = "theme-reload"))]
                Some(Signal::File(event)) => {
                    match (event, &mut notifications) {
                        (Ok(event), Some(active)) => {
                            if active.concerns_file(&event) {
                                due = Some(Instant::now() + self.debounce);
                            }
                        }
                        // Notifications stopped being reliable, so poll from here on.
                        (Err(_), _) => {
                            notifications = None;
                            due = Some(Instant::now());
                        }
                        (Ok(_), None) => {}
                    }
                    continue;
                }
                None => {}
            }

            if notifications
                .as_mut()
                .is_some_and(|active| !active.refresh())
            {
                notifications = None;
            }
            due = match self.check(&mut failing, send) {
                Check::Settled if notifications.is_some() => None,
                Check::Settled => Some(Instant::now() + self.debounce.max(MIN_POLL_INTERVAL)),
                Check::Retry => Some(Instant::now() + self.debounce.max(MIN_RETRY_INTERVAL)),
                Check::Disconnected => return,
            };
        }
    }

    fn check(&self, failing: &mut Option<Failing>, send: &impl Fn(FileChange<T>) -> bool) -> Check {
        let (sequence, reported) = {
            let latest = lock(&self.latest);
            (latest.sequence, latest.state)
        };
        let read = FileRead::new(&self.path);
        let state = read.state;
        if reported == Some(state) {
            *failing = None;
            return Check::Settled;
        }

        let previous = failing.take();
        let since = previous.as_ref().map(|failing| failing.since);
        let retries = previous
            .as_ref()
            .map_or(0, |failing| failing.error.retries + 1);
        let mut loaded: Loaded<T> = match previous {
            // The contents that failed last time would only fail again.
            Some(previous) if previous.state == state => Err(previous.error),
            _ => read.parse(&self.path, &self.parse),
        };
        if let Err(error) = &mut loaded {
            error.retries = retries;
            let since = since.unwrap_or_else(Instant::now);
            if since.elapsed() < self.retry_for {
                *failing = Some(Failing {
                    state,
                    error: error.clone(),
                    since,
                });
                return Check::Retry;
            }
        }

        let sequence = {
            let mut latest = lock(&self.latest);
            if latest.sequence != sequence {
                // `load` ran since this read and may have seen newer contents.
                return Check::Retry;
            }
            latest.publish(state)
        };
        let change = FileChange {
            latest: Arc::clone(&self.latest),
            sequence,
            loaded,
        };
        if send(change) {
            Check::Settled
        } else {
            Check::Disconnected
        }
    }
}

#[cfg(any(feature = "file-tree-watch", feature = "theme-reload"))]
struct Notifications {
    watcher: super::path_watcher::PathWatcher,
    path_changed: bool,
}

#[cfg(any(feature = "file-tree-watch", feature = "theme-reload"))]
impl Notifications {
    fn start(path: &Path, signals: mpsc::Sender<Signal>) -> Option<Self> {
        let watcher = super::path_watcher::PathWatcher::new(path, move |event| {
            let _ = signals.send(Signal::File(event));
        })
        .ok()?;
        Some(Self {
            watcher,
            path_changed: false,
        })
    }

    fn concerns_file(&mut self, event: &notify::Event) -> bool {
        use super::path_watcher::PathChange;

        let change = self.watcher.change(event);
        self.path_changed |= change == Some(PathChange::Structure);
        change.is_some() || event.need_rescan()
    }

    /// Returns whether notifications still cover the whole path.
    fn refresh(&mut self) -> bool {
        self.watcher.refresh(std::mem::take(&mut self.path_changed))
    }
}

/// Never constructed: without a notification backend the thread polls.
#[cfg(not(any(feature = "file-tree-watch", feature = "theme-reload")))]
enum Notifications {}

#[cfg(not(any(feature = "file-tree-watch", feature = "theme-reload")))]
impl Notifications {
    fn start(_path: &Path, _signals: mpsc::Sender<Signal>) -> Option<Self> {
        None
    }

    fn refresh(&mut self) -> bool {
        match *self {}
    }
}
