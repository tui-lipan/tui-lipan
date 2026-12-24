//! Keep the previous launch alive on disk until the next process confirms its first frame.
use super::{AppProcess, HeldScreen, events::Events};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, IsTerminal, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub(super) struct Launch<'a> {
    pub dir: &'a Path,
    pub args: &'a [OsString],
    pub stopping: &'a AtomicBool,
    pub continuous: bool,
}

impl<'a> Launch<'a> {
    pub fn start(
        &self,
        executable: &Path,
        previous: Option<&Path>,
        screen: &mut HeldScreen,
        events: &mut Events,
    ) -> io::Result<Option<AppProcess<'a>>> {
        let dir = self.dir;
        if self.continuous {
            File::create_new(dir.join("hold"))?;
        }
        if screen.0 {
            File::create_new(dir.join("resume"))?;
            #[cfg(unix)]
            if previous.is_some_and(|old| old.join("silent").is_file()) {
                let _ = File::create_new(dir.join("resume-silent"));
            }
        }
        if events.report_requested() {
            File::create_new(dir.join("report"))?;
        }
        if let Some(old) = previous {
            fs::copy(old.join("saved"), dir.join("restore"))?;
        }
        // Cargo can replace the output even on a failed or superseded build.
        // On Windows also run the copy so the loader never locks Cargo's output.
        let backup = dir.join("app.exe");
        fs::copy(executable, &backup)?;
        let program = if cfg!(windows) || previous.is_some_and(|p| executable == p.join("app.exe"))
        {
            &backup
        } else {
            executable
        };
        let mut command = Command::new(program);
        if screen.0 && io::stderr().is_terminal() {
            command.stderr(Stdio::piped());
        }
        #[cfg(unix)]
        let original = original_modes().ok();
        #[cfg(windows)]
        let _modes = self
            .continuous
            .then(super::console::Modes::enable)
            .flatten();
        let mut child = command
            .args(self.args)
            .env("TUI_LIPAN_DEV_RELOAD_V1", dir)
            .spawn()?;
        let errors = child
            .stderr
            .take()
            .map(|stream| capture_startup(stream, dir));
        events.pid = Some(child.id());
        events.note("starting");
        let mut app = AppProcess {
            child,
            #[cfg(unix)]
            original,
            #[cfg(windows)]
            _modes,
            dir,
            stopping: self.stopping,
        };
        let result = wait_ready(&mut app);
        if matches!(result, Ok(true)) {
            screen.0 = false;
            let _ = fs::remove_file(dir.join("restore"));
            return Ok(Some(app));
        }
        // No child may still own input or the control socket when recovery starts.
        if app.child.try_wait()?.is_none() {
            let _ = app.child.kill();
            app.child.wait()?;
        }
        if dir.join("released").is_file() || dir.join("adopted").is_file() {
            // Either the runner released the screen or AppProcess will do it.
            screen.0 = false;
        }
        if self.stopping.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if let Err(error) = result {
            if let Some(rx) = errors
                && let Ok(text) = rx.recv_timeout(Duration::from_millis(250))
                && !text.trim().is_empty()
            {
                return Err(io::Error::other(format!("{error}\n{}", text.trim())));
            }
            return Err(error);
        }
        Ok(None)
    }
}

#[cfg(unix)]
fn original_modes() -> io::Result<(File, rustix::termios::Termios)> {
    use std::os::fd::AsFd;
    let input = io::stdin();
    let tty = if input.is_terminal() {
        File::from(input.as_fd().try_clone_to_owned()?)
    } else {
        File::options().read(true).write(true).open("/dev/tty")?
    };
    let modes = rustix::termios::tcgetattr(&tty)?;
    Ok((tty, modes))
}

impl Drop for AppProcess<'_> {
    fn drop(&mut self) {
        // A killed child or process::exit inside init skips TerminalGuard::drop.
        // Restore the original input modes before the fallback snapshots them.
        #[cfg(unix)]
        if let Some((tty, modes)) = &self.original {
            use rustix::termios::{OptionalActions, tcsetattr};
            let _ = tcsetattr(tty, OptionalActions::Now, modes);
        }
        if self.dir.join("adopted").is_file() {
            let _ = io::stdout().write_all(
                concat!(
                    "\x1b[?2004l\x1b[?1016l\x1b[?1006l\x1b[?1015l\x1b[?1003l",
                    "\x1b[?1002l\x1b[?1000l\x1b[?1004l"
                )
                .as_bytes(),
            );
            drop(HeldScreen(true));
        }
    }
}

fn wait_ready(app: &mut AppProcess<'_>) -> io::Result<bool> {
    let dir = app.dir;
    fs::write(dir.join("starting"), app.child.id().to_string())?;
    fs::rename(dir.join("starting"), dir.join("owner"))?;
    let mut deadline = Instant::now() + Duration::from_secs(30);
    while !dir.join("ready").is_file() {
        if let Some(status) = app.try_wait()? {
            if dir.join("ready").is_file() {
                return Ok(true);
            }
            if status.success() {
                return Ok(false);
            }
            return Err(io::Error::other(format!(
                "app exited before ready ({status})"
            )));
        }
        if app.stopping.load(Ordering::Relaxed) {
            deadline = deadline.min(Instant::now() + Duration::from_millis(500));
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "no reload handshake. Use the native App runner with dev-reload enabled",
            ));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    Ok(true)
}

// A replacement can print its failure on the old fullscreen view before it has
// a terminal guard. Save a bounded tail, then pass stderr through once ready.
// A descendant can inherit the pipe, so the supervisor never joins this thread.
fn capture_startup(mut stream: std::process::ChildStderr, dir: &Path) -> mpsc::Receiver<String> {
    let ready = dir.join("ready");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut tail = Vec::new();
        let mut buf = [0; 4096];
        while let Ok(n) = stream.read(&mut buf) {
            if n == 0 {
                break;
            }
            if ready.is_file() {
                let _ = io::stderr().write_all(&buf[..n]);
                let _ = io::copy(&mut stream, &mut io::stderr());
                return;
            }
            tail.extend_from_slice(&buf[..n]);
            tail.drain(..tail.len().saturating_sub(16384));
        }
        let plain = tui_lipan::RichText::from_ansi(&String::from_utf8_lossy(&tail));
        let text = plain
            .plain_content()
            .chars()
            .filter(|c| !c.is_control() || *c == '\n')
            .collect();
        let _ = tx.send(text);
    });
    rx
}
