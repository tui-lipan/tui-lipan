//! Descriptor operations shared by synchronous inline input and the fullscreen worker.
#![allow(unsafe_code)]
use crate::app::input::pixel_mouse;
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::time::Duration;

pub(crate) fn worker_wake_pipe() -> io::Result<(UnixStream, UnixStream)> {
    let (reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    Ok((reader, writer))
}

pub(crate) fn open_terminal_input() -> io::Result<File> {
    let terminal = OpenOptions::new().read(true).write(true).open("/dev/tty")?;
    if let Ok(size) = window_size(&terminal) {
        pixel_mouse::note_window_size(size.columns, size.rows, Some(size.width), Some(size.height));
    }
    Ok(terminal)
}

/// One `read` with `O_NONBLOCK` set for its duration only. The worker opened
/// this description itself, so the flag reaches nobody else, and the worker's
/// own writes stay blocking.
pub(crate) fn read_nonblocking(
    terminal: &mut (impl Read + AsRawFd),
    bytes: &mut [u8],
) -> io::Result<usize> {
    let fd = terminal.as_raw_fd();
    // SAFETY: `fcntl` with `F_GETFL`/`F_SETFL` takes no pointers.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || flags & libc::O_NONBLOCK != 0 {
        return terminal.read(bytes);
    }
    // SAFETY: as above.
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return terminal.read(bytes);
    }
    let read = terminal.read(bytes);
    // SAFETY: as above.
    unsafe { libc::fcntl(fd, libc::F_SETFL, flags) };
    read
}

/// The host's size, asked of the terminal this worker already holds.
///
/// `crossterm::terminal::window_size` answers the same question by opening `/dev/tty`, asking, and
/// closing it again, which cost more than everything else a read of pointer motion did.
pub(crate) fn window_size(terminal: &impl AsRawFd) -> io::Result<crossterm::terminal::WindowSize> {
    // SAFETY: `winsize` is plain integers, for which all-zero is a valid value.
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // The request's integer type differs between libcs, hence `.into()`.
    #[allow(clippy::useless_conversion)]
    // SAFETY: `TIOCGWINSZ` writes one `winsize` through the pointer, which outlives the call.
    if unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCGWINSZ.into(), &mut size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(crossterm::terminal::WindowSize {
        rows: size.ws_row,
        columns: size.ws_col,
        width: size.ws_xpixel,
        height: size.ws_ypixel,
    })
}

/// A `SIGWINCH` handler that writes to a pipe, registered for as long as this lives.
///
/// The handler chains with any other the process installs through `signal-hook`, so it takes the
/// signal from no one. Signals that arrive while the worker is paused wait in the pipe, and the
/// size is checked once it resumes.
pub(crate) struct ResizeSignal {
    pub(crate) reader: UnixStream,
    id: signal_hook::SigId,
}

impl ResizeSignal {
    pub(crate) fn register() -> io::Result<Self> {
        Self::register_for(signal_hook::consts::SIGWINCH)
    }

    pub(crate) fn register_for(signal: libc::c_int) -> io::Result<Self> {
        let (reader, writer) = worker_wake_pipe()?;
        let id = signal_hook::low_level::pipe::register(signal, writer)?;
        Ok(Self { reader, id })
    }

    /// Empty the pipe so the next poll waits for the next signal.
    pub(crate) fn drain(&mut self) -> io::Result<()> {
        drain_pipe(&mut self.reader, "resize signal pipe closed")
    }
}

impl Drop for ResizeSignal {
    fn drop(&mut self) {
        // Dropping the handler closes the pipe's write end.
        signal_hook::low_level::unregister(self.id);
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WorkerReady {
    pub(crate) terminal: bool,
    pub(crate) wake: bool,
    pub(crate) resized: bool,
}

pub(crate) fn drain_worker_wake(wake_reader: &mut UnixStream) -> io::Result<()> {
    drain_pipe(wake_reader, "input worker wake channel closed")
}

/// Read a nonblocking wake pipe until it is empty. A closed pipe is an error: it would stay ready.
fn drain_pipe(reader: &mut UnixStream, closed: &'static str) -> io::Result<()> {
    let mut buffer = [0; 64];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::BrokenPipe, closed)),
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn poll_terminal_input(
    terminal: &impl AsRawFd,
    wake_reader: &impl AsRawFd,
    resize_signal: Option<RawFd>,
    timeout: Duration,
) -> io::Result<WorkerReady> {
    let mut descriptors = [
        libc::pollfd {
            fd: terminal.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: wake_reader.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        // `poll` skips a negative descriptor and reports nothing for it.
        libc::pollfd {
            fd: resize_signal.unwrap_or(-1),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    // Rounded up: `poll` counts whole milliseconds, and truncating a wait for a deadline less than
    // one away turns it into a busy loop until the deadline passes.
    let timeout = timeout.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128) as i32;
    let result = unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as _, timeout) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    if descriptors
        .iter()
        .any(|fd| fd.revents & libc::POLLNVAL != 0)
    {
        return Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "input worker polling failed",
        ));
    }
    let ready = |descriptor: &libc::pollfd| {
        result > 0 && descriptor.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
    };
    Ok(WorkerReady {
        terminal: ready(&descriptors[0]),
        wake: ready(&descriptors[1]),
        resized: ready(&descriptors[2]),
    })
}

#[cfg(target_os = "macos")]
pub(crate) fn poll_terminal_input(
    terminal: &impl AsRawFd,
    wake_reader: &impl AsRawFd,
    resize_signal: Option<RawFd>,
    timeout: Duration,
) -> io::Result<WorkerReady> {
    let terminal_fd = terminal.as_raw_fd();
    let wake_fd = wake_reader.as_raw_fd();
    let mut read_fds = unsafe { std::mem::zeroed::<libc::fd_set>() };
    unsafe {
        libc::FD_ZERO(&mut read_fds);
        libc::FD_SET(terminal_fd, &mut read_fds);
        libc::FD_SET(wake_fd, &mut read_fds);
        if let Some(resize_fd) = resize_signal {
            libc::FD_SET(resize_fd, &mut read_fds);
        }
    }
    let mut timeout = libc::timeval {
        tv_sec: timeout.as_secs().min(libc::time_t::MAX as u64) as libc::time_t,
        tv_usec: timeout.subsec_micros() as libc::suseconds_t,
    };
    let result = unsafe {
        libc::select(
            terminal_fd.max(wake_fd).max(resize_signal.unwrap_or(-1)) + 1,
            &mut read_fds,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut timeout,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(WorkerReady {
        terminal: result > 0 && unsafe { libc::FD_ISSET(terminal_fd, &read_fds) },
        wake: result > 0 && unsafe { libc::FD_ISSET(wake_fd, &read_fds) },
        resized: result > 0
            && resize_signal.is_some_and(|fd| unsafe { libc::FD_ISSET(fd, &read_fds) }),
    })
}

pub(crate) const ESCAPE_DISAMBIGUATION: Duration = Duration::from_millis(10);
