//! What an idle app does when something other than input wakes it, on a real pty.
//!
//! A standalone binary because each app needs a terminal of its own, which is process-global. A test
//! runs itself again as the app; the parent plays the terminal and reads what it is shown.
#![cfg(target_os = "linux")]

use std::ffi::CStr;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tui_lipan::host::{Notification, PanePolicy};
use tui_lipan::prelude::*;

const APP_ENV: &str = "TUI_LIPAN_LOOP_PTY_APP";

/// The terminal an app runs in.
struct Pty {
    app: Child,
    terminal: File,
    shown: Arc<Mutex<Vec<u8>>>,
}

impl Pty {
    /// Run `test` again as the app it tests, and wait until it shows `first`.
    fn run(test: &str, first: &str) -> Self {
        Self::spawn(
            Command::new(std::env::current_exe().expect("test binary path")),
            test,
            first,
        )
    }

    /// The same, as a job of a shell that brings it back to the foreground when it stops.
    fn run_in_shell(test: &str, first: &str) -> Self {
        let mut shell = Command::new("sh");
        shell
            .args(["-mc", "\"$0\" \"$@\"; fg"])
            .arg(std::env::current_exe().expect("test binary path"));
        Self::spawn(shell, test, first)
    }

    fn spawn(mut command: Command, test: &str, first: &str) -> Self {
        let (master, slave) = open_pty();
        command
            .args([test, "--exact", "--nocapture", "--test-threads=1"])
            .env(APP_ENV, "1")
            .env("TERM", "xterm-256color")
            .env_remove("TMUX")
            .env_remove("STY")
            .stdin(Stdio::from(slave.try_clone().expect("dup slave")))
            .stdout(Stdio::from(slave.try_clone().expect("dup slave")))
            .stderr(Stdio::null());
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            command.pre_exec(|| {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let app = command.spawn().expect("spawn the app");
        drop((command, slave));
        let terminal = File::from(master);
        let shown = Arc::new(Mutex::new(Vec::new()));
        std::thread::spawn({
            let shown = Arc::clone(&shown);
            let terminal = terminal.try_clone().expect("dup master");
            move || play_terminal(terminal, &shown)
        });
        let pty = Self {
            app,
            terminal,
            shown,
        };
        pty.wait_for(0, first);
        pty.settle();
        pty
    }

    /// The process group in the foreground.
    fn job(&self) -> libc::pid_t {
        // SAFETY: a plain syscall on a pty of ours.
        unsafe { libc::tcgetpgrp(self.terminal.as_raw_fd()) }
    }

    fn type_bytes(&mut self, bytes: &[u8]) {
        self.terminal.write_all(bytes).expect("type");
    }

    /// How much has been shown.
    fn mark(&self) -> usize {
        self.shown.lock().unwrap().len()
    }

    /// Wait until the app has been quiet for a while, and is idle.
    fn settle(&self) {
        let mut mark = self.mark();
        loop {
            std::thread::sleep(Duration::from_millis(150));
            let now = self.mark();
            if now == mark {
                return;
            }
            mark = now;
        }
    }

    /// Wait until `text` is shown after `mark`.
    fn wait_for(&self, mark: usize, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            {
                let shown = self.shown.lock().unwrap();
                let after = &shown[mark..];
                if after.windows(text.len()).any(|w| w == text.as_bytes()) {
                    return;
                }
                assert!(
                    Instant::now() < deadline,
                    "{text:?} never came, only {:?}",
                    String::from_utf8_lossy(after)
                );
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let job = self.job();
        if job > 1 {
            // SAFETY: a plain syscall on a job of ours.
            unsafe { libc::kill(-job, libc::SIGKILL) };
        }
        let _ = self.app.kill();
        let _ = self.app.wait();
    }
}

/// Record what the app writes and answer what a terminal would.
fn play_terminal(mut terminal: File, shown: &Mutex<Vec<u8>>) {
    let mut buffer = [0; 8192];
    while let Ok(read @ 1..) = terminal.read(&mut buffer) {
        let chunk = &buffer[..read];
        shown.lock().unwrap().extend_from_slice(chunk);
        for (query, answer) in [
            (&b"\x1b[6n"[..], &b"\x1b[1;1R"[..]),
            (b"\x1b[c", b"\x1b[?62c"),
        ] {
            if chunk.windows(query.len()).any(|w| w == query) {
                let _ = terminal.write_all(answer);
            }
        }
    }
}

fn open_pty() -> (OwnedFd, File) {
    // SAFETY: straightforward pty allocation; every return value is checked.
    unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC);
        assert!(master >= 0, "posix_openpt failed");
        let master = OwnedFd::from_raw_fd(master);
        assert_eq!(libc::grantpt(master.as_raw_fd()), 0, "grantpt failed");
        assert_eq!(libc::unlockpt(master.as_raw_fd()), 0, "unlockpt failed");
        let mut name = [0 as libc::c_char; 128];
        assert_eq!(
            libc::ptsname_r(master.as_raw_fd(), name.as_mut_ptr(), name.len()),
            0,
            "ptsname_r failed"
        );
        let path = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
        let size = libc::winsize {
            ws_row: 24,
            ws_col: 80,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size);
        let slave = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NOCTTY)
            .open(path)
            .expect("open pty slave");
        (master, slave)
    }
}

