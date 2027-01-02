//! One FIFO for blocking and queued input, independent of output callbacks and read credits.
use super::{Master, TerminalPty, TerminalPtyInner};
use lipan_pty::{CancellableMaster, Cancellation};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Write};
#[cfg(unix)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, mpsc};

const QUEUE_BYTES: usize = 16 * 1024 * 1024;
type Completion = Box<dyn FnOnce(io::Result<()>) + Send>;

struct Request {
    bytes: Box<[u8]>,
    complete: Completion,
}

pub(super) struct Writer {
    state: Mutex<State>,
    cancel: Cancellation,
}

struct State {
    // When pending is nonzero a single worker owns (or is about to take) the
    // master. It never holds this lock while waiting for the child to read.
    master: Option<CancellableMaster>,
    queue: VecDeque<Request>,
    pending: usize,
}

impl Writer {
    pub(super) fn new(master: &Master) -> io::Result<Self> {
        let writer = master.try_clone()?;
        #[cfg(unix)]
        let writer = writer.into_cancellable()?;
        Ok(Self {
            cancel: writer.cancellation(),
            state: Mutex::new(State {
                master: Some(writer),
                pending: 0,
                queue: VecDeque::new(),
            }),
        })
    }

    pub(super) fn stop(&self) -> io::Result<()> {
        self.cancel.cancel()
    }

    #[cfg(unix)]
    pub(super) fn handoff(&self, active: &AtomicBool) -> io::Result<()> {
        let mut state = self.state.lock().unwrap();
        if state.pending != 0 {
            return Err(ErrorKind::WouldBlock.into());
        }
        active.store(false, Ordering::Release);
        state.master.take();
        Ok(())
    }
}

impl TerminalPty {
    /// Write all bytes to the child, waiting for previously queued writes and
    /// the child to make room. Use [Self::queue_write] on a shared event loop.
    pub fn write(&self, bytes: &[u8]) -> io::Result<()> {
        let wait = self.submit(bytes, false, || {
            let (sender, receiver) = mpsc::channel();
            (
                Box::new(move |result| {
                    let _ = sender.send(result);
                }),
                receiver,
            )
        })?;
        match wait {
            Some(receiver) => receiver.recv().map_err(|_| ErrorKind::BrokenPipe)?,
            None => Ok(()),
        }
    }

    /// Accept input in order without waiting for the child to read. A full
    /// queue returns [ErrorKind::WouldBlock] without writing any of the input.
    /// This does not report later failures. For delivery use [Self::queue_write_with].
    pub fn queue_write(&self, bytes: &[u8]) -> io::Result<()> {
        self.queue_write_with(bytes, |_| {}).map(|_| ())
    }

    /// Accept input and report when the PTY has received every byte.
    ///
    /// * `Ok(true)` means the write finished inline. There is no callback.
    /// * `Ok(false)` means a worker calls `complete` once with the result.
    ///   It can run before this call returns. Keep it nonblocking and never
    ///   wait for another write from inside it.
    /// * `Err` means there is no callback. [ErrorKind::WouldBlock] rejects
    ///   the entire request if it would exceed 16 MiB of pending input per
    ///   PTY. Other failures may follow a partial write.
    pub fn queue_write_with(
        &self,
        bytes: &[u8],
        complete: impl FnOnce(io::Result<()>) + Send + 'static,
    ) -> io::Result<bool> {
        self.submit(bytes, true, || (Box::new(complete), ()))
            .map(|deferred| deferred.is_none())
    }

    // Only the deferred path needs an owned buffer, callback or reply channel.
    fn submit<T>(
        &self,
        bytes: &[u8],
        queued: bool,
        defer: impl FnOnce() -> (Completion, T),
    ) -> io::Result<Option<T>> {
        let mut state = self.inner.writer.state.lock().unwrap();
        if !self.inner.active.load(Ordering::Acquire) {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        if bytes.is_empty() {
            return Ok(None);
        }
        if queued && charge(bytes) > QUEUE_BYTES.saturating_sub(state.pending) {
            return Err(ErrorKind::WouldBlock.into());
        }
        #[cfg(unix)]
        let mut rest = bytes;
        #[cfg(windows)]
        let rest = bytes;
        if state.pending == 0 {
            // Try interactive input inline. A bulk paste typically needs
            // several PTY transfers, so leave the first one to the worker
            // too and avoid a partial write on the event loop.
            #[cfg(unix)]
            if bytes.len() <= super::INITIAL_READ_BUFFER_SIZE {
                self.inner.pending_input.before_write(bytes);
                let master = state.master.as_mut().unwrap();
                loop {
                    match master.try_write(bytes) {
                        Ok(0) => return Err(ErrorKind::WriteZero.into()),
                        Ok(n) if n == bytes.len() => return Ok(None),
                        Ok(n) => rest = &bytes[n..],
                        Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                        Err(err) if err.kind() == ErrorKind::WouldBlock => {}
                        Err(err) => return Err(err),
                    }
                    break;
                }
            }
            let inner = self.inner.clone();
            // The thread must acquire this lock before consuming the first request.
            if let Err(err) = schedule(inner) {
                if rest.len() == bytes.len() {
                    return Err(io::Error::other(err));
                }
                // The terminal already received a prefix. A caller must not
                // interpret a thread creation failure as safe to retry.
                drop(state);
                let (complete, reply) = defer();
                complete(Err(io::Error::other(err)));
                return Ok(Some(reply));
            }
        }
        let (complete, reply) = defer();
        state.pending += charge(rest);
        state.queue.push_back(Request {
            bytes: rest.into(),
            complete,
        });
        Ok(Some(reply))
    }
}

// Even a single key needs a queue slot and possibly a callback. Account for
// these slots so a stopped reader cannot accumulate millions of allocations.
fn charge(bytes: &[u8]) -> usize {
    bytes.len().max(size_of::<Request>())
}

// One parked worker serves successive bursts across terminals. A worker
// waiting on a child cannot take another terminal's work, so simultaneous
// stalls get independent workers. Only one remains once the queues drain.
fn schedule(mut inner: Arc<TerminalPtyInner>) -> io::Result<()> {
    static IDLE: Mutex<Option<mpsc::Sender<Arc<TerminalPtyInner>>>> = Mutex::new(None);
    if let Some(worker) = IDLE.lock().unwrap().take() {
        return worker.send(inner).map_err(|_| ErrorKind::BrokenPipe.into());
    }
    std::thread::Builder::new().spawn(move || {
        let (sender, receiver) = mpsc::channel();
        loop {
            drain(inner);
            let mut slot = IDLE.lock().unwrap();
            if slot.is_some() {
                return;
            }
            *slot = Some(sender.clone());
            drop(slot);
            inner = receiver.recv().unwrap();
        }
    })?;
    Ok(())
}

fn drain(inner: Arc<TerminalPtyInner>) {
    let writer = &inner.writer;
    let mut state = writer.state.lock().unwrap();
    let mut master = state.master.take().unwrap();
    loop {
        let Some(request) = state.queue.pop_front() else {
            state.master = Some(master);
            return;
        };
        drop(state);
        let result = master.write_all(&request.bytes);
        // Keep the worker responsible until completion has been published.
        // A later inline write must never overtake a deferred callback.
        // The application owns the callback. A panic in it must not
        // strand the master or the callers waiting on subsequent writes.
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            (request.complete)(result);
        }));
        state = writer.state.lock().unwrap();
        state.pending -= charge(&request.bytes);
    }
}
