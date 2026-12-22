use std::sync::{Arc, OnceLock};

use super::ring::Ring;
use crate::utils::next_generation;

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

#[derive(Clone, Debug)]
pub(super) enum Entries {
    Slice(Arc<[LogEntry]>),
    Ring(Arc<Ring<LogEntry>>),
}

impl Entries {
    pub fn len(&self) -> usize {
        match self {
            Self::Slice(entries) => entries.len(),
            Self::Ring(entries) => entries.len(),
        }
    }

    pub fn get(&self, index: usize) -> Option<&LogEntry> {
        match self {
            Self::Slice(entries) => entries.get(index),
            Self::Ring(entries) => entries.get(index),
        }
    }

    pub fn to_vec(&self) -> Vec<LogEntry> {
        match self {
            Self::Slice(entries) => entries.to_vec(),
            Self::Ring(entries) => entries.iter().cloned().collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Source {
    pub entries: Entries,
    /// Identity of the first entry in a stream.
    pub first: Option<LogEntryId>,
}

impl Default for Source {
    fn default() -> Self {
        Self::from(Arc::default())
    }
}

impl From<Arc<[LogEntry]>> for Source {
    fn from(entries: Arc<[LogEntry]>) -> Self {
        Self {
            entries: Entries::Slice(entries),
            first: None,
        }
    }
}

impl PartialEq for Source {
    fn eq(&self, other: &Self) -> bool {
        self.first == other.first
            && match (&self.entries, &other.entries) {
                (Entries::Slice(a), Entries::Slice(b)) => Arc::ptr_eq(a, b) || a == b,
                (a, b) => a.len() == b.len(),
            }
    }
}

impl Source {
    /// Number of the first entry. Entries outside a stream count from zero.
    pub fn start(&self) -> u64 {
        self.first.map_or(0, |first| first.number)
    }

    pub fn end(&self) -> u64 {
        self.start() + self.entries.len() as u64
    }

    pub fn index(&self, number: u64) -> Option<usize> {
        let index = usize::try_from(number.checked_sub(self.start())?).ok()?;
        (index < self.entries.len()).then_some(index)
    }

    pub fn id(&self, index: usize) -> Option<LogEntryId> {
        let first = self.first?;
        Some(LogEntryId {
            number: first.number + index as u64,
            ..first
        })
    }

    /// Number of the first entry this source has not seen, if `next` continues its stream.
    pub fn tail_in(&self, next: &Self) -> Option<u64> {
        let (old, new) = (self.first?, next.first?);
        (old.generation == new.generation && new.number >= old.number && next.end() >= self.end())
            .then(|| self.end().max(new.number))
    }
}

/// Bounded store for streaming logs. Use [`super::LogView::buffer`] to retain row identity.
#[derive(Debug)]
pub struct LogBuffer {
    entries: Arc<Ring<LogEntry>>,
    capacity: usize,
    generation: usize,
    next: u64,
    /// The visible entries in one slice, built when an application asks for it.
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
            entries: Arc::default(),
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
        self.len() == 0
    }

    /// Push one log entry, dropping the oldest one when full.
    pub fn push(&mut self, entry: LogEntry) {
        if !self.paused() {
            self.snapshot.take();
        }
        let entries = Arc::make_mut(&mut self.entries);
        if entries.len() == self.capacity {
            entries.pop_front();
        }
        entries.push(entry);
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
        self.entries = Arc::default();
        self.generation = next_generation();
        self.next = 0;
        self.snapshot.take();
        self.frozen = self.paused().then(|| self.live());
    }

    /// Freeze the displayed entries while the live ring continues to accept entries.
    pub fn set_paused(&mut self, paused: bool) {
        if paused != self.paused() {
            let before = self.frozen.take();
            if paused {
                self.frozen = Some(self.live());
            } else if before != Some(self.live()) {
                self.snapshot.take();
            }
        }
    }

    /// Returns current pause state.
    pub fn paused(&self) -> bool {
        self.frozen.is_some()
    }

    fn live(&self) -> Source {
        Source {
            entries: Entries::Ring(self.entries.clone()),
            first: Some(LogEntryId {
                generation: self.generation,
                number: self.next - self.len() as u64,
            }),
        }
    }

    pub(super) fn source(&self) -> Source {
        self.frozen.clone().unwrap_or_else(|| self.live())
    }

    /// Copy the visible entries into one slice. Later calls reuse it until the entries change.
    ///
    /// [`LogView::buffer`](super::LogView::buffer) shares the entries without this copy.
    pub fn snapshot(&self) -> Arc<[LogEntry]> {
        self.snapshot
            .get_or_init(|| self.source().entries.to_vec().into())
            .clone()
    }

    /// Look up the stream identity at an index in the current snapshot.
    pub fn entry_id(&self, index: usize) -> Option<LogEntryId> {
        let source = self.source();
        source.entries.get(index)?;
        source.id(index)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_log_releases_evicted_text_and_keeps_an_unchanged_slice() {
        let mut logs = LogBuffer::new(2);
        let text: Arc<str> = "old".into();
        logs.push(LogEntry::info(text.clone()));
        logs.push(LogEntry::info("b"));
        logs.push(LogEntry::info("c"));
        logs.push(LogEntry::info("d"));
        assert_eq!(Arc::strong_count(&text), 1);

        let before = logs.snapshot();
        logs.set_paused(true);
        logs.set_paused(false);
        assert!(Arc::ptr_eq(&before, &logs.snapshot()));
        logs.set_paused(true);
        logs.push(LogEntry::info("e"));
        assert!(Arc::ptr_eq(&before, &logs.snapshot()));
        logs.set_paused(false);
        assert_eq!(&*logs.snapshot()[1].message, "e");
    }
}
