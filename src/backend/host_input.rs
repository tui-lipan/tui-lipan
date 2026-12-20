//! Reading the host terminal from the UI thread.
//!
//! Unix inline reads, handoff drains and cursor queries share one reader. Fullscreen input
//! has its own reader with the same decoder and descriptor operations. Both treat EOF as a
//! hang-up, including when the PTY master closes between polling and reading.
//! Windows console input does not go through that loop and keeps crossterm.

use std::io;
use std::time::Duration;

use crate::host::HostEvent;

/// One step of reading the host terminal.
pub(crate) enum HostRead {
    Input(HostEvent),
    /// The host announced a theme change.
    #[cfg(unix)]
    ThemeRefresh,
    /// Nothing arrived within the wait, or what arrived is not input.
    Quiet,
    /// The terminal has gone. Nothing will ever arrive.
    #[cfg(unix)]
    HungUp,
}

#[cfg(unix)]
pub(crate) use imp::{InlineHostReader, is_hang_up};

#[cfg(unix)]
mod imp {
    use std::collections::VecDeque;
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::HostRead;
    use crate::app::input::pixel_mouse;
    use crate::backend::unix_input::{Decoder, Report, tty::*};
    use crate::host::{HostEvent, HostSize};

    static REGISTERED: Mutex<Option<Reader>> = Mutex::new(None);

    pub(crate) fn is_hang_up(err: &io::Error) -> bool {
        err.kind() == io::ErrorKind::UnexpectedEof || err.raw_os_error() == Some(libc::EIO)
    }

    /// The waker never locks the reader. A read may be holding its lock while waiting for us.
    pub(crate) struct InlineHostReader {
        wake: Arc<UnixStream>,
    }

