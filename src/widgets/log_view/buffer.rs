use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

/// Severity level for a log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LogLevel {
    /// Very verbose diagnostic information.
    Trace,
    /// Debug-level information.
    Debug,
    /// Informational message.
    Info,
    /// Warning message.
    Warn,
    /// Error message.
    Error,
}

impl LogLevel {
    /// Uppercase label used by the default renderer.
    pub fn label(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// One log line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogEntry {
    /// Log severity.
    pub level: LogLevel,
    /// Line text.
    pub message: Arc<str>,
}

impl LogEntry {
    /// Create a new log entry.
    pub fn new(level: LogLevel, message: impl Into<Arc<str>>) -> Self {
        Self {
            level,
            message: message.into(),
        }
    }

    /// Convenience constructor for `INFO`.
    pub fn info(message: impl Into<Arc<str>>) -> Self {
        Self::new(LogLevel::Info, message)
    }

    /// Convenience constructor for `WARN`.
    pub fn warn(message: impl Into<Arc<str>>) -> Self {
        Self::new(LogLevel::Warn, message)
    }

    /// Convenience constructor for `ERROR`.
    pub fn error(message: impl Into<Arc<str>>) -> Self {
        Self::new(LogLevel::Error, message)
    }
}

/// Identity of a row in a streaming log, independent of filtering and eviction.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct LogEntryId {
    /// Process-local stream generation. Creating, cloning or clearing a buffer starts a generation.
    pub generation: usize,
    /// Zero-based entry number within the stream.
    pub number: u64,
}

fn next_generation() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Debug, Default)]
pub(super) struct Source {
    pub entries: Arc<[LogEntry]>,
    pub first: Option<LogEntryId>,
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.first == other.first
            && self.entries.len() == other.entries.len()
            && (self.first.is_some()
                || Arc::ptr_eq(&self.entries, &other.entries)
                || self.entries == other.entries)
    }
}

impl Source {
    pub fn id(&self, index: usize) -> Option<LogEntryId> {
        let first = self.first?;
        Some(LogEntryId {
            number: first.number + index as u64,
            ..first
        })
    }

    /// Number of old entries evicted and offset of the new tail, for a forward stream update.
    pub fn delta(&self, next: &Self) -> Option<(usize, usize)> {
        let (old, new) = (self.first?, next.first?);
        let end = old.number + self.entries.len() as u64;
        if old.generation != new.generation
            || new.number < old.number
            || new.number + (next.entries.len() as u64) < end
        {
            return None;
        }
        let retained = end.saturating_sub(new.number) as usize;
        Some((self.entries.len() - retained, retained))
    }
}

/// Bounded store for streaming logs. Use [`super::LogView::buffer`] to retain row identity.
#[derive(Debug)]
pub struct LogBuffer {
    entries: VecDeque<LogEntry>,
    capacity: usize,
    generation: usize,
    next: u64,
    snapshot: OnceLock<Arc<[LogEntry]>>,
    frozen: Option<Source>,
}

impl Clone for LogBuffer {
    fn clone(&self) -> Self {
        // Independent writers must never claim the same sequence number in one generation.
        let generation = next_generation();
        let mut frozen = self.frozen.clone();
        if let Some(first) = frozen.as_mut().and_then(|s| s.first.as_mut()) {
            first.generation = generation;
        }
        Self {
            entries: self.entries.clone(),
            capacity: self.capacity,
            generation,
            next: self.next,
            snapshot: self.snapshot.clone(),
            frozen,
        }
    }
}

impl LogBuffer {
    /// Create a new bounded log buffer.
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: capacity.max(1),
            generation: next_generation(),
            next: 0,
            snapshot: OnceLock::new(),
            frozen: None,
        }
    }

    /// Return the configured max number of entries.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Return the number of currently retained entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the buffer has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Push one log entry, dropping the oldest one when full.
    pub fn push(&mut self, entry: LogEntry) {
        self.snapshot.take();
        if self.entries.len() == self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(entry);
        self.next += 1;
    }

    /// Extend with multiple entries.
    pub fn extend<I>(&mut self, entries: I)
    where
        I: IntoIterator<Item = LogEntry>,
    {
        for entry in entries {
            self.push(entry);
        }
    }

    /// Clear both live and frozen contents. A paused buffer stays paused.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.generation = next_generation();
        self.next = 0;
        self.snapshot.take();
        self.frozen = self.paused().then(|| self.live());
    }

    /// Freeze the displayed slice while the live ring continues to accept entries.
    pub fn set_paused(&mut self, paused: bool) {
        if paused != self.paused() {
            self.frozen = paused.then(|| self.live());
        }
    }

    /// Returns current pause state.
    pub fn paused(&self) -> bool {
        self.frozen.is_some()
    }

    fn live(&self) -> Source {
        Source {
            entries: self
                .snapshot
                .get_or_init(|| self.entries.iter().cloned().collect())
                .clone(),
            first: Some(LogEntryId {
                generation: self.generation,
                number: self.next - self.len() as u64,
            }),
        }
    }

    pub(super) fn source(&self) -> Source {
        self.frozen.clone().unwrap_or_else(|| self.live())
    }

    /// Share the visible entries. Unchanged snapshots reuse the same allocation.
    pub fn snapshot(&self) -> Arc<[LogEntry]> {
        self.source().entries
    }

    /// Look up the stream identity at an index in the current snapshot.
    pub fn entry_id(&self, index: usize) -> Option<LogEntryId> {
        let source = self.source();
        source.entries.get(index)?;
        source.id(index)
    }
}
