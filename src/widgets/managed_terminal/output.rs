//! A program's output on its way from the thread that reads it.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// How much may wait to be taken. It is taken whole, so this is also what one update parses.
pub(super) const LIMIT: usize = 64 * 1024;

/// Output that was read and not yet taken. Reading waits while there is much of it.
#[derive(Default)]
pub(super) struct Output {
    waiting: Mutex<Waiting>,
    taken: Condvar,
}

#[derive(Default)]
struct Waiting {
    bytes: Vec<u8>,
    closed: bool,
}

impl Output {
    pub(super) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    /// Add what was read, once there is room. Returns whether someone has to be told: nothing was
    /// waiting before.
    pub(super) fn push(&self, read: &[u8]) -> bool {
        let mut waiting = self.lock();
        while waiting.bytes.len() >= LIMIT && !waiting.closed {
            waiting = self
                .taken
                .wait(waiting)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if waiting.closed {
            return false;
        }
        let tell = waiting.bytes.is_empty();
        waiting.bytes.extend_from_slice(read);
        tell && !read.is_empty()
    }

    /// Take what is waiting, into `spare`.
    pub(super) fn take(&self, spare: &mut Vec<u8>) {
        spare.clear();
        std::mem::swap(&mut self.lock().bytes, spare);
        self.taken.notify_one();
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The taking end. What is read after it is gone is dropped, and nothing waits for it.
#[derive(Default)]
pub(super) struct Taker(Arc<Output>);

impl Taker {
    pub(super) fn output(&self) -> Arc<Output> {
        self.0.clone()
    }
}

impl std::ops::Deref for Taker {
    type Target = Output;

    fn deref(&self) -> &Output {
        &self.0
    }
}

impl Drop for Taker {
    fn drop(&mut self) {
        self.0.lock().closed = true;
        self.0.taken.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_reader_waits_for_room_and_nothing_is_lost_or_moved() {
        let taker = Taker::default();
        let output = taker.output();
        let done = Arc::new(AtomicBool::new(false));
        let (finished, sent) = (done.clone(), 4 * LIMIT);
        let reader = std::thread::spawn(move || {
            let bytes: Vec<u8> = (0..sent).map(|at| (at % 251) as u8).collect();
            for read in bytes.chunks(1000) {
                output.push(read);
            }
            finished.store(true, Ordering::SeqCst);
            bytes
        });
        while taker.lock().bytes.len() < LIMIT {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(5));
        assert!(!done.load(Ordering::SeqCst));
        let (mut all, mut part) = (Vec::new(), Vec::new());
        while all.len() < sent {
            taker.take(&mut part);
            assert!(part.len() < LIMIT + 1000);
            all.extend_from_slice(&part);
        }
        assert!(reader.join().unwrap() == all);
    }

    #[test]
    fn it_is_told_once_until_taken_and_a_reader_is_let_go_when_the_taker_is_gone() {
        let taker = Taker::default();
        let output = taker.output();
        assert!(output.push(b"a"));
        assert!(!output.push(b"b"));
        let mut part = Vec::new();
        taker.take(&mut part);
        assert_eq!(part, b"ab");
        assert!(output.push(&[0; LIMIT]));
        let reader = std::thread::spawn(move || output.push(b"c"));
        drop(taker);
        assert!(!reader.join().unwrap());
    }
}