fn is_app() -> bool {
    std::env::var_os(APP_ENV).is_some()
}

/// Asks its host for the bell and a notification when a key is pressed.
struct Asks;

impl Component for Asks {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        let host = ctx.host();
        let host = match key.code {
            KeyCode::Char('a') => host,
            _ => host.for_pane(),
        };
        let _ = host.notify(&Notification::new("ti;tle\x1b", "bo\x07dy"));
        let _ = host.ring_bell();
        KeyUpdate::handled(Update::none())
    }

    fn view(&self, _: &Context<Self>) -> Element {
        Text::new("asks").into()
    }
}

#[test]
fn a_terminal_is_rung_and_sent_notifications_unless_a_pane_may_not() {
    if is_app() {
        let _ = App::new().mount(Asks).run();
        return;
    }
    let test = "a_terminal_is_rung_and_sent_notifications_unless_a_pane_may_not";
    let mut pty = Pty::run(test, "asks");
    let mark = pty.mark();
    pty.type_bytes(b"p");
    pty.settle();
    let shown = pty.shown.lock().unwrap()[mark..].to_vec();
    assert!(!shown.contains(&b'\x07'), "a pane may not ring");
    pty.type_bytes(b"a");
    pty.wait_for(mark, "\x1b]777;notify;ti,tle;body\x1b\\\x07");
}

#[test]
fn a_terminal_hears_of_panes_that_may() {
    if is_app() {
        let policy = PanePolicy {
            bell: true,
            ..PanePolicy::default()
        };
        let _ = App::new().pane_policy(policy).mount(Asks).run();
        return;
    }
    let mut pty = Pty::run("a_terminal_hears_of_panes_that_may", "asks");
    let mark = pty.mark();
    pty.type_bytes(b"p");
    pty.wait_for(mark, "\x07");
}

#[test]
fn an_idle_inline_app_draws_again_when_it_is_back_in_the_foreground() {
    if is_app() {
        let app = App::new().inline_ephemeral(InlineHeight::Fixed(2));
        let _ = app.mount(Asks).run();
        return;
    }
    let test = "an_idle_inline_app_draws_again_when_it_is_back_in_the_foreground";
    let pty = Pty::run_in_shell(test, "asks");
    let mark = pty.mark();
    // SAFETY: a plain syscall on a job of ours.
    unsafe { libc::kill(-pty.job(), libc::SIGTSTP) };
    pty.wait_for(mark, "asks");
}

struct Drags;

