//! Descriptor operations shared by the inline and fullscreen readers.
#![allow(unsafe_code)]
use crate::app::input::pixel_mouse;
use std::fs::{File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::sync::Mutex;
use std::time::Duration;

pub(crate) fn wake_pipe() -> io::Result<(UnixStream, UnixStream)> {
    let (reader, writer) = UnixStream::pair()?;
    reader.set_nonblocking(true)?;
    writer.set_nonblocking(true)?;
    Ok((reader, writer))
}

pub(crate) fn open_terminal_input() -> io::Result<File> {
    // A private file description: O_NONBLOCK reaches neither the shell
    // nor our own terminal writes. A read restarted after a job-control
    // stop must not block if the shell has already consumed the input.
    let terminal = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open("/dev/tty")?;
    if let Ok(size) = window_size(&terminal) {
        pixel_mouse::note_window_size(size.columns, size.rows, Some(size.width), Some(size.height));
    }
    Ok(terminal)
}

/// Open a blocking descriptor only when a host query actually writes.
/// The reader holds its handoff lock here. Taking stdout's lock as well
/// could deadlock against a panic hook pausing input while holding stdout.
#[derive(Default)]
pub(crate) struct QueryWriter(Option<File>);

impl Write for QueryWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let file = match &mut self.0 {
            Some(file) => file,
            None => self
                .0
                .insert(OpenOptions::new().write(true).open("/dev/tty")?),
        };
        file.write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        // File is unbuffered.
        Ok(())
    }
}

/// Raw mode belongs to the terminal, across the runner, temporary cursor
/// queries, handoff and the panic hook. Keep the very descriptor we changed
/// so even redirecting stdin cannot move the restore to a different tty.
static RAW: Mutex<Option<(File, libc::termios)>> = Mutex::new(None);

