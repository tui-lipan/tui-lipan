//! One sleeping waiter for Linux PTY children. The pidfd only reports
//! readiness. The Child still owns the exit status, even if a concurrent
//! hangup has already reaped the process.
use super::*;
use std::collections::HashMap;

struct Reaper {
    queue: OwnedFd,
    children: HashMap<RawFd, (OwnedFd, ChildWaiter)>,
}

// Adding a pidfd to epoll also wakes the waiter if the child has already
// exited. Hold the lock through insertion so that event cannot get lost.
static REAPER: Mutex<Option<Reaper>> = Mutex::new(None);

pub(super) fn watch(waiter: ChildWaiter) {
    let pid = waiter.child.id();
    // SAFETY: pidfd_open takes a PID and flags, with no pointer arguments.
    // Open before returning the PTY to the caller, while this PID is reserved.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd >= 0 {
        // SAFETY: pidfd_open returned a fresh, close-on-exec descriptor.
        let pidfd = unsafe { OwnedFd::from_raw_fd(fd as RawFd) };
        let mut slot = REAPER.lock().unwrap();
        if slot.is_none() {
            *slot = Reaper::start();
        }
        if let Some(reaper) = slot.as_mut() {
            let fd = pidfd.as_raw_fd();
            let mut event = libc::epoll_event {
                events: (libc::EPOLLIN | libc::EPOLLONESHOT) as u32,
                u64: fd as u64,
            };
            // SAFETY: both descriptors and the event are live for the call.
            if unsafe {
                libc::epoll_ctl(
                    reaper.queue.as_raw_fd(),
                    libc::EPOLL_CTL_ADD,
                    fd,
                    &mut event,
                )
            } == 0
            {
                reaper.children.insert(fd, (pidfd, waiter));
                return;
            }
        }
    }
    // Older kernels and sandboxes may not support pidfds.
    waiter.start_thread();
}

impl Reaper {
    fn start() -> Option<Self> {
        // SAFETY: epoll_create1 takes only flags.
        let fd = unsafe { libc::epoll_create1(libc::EPOLL_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        // SAFETY: epoll_create1 returned a fresh descriptor.
        let queue = unsafe { OwnedFd::from_raw_fd(fd) };
        std::thread::Builder::new().spawn(Self::run).ok()?;
        Some(Self {
            queue,
            children: HashMap::new(),
        })
    }

    fn run() {
        loop {
            let fd = {
                let mut slot = REAPER.lock().unwrap();
                let reaper = slot.as_ref().unwrap();
                if reaper.children.is_empty() {
                    *slot = None;
                    return;
                }
                reaper.queue.as_raw_fd()
            };
            let mut events = [libc::epoll_event { events: 0, u64: 0 }; 32];
            // SAFETY: only this thread drops the queue. The array has space for
            // exactly the number of events passed here.
            let count =
                unsafe { libc::epoll_wait(fd, events.as_mut_ptr(), events.len() as i32, -1) };
            if count < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                let reaper = REAPER.lock().unwrap().take().unwrap();
                for (_, waiter) in reaper.children.into_values() {
                    waiter.start_thread();
                }
                return;
            }
            for event in &events[..count as usize] {
                let fd = event.u64 as RawFd;
                let (_, waiter) = REAPER
                    .lock()
                    .unwrap()
                    .as_mut()
                    .unwrap()
                    .children
                    .remove(&fd)
                    .unwrap();
                waiter.wait(true);
            }
        }
    }
}