impl Component for Drags {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        VStack::new()
            .child(
                DragSource::new()
                    .on_drag_start(|_| Some(Box::new(()) as Box<dyn DragPayload>))
                    .preview_label("PREVIEW")
                    .child(Text::new("drag me")),
            )
            .child(Text::new("under it all"))
            .into()
    }
}

#[test]
fn a_drag_s_preview_goes_when_escape_cancels_it() {
    if is_app() {
        let _ = App::new().mouse(true).mount(Drags).run();
        return;
    }
    let mut pty = Pty::run("a_drag_s_preview_goes_when_escape_cancels_it", "drag me");
    let mark = pty.mark();
    pty.type_bytes(b"\x1b[<0;2;1M");
    for column in 3..12 {
        pty.type_bytes(format!("\x1b[<32;{column};2M").as_bytes());
        std::thread::sleep(Duration::from_millis(15));
    }
    pty.wait_for(mark, "PREVIEW");
    pty.settle();
    let mark = pty.mark();
    // A key on its own, not the start of an escape sequence.
    pty.type_bytes(b"\x1b");
    // The end of the text the preview covered.
    pty.wait_for(mark, "ll");
}

/// Counts what a background thread sends, and shows only that all of it came.
struct Counts;

const SENT: u32 = 3000;

impl Component for Counts {
    type Message = u32;
    type Properties = ();
    type State = u32;

    fn create_state(&self, _: &()) -> u32 {
        0
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        Update::command_only(ctx.link().command(|link| {
            std::thread::sleep(Duration::from_millis(200));
            for count in 1..=SENT {
                // Uneven, so that some come while a pass looks for input, which must not be where
                // the wake they cause is spent.
                for _ in 0..count * 37 % 4000 {
                    std::hint::spin_loop();
                }
                link.send(count);
            }
        }))
    }

    fn update(&mut self, count: u32, ctx: &mut Context<Self>) -> Update {
        ctx.state = count;
        // A pass that draws is followed by another whatever woke it.
        if count == SENT {
            Update::full()
        } else {
            Update::none()
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(if ctx.state == SENT {
            "########"
        } else {
            "waiting"
        })
        .into()
    }
}

#[test]
fn an_idle_inline_app_hears_of_all_background_work() {
    if is_app() {
        let app = App::new().inline_ephemeral(InlineHeight::Fixed(2));
        let _ = app.mount(Counts).run();
        return;
    }
    let pty = Pty::run("an_idle_inline_app_hears_of_all_background_work", "waiting");
    pty.wait_for(0, "########");
}

#[test]
fn an_idle_fullscreen_app_hears_of_all_background_work() {
    if is_app() {
        let _ = App::new().mount(Counts).run();
        return;
    }
    let pty = Pty::run(
        "an_idle_fullscreen_app_hears_of_all_background_work",
        "waiting",
    );
    pty.wait_for(0, "########");
}

/// A stop that nobody is there to continue from, as in a process group of its own, comes to nothing.
/// The app does not run on the thread signals go to first.
#[test]
fn a_stop_request_is_carried_out_once() {
    if is_app() {
        std::thread::spawn(|| App::new().mount(Asks).run().expect("run"))
            .join()
            .expect("the app");
        return;
    }
    let mut pty = Pty::run("a_stop_request_is_carried_out_once", "asks");
    for _ in 0..5 {
        let mark = pty.mark();
        // SAFETY: a plain syscall on a job of ours.
        unsafe { libc::kill(pty.job(), libc::SIGTSTP) };
        pty.wait_for(mark, "\x1b[?1049h");
        std::thread::sleep(Duration::from_millis(100));
        let shown = pty.shown.lock().unwrap();
        let left = shown[mark..].windows(8).filter(|w| *w == b"\x1b[?1049l");
        assert_eq!(left.count(), 1);
    }
    let mark = pty.mark();
    pty.type_bytes(b"a");
    pty.wait_for(mark, "\x07");
}