    impl InlineHostReader {
        pub(crate) fn start() -> io::Result<Self> {
            let mut reader = Reader::open()?;
            reader.feed(&crate::style::startup_input::take());
            reader.settle();
            let wake = Arc::clone(&reader.writer);
            *REGISTERED.lock().unwrap_or_else(|e| e.into_inner()) = Some(reader);
            Ok(Self { wake })
        }
        pub(crate) fn waker(&self) -> Option<impl Fn() + Send + Sync + 'static> {
            let wake = Arc::clone(&self.wake);
            Some(move || {
                let _ = (&*wake).write(&[1]);
            })
        }
        pub(crate) fn read(&self, wait: Duration) -> io::Result<HostRead> {
            with_reader(|reader| {
                if reader.hung_up && reader.pending.is_empty() {
                    std::thread::sleep(wait.min(Duration::from_millis(50)));
                    return Ok(HostRead::Quiet);
                }
                reader.read(wait)
            })
        }
    }

    impl Drop for InlineHostReader {
        fn drop(&mut self) {
            *REGISTERED.lock().unwrap_or_else(|e| e.into_inner()) = None;
        }
    }

    fn with_reader<T>(f: impl FnOnce(&mut Reader) -> io::Result<T>) -> io::Result<T> {
        let mut reader = REGISTERED.lock().unwrap_or_else(|e| e.into_inner());
        match reader.as_mut() {
            Some(reader) => f(reader),
            None => f(&mut Reader::open()?),
        }
    }

    struct Reader {
        terminal: File,
        wake: UnixStream,
        writer: Arc<UnixStream>,
        resize: Option<ResizeSignal>,
        decoder: Decoder,
        pending: VecDeque<HostEvent>,
        cursor: Option<(u16, u16)>,
        escape_deadline: Option<Instant>,
        hung_up: bool,
    }

    impl Reader {
        fn open() -> io::Result<Self> {
            let (wake, writer) = wake_pipe()?;
            Ok(Self {
                terminal: open_terminal_input()?,
                wake,
                writer: Arc::new(writer),
                resize: ResizeSignal::register().ok(),
                decoder: Decoder::default(),
                pending: VecDeque::new(),
                cursor: None,
                escape_deadline: None,
                hung_up: false,
            })
        }

        fn feed(&mut self, bytes: &[u8]) {
            for &byte in bytes {
                match self.decoder.advance(byte) {
                    Some(Report::Host(event)) => self.pending.push_back(event),
                    Some(Report::Cursor(x, y)) => self.cursor = Some((x, y)),
                    _ => {}
                }
            }
            self.escape_deadline =
                (!self.decoder.at_input_boundary()).then(|| Instant::now() + ESCAPE_DISAMBIGUATION);
        }

        fn settle(&mut self) {
            if let Some(key) = self.decoder.settle() {
                self.pending.push_back(key);
            }
            self.escape_deadline = None;
        }

        fn read(&mut self, wait: Duration) -> io::Result<HostRead> {
            if self.pending.is_empty() {
                self.wait(wait, false)?;
            }
            Ok(match self.pending.pop_front() {
                Some(HostEvent::ColorScheme(_)) => HostRead::ThemeRefresh,
                Some(event) => HostRead::Input(event),
                None if self.hung_up => HostRead::HungUp,
                None => HostRead::Quiet,
            })
        }

        // Cursor queries leave all input in the queue, including keys in the same read as the
        // reply. A zero-duration drain still polls the descriptor once.
        fn wait(&mut self, wait: Duration, cursor_only: bool) -> io::Result<()> {
            let deadline = Instant::now() + wait;
            while !self.hung_up {
                let until = self.escape_deadline.map_or(deadline, |t| t.min(deadline));
                let ready = match poll_terminal_input(
                    &self.terminal,
                    &self.wake,
                    self.resize.as_ref().map(|s| s.reader.as_raw_fd()),
                    until.saturating_duration_since(Instant::now()),
                ) {
                    Ok(ready) => ready,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => InputReady::default(),
                    Err(err) => return Err(err),
                };
                if ready.wake {
                    drain_wake(&mut self.wake)?;
                }
                if ready.resized
                    && let Some(signal) = &mut self.resize
                {
                    signal.drain()?;
                    if let Ok(size) = window_size(&self.terminal) {
                        pixel_mouse::note_window_size(
                            size.columns,
                            size.rows,
                            Some(size.width),
                            Some(size.height),
                        );
                        self.pending
                            .push_back(HostEvent::Resize(HostSize::new(size.columns, size.rows)));
                    }
                }
                if ready.terminal {
                    let mut bytes = [0; 1024];
                    match self.terminal.read(&mut bytes) {
                        Ok(0) => self.hung_up = true,
                        Ok(n) => self.feed(&bytes[..n]),
                        Err(err) if is_hang_up(&err) => self.hung_up = true,
                        Err(err)
                            if matches!(
                                err.kind(),
                                io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                            ) => {}
                        Err(err) => return Err(err),
                    }
                }
                let now = Instant::now();
                if self.escape_deadline.is_some_and(|t| t <= now) {
                    self.settle();
                }
                if now >= deadline
                    || (cursor_only && self.cursor.is_some())
                    || (!cursor_only && (ready.wake || !self.pending.is_empty()))
                {
                    break;
                }
            }
            Ok(())
        }
    }

    pub(crate) fn read_host_event(wait: Duration) -> io::Result<HostRead> {
        with_reader(|reader| reader.read(wait))
    }

    pub(crate) fn cursor_position(timeout: Duration) -> io::Result<Option<(u16, u16)>> {
        let was_raw = is_raw_mode_enabled();
        if !was_raw {
            enable_raw_mode()?;
        }
        let position = with_reader(|reader| {
            if reader.hung_up {
                return Ok(None);
            }
            reader.cursor = None;
            let mut out = io::stdout().lock();
            out.write_all(b"\x1b[6n")?;
            out.flush()?;
            drop(out);
            reader.wait(timeout, true)?;
            Ok(reader.cursor.take())
        });
        if !was_raw {
            let _ = disable_raw_mode();
        }
        position
    }
}

#[cfg(not(unix))]
mod imp {
    use std::io;
    use std::time::Duration;

    use crossterm::event;

    use crate::app::input::convert::crossterm_events::host_event;

    use super::HostRead;

    pub(crate) fn read_host_event(wait: Duration) -> io::Result<HostRead> {
        Ok(if event::poll(wait)? {
            HostRead::Input(host_event(event::read()?))
        } else {
            HostRead::Quiet
        })
    }

    /// Windows reports the cursor through the console API, not by reading input.
    pub(crate) fn cursor_position(_timeout: Duration) -> io::Result<Option<(u16, u16)>> {
        Ok(crossterm::cursor::position().ok())
    }
}