fn attributes(tty: &File) -> io::Result<libc::termios> {
    // SAFETY: zero is a valid initial value for the termios out-parameter.
    let mut mode = unsafe { std::mem::zeroed() };
    // SAFETY: tty stays open and mode is writable for this call.
    if unsafe { libc::tcgetattr(tty.as_raw_fd(), &mut mode) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(mode)
}

fn apply(tty: &File, mode: &libc::termios) -> io::Result<()> {
    // SAFETY: the saved attributes came from this still-open terminal.
    if unsafe { libc::tcsetattr(tty.as_raw_fd(), libc::TCSANOW, mode) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn is_raw_mode_enabled() -> bool {
    RAW.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

pub(crate) fn enable_raw_mode() -> io::Result<()> {
    let mut saved = RAW.lock().unwrap_or_else(|e| e.into_inner());
    if saved.is_none() {
        let stdin = io::stdin();
        let tty = if stdin.is_terminal() {
            File::from(stdin.as_fd().try_clone_to_owned()?)
        } else {
            OpenOptions::new().read(true).write(true).open("/dev/tty")?
        };
        let original = attributes(&tty)?;
        let mut mode = original;
        // SAFETY: mode is an initialized, exclusively held termios.
        unsafe {
            libc::cfmakeraw(&mut mode);
        }
        apply(&tty, &mode)?;
        *saved = Some((tty, original));
    }
    Ok(())
}

pub(crate) fn disable_raw_mode() -> io::Result<()> {
    let mut saved = RAW.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((tty, original)) = saved.as_ref() {
        apply(tty, original)?;
        *saved = None;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct WindowSize {
    pub(crate) columns: u16,
    pub(crate) rows: u16,
    pub(crate) width: u16,
    pub(crate) height: u16,
}

pub(crate) fn host_window_size() -> io::Result<WindowSize> {
    match File::open("/dev/tty") {
        Ok(tty) => window_size(&tty),
        Err(_) => window_size(&io::stdout()),
    }
}

pub(crate) fn size() -> io::Result<(u16, u16)> {
    // Keep the subshell fallback where neither /dev/tty nor stdout answers.
    fn tput(cap: &str) -> Option<u16> {
        let output = std::process::Command::new("tput").arg(cap).output().ok()?;
        let n = std::str::from_utf8(&output.stdout)
            .ok()?
            .trim()
            .parse()
            .ok()?;
        (n > 0).then_some(n)
    }
    match host_window_size() {
        Ok(s) => Ok((s.columns, s.rows)),
        Err(err) => tput("cols").zip(tput("lines")).ok_or(err),
    }
}

/// The reader can ask the terminal it already holds, without reopening it on every read.
pub(crate) fn window_size(terminal: &impl AsRawFd) -> io::Result<WindowSize> {
    // SAFETY: `winsize` is plain integers, for which all-zero is a valid value.
    let mut size: libc::winsize = unsafe { std::mem::zeroed() };
    // The request's integer type differs between libcs, hence `.into()`.
    #[allow(clippy::useless_conversion)]
    // SAFETY: `TIOCGWINSZ` writes one `winsize` through the pointer, which outlives the call.
    if unsafe { libc::ioctl(terminal.as_raw_fd(), libc::TIOCGWINSZ.into(), &mut size) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(WindowSize {
        rows: size.ws_row,
        columns: size.ws_col,
        width: size.ws_xpixel,
        height: size.ws_ypixel,
    })
}

/// A `SIGWINCH` handler that writes to a pipe, registered for as long as this lives.
///
/// The handler chains with any other the process installs through `signal-hook`, so it takes the
/// signal from no one. Signals that arrive while the reader is paused wait in the pipe, and the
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
        let (reader, writer) = wake_pipe()?;
        let id = signal_hook::low_level::pipe::register(signal, writer)?;
        Ok(Self { reader, id })
    }

    /// Consume a batch of resize signals before checking the size.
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
pub(crate) struct InputReady {
    pub(crate) terminal: bool,
    pub(crate) wake: bool,
    pub(crate) resized: bool,
}

pub(crate) fn drain_wake(wake_reader: &mut UnixStream) -> io::Result<()> {
    drain_pipe(wake_reader, "input wake channel closed")
}

/// Consume a bounded batch so continuous writes cannot keep the reader
/// from the tty. A closed pipe is an error because it stays ready.
fn drain_pipe(reader: &mut UnixStream, closed: &'static str) -> io::Result<()> {
    let mut buffer = [0; 64];
    loop {
        match reader.read(&mut buffer) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::BrokenPipe, closed)),
            Ok(_) => return Ok(()),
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
) -> io::Result<InputReady> {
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
            "terminal input polling failed",
        ));
    }
    let ready = |descriptor: &libc::pollfd| {
        result > 0 && descriptor.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0
    };
    Ok(InputReady {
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
) -> io::Result<InputReady> {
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
    Ok(InputReady {
        terminal: result > 0 && unsafe { libc::FD_ISSET(terminal_fd, &read_fds) },
        wake: result > 0 && unsafe { libc::FD_ISSET(wake_fd, &read_fds) },
        resized: result > 0
            && resize_signal.is_some_and(|fd| unsafe { libc::FD_ISSET(fd, &read_fds) }),
    })
}

pub(crate) const ESCAPE_DISAMBIGUATION: Duration = Duration::from_millis(10);

#[cfg(all(test, target_os = "linux"))]
#[test]
fn nested_raw_mode_and_panic_cleanup_restore_the_pty() {
    use crate::app::context::SurfaceMode;
    use crate::backend::host_input::pty_test::{child_report, run_on_pty};

    if let Some(report) = child_report() {
        report.line("ready", 1);
        let tty = File::open("/dev/tty").unwrap();
        let state = || {
            let mode = attributes(&tty).unwrap();
            (
                mode.c_iflag,
                mode.c_oflag,
                mode.c_cflag,
                mode.c_lflag,
                mode.c_cc,
            )
        };
        let original = state();
        crossterm::terminal::enable_raw_mode().unwrap();
        let expected = state();
        crossterm::terminal::disable_raw_mode().unwrap();

        enable_raw_mode().unwrap();
        enable_raw_mode().unwrap();
        report.line("raw", state() == expected && expected != original);
        crate::backend::restore_terminal_on_panic(SurfaceMode::Fullscreen, false, false);
        report.line("restored", state() == original && !is_raw_mode_enabled());

        enable_raw_mode().unwrap();
        disable_raw_mode().unwrap();
        disable_raw_mode().unwrap();
        report.line("resumed", state() == original);
        return;
    }
    let report = run_on_pty(
        "backend::unix_input::tty::nested_raw_mode_and_panic_cleanup_restore_the_pty",
        |master| master,
    );
    for key in ["raw", "restored", "resumed"] {
        assert_eq!(report[key], "true", "{key}");
    }
}