/// Read the next host event, waiting at most `wait` for one.
pub(crate) fn read_host_event(wait: Duration) -> io::Result<HostRead> {
    imp::read_host_event(wait)
}

/// Where the cursor is, asked without risking crossterm's reader.
pub(crate) fn cursor_position(timeout: Duration) -> io::Result<Option<(u16, u16)>> {
    imp::cursor_position(timeout)
}

/// Run a test body in a child process whose controlling terminal is a pty, then hang that terminal
/// up while the child is blocked reading it.
///
/// The child is this same test binary re-running one test by name. It ignores `SIGHUP`, so what
/// ends its reads is end-of-file on the tty, not the signal. It writes `key=value` lines to a report
/// file; the parent waits for `ready`, closes the pty master, and collects the report.
#[cfg(all(test, target_os = "linux"))]
#[allow(unsafe_code)]
pub(crate) mod pty_test {
    use std::collections::HashMap;
    use std::ffi::CStr;
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    const CHILD_ENV: &str = "TUI_LIPAN_PTY_CHILD_REPORT";

    /// Read what a pty child writes until `wanted` appears in it.
    #[cfg(any(feature = "terminal-core", feature = "image"))]
    pub(crate) fn read_child_until(
        terminal: &mut std::fs::File,
        output: &mut Vec<u8>,
        wanted: &[u8],
    ) {
        use std::io::Read;
        use std::os::fd::AsRawFd;

        let deadline = Instant::now() + Duration::from_secs(10);
        while !output.windows(wanted.len()).any(|bytes| bytes == wanted) {
            assert!(
                Instant::now() < deadline,
                "the child never wrote {wanted:?}"
            );
            let mut poll = libc::pollfd {
                fd: terminal.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: one valid descriptor, bounded wait.
            if unsafe { libc::poll(&mut poll, 1, 50) } > 0 {
                let mut buffer = [0; 4096];
                let count = terminal.read(&mut buffer).expect("read the child");
                output.extend_from_slice(&buffer[..count]);
            }
        }
    }

    /// The report file when running as the child, `None` when running as the parent.
    pub(crate) fn child_report() -> Option<Report> {
        let path = std::env::var_os(CHILD_ENV)?;
        // SAFETY: plain signal disposition change in a single-purpose child process.
        unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) };
        Some(Report(PathBuf::from(path)))
    }

    pub(crate) struct Report(PathBuf);

    impl Report {
        pub(crate) fn line(&self, key: &str, value: impl std::fmt::Display) {
            if let Ok(mut file) = OpenOptions::new().append(true).create(true).open(&self.0) {
                let _ = writeln!(file, "{key}={value}");
            }
        }
    }

    /// CPU time this process has used so far, user and system together.
    pub(crate) fn cpu_time() -> Duration {
        let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
        // SAFETY: `usage` is a valid out-pointer.
        unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
        let tv = |t: libc::timeval| {
            Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64)
        };
        tv(usage.ru_utime) + tv(usage.ru_stime)
    }

    /// Run `test_name` (its path without the crate name) as a child on a fresh pty, close the
    /// master once the child reports `ready`, and return the child's report.
    pub(crate) fn run_and_hang_up(test_name: &str) -> HashMap<String, String> {
        run_on_pty(test_name, |master| {
            // Give the child time to block inside its read, then take the terminal away.
            std::thread::sleep(Duration::from_millis(300));
            drop(master);
        })
    }

    /// Type ordinary text after the child is ready, checking that no all-key mode was enabled.
    pub(crate) fn run_with_text(test_name: &str, text: &str) -> HashMap<String, String> {
        use std::io::Read;
        use std::os::fd::AsRawFd;

        run_on_pty(test_name, |master| {
            let mut terminal = std::fs::File::from(master);
            let mut output = Vec::new();
            let mut poll = libc::pollfd {
                fd: terminal.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            };
            // SAFETY: poll points to one valid descriptor; the bounded wait drains ready output.
            while unsafe { libc::poll(&mut poll, 1, 20) } > 0 {
                let mut buffer = [0; 4096];
                let count = terminal.read(&mut buffer).expect("read terminal modes");
                if count == 0 {
                    break;
                }
                output.extend_from_slice(&buffer[..count]);
            }
            assert!(
                !output.windows(6).any(|bytes| bytes == b"\x1b[>31u"),
                "inline reporting must leave the terminal in ordinary text mode"
            );
            terminal
                .write_all(text.as_bytes())
                .expect("type inline text");
            // Keep the master open until the child consumes the text.
            terminal
        })
    }

    /// A new pty pair: the master, and the slave opened without becoming anyone's terminal.
    pub(crate) fn open_pty() -> (OwnedFd, std::fs::File) {
        // SAFETY: straightforward pty allocation; every return value is checked.
        let master = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
        assert!(master >= 0, "posix_openpt failed");
        // SAFETY: `master` was just opened and is owned here.
        let master = unsafe { OwnedFd::from_raw_fd(master) };
        let raw_master = std::os::fd::AsRawFd::as_raw_fd(&master);
        assert_eq!(unsafe { libc::grantpt(raw_master) }, 0, "grantpt failed");
        assert_eq!(unsafe { libc::unlockpt(raw_master) }, 0, "unlockpt failed");
        let mut name = [0 as libc::c_char; 128];
        assert_eq!(
            unsafe { libc::ptsname_r(raw_master, name.as_mut_ptr(), name.len()) },
            0,
            "ptsname_r failed"
        );
        let slave_path = unsafe { CStr::from_ptr(name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(&slave_path)
            .expect("open pty slave");
        (master, slave)
    }

    pub(crate) fn run_on_pty<T>(
        test_name: &str,
        interact: impl FnOnce(OwnedFd) -> T,
    ) -> HashMap<String, String> {
        run_on_pty_with(test_name, |_| {}, interact)
    }

    pub(crate) fn run_on_pty_with<T>(
        test_name: &str,
        configure: impl FnOnce(&mut Command),
        interact: impl FnOnce(OwnedFd) -> T,
    ) -> HashMap<String, String> {
        let (master, slave) = open_pty();

        static NEXT: AtomicU64 = AtomicU64::new(0);
        let report = std::env::temp_dir().join(format!(
            "tui-lipan-pty-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_file(&report);

        let mut command = Command::new(std::env::current_exe().expect("test binary path"));
        command
            .args([test_name, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_ENV, &report)
            .stdin(Stdio::from(slave.try_clone().expect("dup slave")))
            .stdout(Stdio::from(slave.try_clone().expect("dup slave")))
            .stderr(Stdio::from(slave));
        configure(&mut command);
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = command.spawn().expect("spawn pty child");

        let wait_for = |predicate: &dyn Fn(&str) -> bool, limit: Duration| {
            let deadline = Instant::now() + limit;
            while Instant::now() < deadline {
                if fs::read_to_string(&report).is_ok_and(|text| predicate(&text)) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            false
        };
        if !wait_for(&|text| text.contains("ready="), Duration::from_secs(20)) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("pty child never became ready");
        }
        let _terminal = interact(master);

        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if child.try_wait().expect("wait for pty child").is_some() {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                let text = fs::read_to_string(&report).unwrap_or_default();
                panic!("pty child did not finish after its terminal hung up; report:\n{text}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let text = fs::read_to_string(&report).unwrap_or_default();
        let _ = fs::remove_file(&report);
        text.lines()
            .filter_map(|line| line.split_once('='))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::{Duration, Instant};

    use super::pty_test::{child_report, cpu_time, run_and_hang_up};
    use super::{HostRead, InlineHostReader, cursor_position};

    fn test_path(name: &str) -> String {
        let module = module_path!();
        let module = module.split_once("::").map_or(module, |(_, rest)| rest);
        format!("{module}::{name}")
    }

    #[test]
    fn cursor_queries_keep_keys_on_both_sides_of_the_reply() {
        if let Some(report) = child_report() {
            let reader = InlineHostReader::start().unwrap();
            crate::backend::unix_input::tty::enable_raw_mode().unwrap();
            report.line("ready", 1);
            let position = cursor_position(Duration::from_secs(3)).unwrap();
            report.line("position", position == Some((8, 6)));
            for label in ["first", "second"] {
                let Ok(HostRead::Input(crate::host::HostEvent::Key(key))) =
                    reader.read(Duration::from_secs(1))
                else {
                    panic!("lost key")
                };
                report.line(label, format!("{:?}", key.code));
            }
            return;
        }
        let report = super::pty_test::run_with_text(
            &test_path("cursor_queries_keep_keys_on_both_sides_of_the_reply"),
            "ł\x1b[7;9R\x1b[A",
        );
        assert_eq!(report["position"], "true");
        assert_eq!(report["first"], "Char('ł')");
        assert_eq!(report["second"], "Up");
    }

    #[test]
    fn a_wake_ends_an_inline_read_from_another_thread() {
        if let Some(report) = child_report() {
            let reader = InlineHostReader::start().expect("open inline reader");
            let wake = reader.waker().expect("a registered reader");
            let waking = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                wake();
            });
            let started = Instant::now();
            let read = reader.read(Duration::from_secs(10));
            report.line("quiet", matches!(read, Ok(HostRead::Quiet)));
            report.line("woken", started.elapsed() < Duration::from_secs(5));
            waking.join().expect("waking thread");
            report.line("ready", 1);
            return;
        }
        let report = run_and_hang_up(&test_path("a_wake_ends_an_inline_read_from_another_thread"));
        assert_eq!(report.get("quiet").map(String::as_str), Some("true"));
        assert_eq!(report.get("woken").map(String::as_str), Some("true"));
    }

    #[test]
    fn inline_reader_reports_a_hang_up_instead_of_spinning() {
        if let Some(report) = child_report() {
            let reader = InlineHostReader::start().expect("open inline reader");
            report.line("ready", 1);
            let started = Instant::now();
            loop {
                match reader.read(Duration::from_millis(200)) {
                    Ok(HostRead::HungUp) => break,
                    Ok(_) if started.elapsed() < Duration::from_secs(10) => {}
                    Ok(_) => {
                        report.line("error", "no hang-up within 10s");
                        return;
                    }
                    Err(err) => {
                        report.line("error", err);
                        return;
                    }
                }
            }
            report.line("hung_up", 1);
            let cpu_before = cpu_time();
            let quiet_started = Instant::now();
            while quiet_started.elapsed() < Duration::from_millis(500) {
                let _ = reader.read(Duration::from_millis(50));
            }
            report.line("cpu_ms", (cpu_time() - cpu_before).as_millis());
            report.line("done", 1);
            return;
        }

        let report = run_and_hang_up(&test_path(
            "inline_reader_reports_a_hang_up_instead_of_spinning",
        ));
        assert_eq!(report.get("error"), None, "{report:?}");
        assert_eq!(
            report.get("hung_up").map(String::as_str),
            Some("1"),
            "{report:?}"
        );
        let cpu_ms: u64 = report["cpu_ms"].parse().unwrap();
        assert!(
            cpu_ms < 100,
            "reading after the hang-up used {cpu_ms}ms of CPU in 500ms"
        );
    }

    #[test]
    fn a_cursor_query_gives_up_when_the_terminal_hangs_up_mid_wait() {
        if let Some(report) = child_report() {
            report.line("ready", 1);
            let started = Instant::now();
            let cpu_before = cpu_time();
            // Nothing answers: the parent never reads the query, and closes the terminal instead.
            let position = cursor_position(Duration::from_secs(10));
            report.line("elapsed_ms", started.elapsed().as_millis());
            report.line("cpu_ms", (cpu_time() - cpu_before).as_millis());
            report.line("answer", format!("{position:?}"));
            report.line("done", 1);
            return;
        }

        let report = run_and_hang_up(&test_path(
            "a_cursor_query_gives_up_when_the_terminal_hangs_up_mid_wait",
        ));
        assert_eq!(
            report.get("done").map(String::as_str),
            Some("1"),
            "{report:?}"
        );
        let elapsed_ms: u64 = report["elapsed_ms"].parse().unwrap();
        assert!(
            elapsed_ms < 5_000,
            "the query outlived the terminal: {report:?}"
        );
        let cpu_ms: u64 = report["cpu_ms"].parse().unwrap();
        assert!(cpu_ms < 250, "the query spun: {report:?}");
        assert!(report["answer"].starts_with("Ok(None)") || report["answer"].starts_with("Err"));
    }
}
