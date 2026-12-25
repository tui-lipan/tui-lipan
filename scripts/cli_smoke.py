"""Shared parts of the lipan CLI smoke scripts: a private environment, a PTY
driver, commands that fail with their whole output, and a check for leaks."""

import codecs
from contextlib import contextmanager
import fcntl
import json
import os
from pathlib import Path
import pty
import re
import select
import signal
import struct
import subprocess
import sys
import tempfile
import termios
import time

ROOT = Path(__file__).resolve().parents[1]
ROWS, COLS = 24, 80
# Limits for a hung run. Nothing waits this long when it works, so leave room
# for a loaded CI runner.
BUILD_TIMEOUT = 600
UI_TIMEOUT = 60

# Features every throwaway app starts from, so that they share framework builds.
MANIFEST = """\
[package]
name = "{package}"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
tui-lipan = {{ path = {root}, default-features = false, features = ["dev-reload"] }}
"""

# A counter that keeps its state across reloads. Its arguments are a file to show
# and a path that stops it from starting while something exists there.
COUNTER_RS = """\
use std::path::Path;
use tui_lipan::prelude::*;

const LABEL: &str = "alpha";
const COLOR: Color = Color::Rgb(10, 20, 30);
const STEP: u32 = 1;

struct Smoke {
    asset: String,
}

impl Component for Smoke {
    type Properties = ();
    type State = u32;
    type Message = ();

    fn create_state(&self, _: &()) -> u32 {
        0
    }

    fn save_reload_state(&self, ctx: &Context<Self>) -> Option<Vec<u8>> {
        Some(ctx.state.to_le_bytes().to_vec())
    }

    fn restore_reload_state(&mut self, ctx: &mut Context<Self>, bytes: &[u8]) -> bool {
        let Ok(bytes) = bytes.try_into() else {
            return false;
        };
        ctx.state = u32::from_le_bytes(bytes);
        true
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('a') => {
                ctx.state += STEP;
                KeyUpdate::handled(Update::render())
            }
            KeyCode::Char('q') => {
                ctx.quit();
                KeyUpdate::handled(Update::none())
            }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let pid = std::process::id();
        let body = format!("{LABEL} count={} pid={pid}.\\nold footer", ctx.state);
        let text = format!("{body}\\n{}", self.asset);
        Text::new(text).style(Style::new().bg(COLOR)).into()
    }
}

fn main() -> tui_lipan::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let asset = std::fs::read_to_string(args.next().unwrap()).unwrap();
    if Path::new(&args.next().unwrap()).exists() {
        eprintln!("fallback blocked by flag");
        std::process::exit(43);
    }
    App::new().mount(Smoke { asset }).run()
}
"""

# A form with a masked field, a dialog that covers it, a prompt that disappears
# when answered, and a crash.
LOGIN_RS = """\
use tui_lipan::prelude::*;

struct Login;

#[derive(Default)]
struct State {
    user: TextInput,
    password: TextInput,
    help: bool,
    unlock: bool,
}

#[derive(Clone)]
enum Msg {
    User(InputEvent),
    Password(InputEvent),
    Help,
    Unlock(bool),
    Crash,
}

impl Component for Login {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State::default()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let set = |input: &mut TextInput, event: InputEvent| {
            input.set_text(event.value.to_string());
            input.set_cursor(event.cursor);
        };
        match msg {
            Msg::User(event) => set(&mut ctx.state.user, event),
            Msg::Password(event) => set(&mut ctx.state.password, event),
            Msg::Help => {
                eprintln!("opened \\u{1b}[31mhelp");
                // Tell the script that a running action got this far.
                let marker = std::env::args().find_map(|arg| arg.strip_prefix("--marker=").map(str::to_owned));
                if let Some(path) = marker {
                    std::fs::write(path, "").unwrap();
                }
                ctx.state.help = true;
            }
            Msg::Unlock(open) => ctx.state.unlock = open,
            Msg::Crash => panic!("smoke crash"),
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let link = ctx.link();
        let (user, password) = (&ctx.state.user, &ctx.state.password);
        if ctx.state.unlock {
            return Input::new("")
                .mask(Some('*'))
                .on_submit(link.callback(|_| Msg::Unlock(false)))
                .automation_id("prompt")
                .into();
        }
        let form = VStack::new()
            .child(
                Input::new(user.text().to_owned())
                    .cursor(user.cursor())
                    .on_change(link.callback(Msg::User))
                    .automation_id("user"),
            )
            .child(
                Input::new(password.text().to_owned())
                    .cursor(password.cursor())
                    .mask(Some('*'))
                    .on_change(link.callback(Msg::Password))
                    .automation_id("password"),
            )
            .child(
                Button::new("Help")
                    .on_click(link.callback(|_| Msg::Help))
                    .automation_id("help"),
            )
            .child(
                Button::new("Unlock")
                    .on_click(link.callback(|_| Msg::Unlock(true)))
                    .automation_id("unlock"),
            )
            .child(
                Button::new("Crash")
                    .on_click(link.callback(|_| Msg::Crash))
                    .automation_id("crash"),
            );
        if !ctx.state.help {
            return form.into();
        }
        let modal = Modal::new().title("Help").child(Text::new("Sign in"));
        ZStack::new().child(form).child(modal).into()
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new().mount(Login).run()
}
"""


class Screen:
    """The few sequences needed to read text back from diffed frames."""

    TOKEN = re.compile(
        r"\x1b\[(?P<args>[0-?]*)[ -/]*(?P<final>[@-~])"
        r"|\x1b[\]PX^_].*?(?:\x07|\x1b\\)"
        r"|\x1b[ -/]*[0-OQ-WYZ\\`-~]"
        r"|(?P<char>[^\x1b])",
        re.DOTALL,
    )

    def __init__(self, reply=None):
        self.reply = reply
        self.decode = codecs.getincrementaldecoder("utf-8")("replace").decode
        self.pending = ""
        self.bg = None
        self.transitions = []
        self.clear()

    def clear(self):
        self.cells = [[(" ", None)] * COLS for _ in range(ROWS)]
        self.row = self.col = 0

    def feed(self, data):
        self.pending += self.decode(data)
        end = 0
        while token := self.TOKEN.match(self.pending, end):
            end = token.end()
            if token["char"]:
                self.put(token["char"])
            elif token["final"]:
                self.control(token["args"], token["final"])
        self.pending = self.pending[end:]

    def put(self, char):
        if char == "\r":
            self.col = 0
        elif char == "\n":
            self.row = min(self.row + 1, ROWS - 1)
        elif char >= " " and self.col < COLS:
            self.cells[self.row][self.col] = (char, self.bg)
            self.col += 1

    def control(self, args, final):
        if self.reply and not args and final == "c":
            self.reply(b"\x1b[?62;1;6c")
        elif final == "m":
            self.style([int(value or 0) for value in re.split("[;:]", args)])
        elif args == "?1049" and final in "hl":
            self.transitions.append("enter" if final == "h" else "leave")
            self.clear()
        elif not re.fullmatch(r"[\d;]*", args):
            return
        else:
            values = [int(value or 0) for value in args.split(";")]
            count = max(values[0], 1)
            if final == "H":
                column = values[1] if len(values) > 1 else 1
                self.row = min(count, ROWS) - 1
                self.col = min(max(column, 1), COLS) - 1
            elif final == "A":
                self.row = max(self.row - count, 0)
            elif final in "BE":
                self.row = min(self.row + count, ROWS - 1)
                if final == "E":
                    self.col = 0
            elif final == "C":
                self.col = min(self.col + count, COLS - 1)
            elif final == "D":
                self.col = max(self.col - count, 0)
            elif final == "G":
                self.col = min(count, COLS) - 1
            elif final in "JK":
                self.erase(values[0], whole_screen=final == "J")

    def style(self, codes):
        while codes:
            code = codes.pop(0)
            if code in (0, 49):
                self.bg = None
            elif code in (38, 48) and codes:
                size = 3 if codes.pop(0) == 2 else 1
                color, codes = tuple(codes[:size]), codes[size:]
                if code == 48:
                    self.bg = color

    def erase(self, mode, whole_screen):
        for row in range(ROWS) if whole_screen else [self.row]:
            for col in range(COLS):
                here, cursor = (row, col), (self.row, self.col)
                if mode >= 2 or (here >= cursor if mode == 0 else here <= cursor):
                    self.cells[row][col] = (" ", self.bg)

    def text(self):
        return "\n".join("".join(char for char, _ in row).rstrip() for row in self.cells)

    def app(self):
        """Return (label, count, pid, background) once the app's line is complete."""
        for row in self.cells:
            line = "".join(char for char, _ in row)
            if found := re.search(r"(\w+) count=(\d+) pid=(\d+)\.", line):
                return found[1], int(found[2]), int(found[3]), row[found.start()][1]
        return None


def controlling_tty():
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def session_of(pid):
    try:
        return os.getsid(pid)
    except ProcessLookupError:
        return None


def stop(kill, pid, sig=signal.SIGKILL):
    """Signal a process or group that may have exited in the meantime."""
    try:
        kill(pid, sig)
    except ProcessLookupError:
        pass


class Dev:
    def __init__(self, lipan, app, env, errors, interactive=False, args=(), command="dev"):
        self.screen = Screen()
        self.output = bytearray()
        self.errors = errors
        self.name = f"lipan {command}"
        self.pids = set()
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        self.modes = termios.tcgetattr(self.slave)
        os.set_blocking(self.master, False)
        with errors.open("wb") as stderr:
            self.process = subprocess.Popen(
                [lipan, command, *args], cwd=app, env=env,
                stdin=self.slave, stdout=self.slave, stderr=self.slave if interactive else stderr,
                start_new_session=True, preexec_fn=controlling_tty,
            )

    def read(self):
        if select.select([self.master], [], [], 0.05)[0]:
            data = os.read(self.master, 65536)
            self.output.extend(data)
            self.screen.feed(data)
            if app := self.screen.app():
                self.pids.add(app[2])

    def log(self):
        output = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", self.output)
        return (output + self.errors.read_bytes()).decode(errors="replace")

    def fail(self, reason):
        raise AssertionError(
            f"{reason}\n--- screen ---\n{self.screen.text().rstrip()}"
            f"\n--- stderr ---\n{self.errors.read_text(errors='replace')[-4000:]}"
        )

    def wait(self, what, ready, timeout=UI_TIMEOUT):
        deadline = time.monotonic() + timeout
        while not ready():
            if self.process.poll() is not None:
                self.fail(f"{self.name} exited with {self.process.returncode}, expected {what}")
            if time.monotonic() > deadline:
                self.fail(f"timed out waiting for {what}")
            self.read()

    def expect(self, label, count, color, pid):
        self.wait(
            f"{label} count={count} on {color} from pid {pid}",
            lambda: self.screen.app() == (label, count, pid, color),
        )

    def started(self, label, count, color, replaces=None):
        """Wait for a build and a new process, then check its state promptly."""
        def ready():
            app = self.screen.app()
            return app is not None and app[0] == label and app[2] != replaces

        self.wait(f"a new process showing {label}", ready, BUILD_TIMEOUT)
        pid = self.screen.app()[2]
        self.expect(label, count, color, pid)
        if self.screen.transitions != ["enter"]:
            self.fail(f"alternate screen switched during reload: {self.screen.transitions}")
        return pid

    def press(self, keys):
        # Keep reading. An app that is blocked on its output reads no input.
        deadline = time.monotonic() + UI_TIMEOUT
        while keys:
            try:
                keys = keys[os.write(self.master, keys):]
            except BlockingIOError:
                if time.monotonic() > deadline:
                    self.fail(f"{self.name} stopped reading input")
                self.read()

    def expect_exit(self, success, timeout=UI_TIMEOUT, screens=1):
        deadline = time.monotonic() + timeout
        while self.process.poll() is None:
            if time.monotonic() > deadline:
                self.fail(f"{self.name} did not exit after the app quit")
            self.read()
        # A fast exit can leave the final terminal commands queued on the PTY.
        while select.select([self.master], [], [], 0)[0]:
            self.read()
        if (self.process.returncode == 0) != success:
            self.fail(f"{self.name} exited with {self.process.returncode}")
        if self.screen.transitions != ["enter", "leave"] * screens:
            self.fail(f"unexpected alternate screen transitions: {self.screen.transitions}")
        assert termios.tcgetattr(self.slave) == self.modes, "TTY modes were not restored"
        leaked = [pid for pid in self.pids if session_of(pid) == self.process.pid]
        assert not leaked, f"app processes outlived {self.name}: {leaked}"

    def close(self):
        # Match on the private session so a recycled PID is never signalled.
        for sig in (signal.SIGTERM, signal.SIGKILL):
            if self.process.poll() is None:
                stop(os.killpg, self.process.pid, sig)
                try:
                    self.process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
        for pid in self.pids:
            if session_of(pid) == self.process.pid:
                stop(os.kill, pid)
        os.close(self.slave)
        os.close(self.master)


def changes_builds(name):
    """Whether a Cargo variable of the caller moves or rebuilds what we compile."""
    return name in (
        "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_RUSTFLAGS", "CARGO_BUILD_TARGET",
    ) or (name.startswith("CARGO_TARGET_") and name.endswith("_RUSTFLAGS"))


def private_env(home):
    """Keep the toolchain, but hide user config, live sessions and capture hooks.

    Creates `home` with an empty `tmp` for temporary files."""
    (home / "tmp").mkdir(mode=0o700, parents=True, exist_ok=True)
    home.chmod(0o700)
    env = {
        name: value for name, value in os.environ.items()
        if not name.startswith(("TUI_LIPAN_", "LIPAN_", "ROZI", "XDG_", "LC_", "CARGO_TERM_"))
        and not changes_builds(name)
        and name not in ("NO_COLOR", "CLICOLOR", "CLICOLOR_FORCE", "FORCE_COLOR", "TMUX", "STY",
                         "TERM_PROGRAM", "DISPLAY", "WAYLAND_DISPLAY")
    }
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    return env | {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home),
        "XDG_CACHE_HOME": str(home),
        "XDG_STATE_HOME": str(home),
        "XDG_DATA_HOME": str(home),
        "XDG_RUNTIME_DIR": str(home),
        "TMPDIR": str(home / "tmp"),
        "CARGO_HOME": os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
        "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
        "CARGO_TARGET_DIR": str(target),
        "CARGO_BUILD_JOBS": os.environ.get("CARGO_BUILD_JOBS", "4"),
        # Match [profile.dev] of this workspace to share its compiled dependencies.
        "CARGO_PROFILE_DEV_DEBUG": "0",
        "LANG": "C.UTF-8",
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
    }


def save(path, text):
    """Replace a file in one step. A watcher on a busy machine could otherwise
    see it empty, and count one edit as two."""
    temporary = path.with_name(f".{path.name}.tmp")
    temporary.write_text(text)
    temporary.replace(path)


@contextmanager
def throwaway_app(directory, package, source, env):
    """Write an app that uses this checkout. Afterwards drop its executables,
    but keep the compiled framework for the next app."""
    (directory / "src").mkdir(parents=True)
    root = json.dumps(str(ROOT), ensure_ascii=False)
    (directory / "Cargo.toml").write_text(MANIFEST.format(package=package, root=root))
    (directory / "src/main.rs").write_text(source)
    try:
        yield directory
    finally:
        clean(package, directory, env)


def clean(package, cwd, env):
    subprocess.run(["cargo", "clean", "--quiet", "-p", package], cwd=cwd, env=env)


def run(command, cwd, env, status=0, timeout=BUILD_TIMEOUT, text=None, hides=()):
    """Run a command to its end with `text` on stdin and return its stdout. Any
    other exit status, a timeout, or a string of `hides` in either stream fails
    with everything it printed."""
    process = subprocess.Popen(
        command, cwd=cwd, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.PIPE, text=True, start_new_session=True,
    )
    try:
        stdout, stderr = process.communicate(text, timeout)
        ended = f"exited with {process.returncode}"
    except subprocess.TimeoutExpired:
        stop(os.killpg, process.pid)
        stdout, stderr = process.communicate()
        ended = f"did not finish in {timeout}s"
    except BaseException:
        stop(os.killpg, process.pid)
        process.communicate()
        raise
    shown = [text for text in hides if text in stdout or text in stderr]
    if ended != f"exited with {status}" or shown:
        raise AssertionError(
            f"{' '.join(map(str, command))}\n{ended}, expected exit status {status}"
            f"{f' and no {shown}' if shown else ''}"
            f"\n--- stdout ---\n{stdout}\n--- stderr ---\n{stderr[-8000:]}"
        )
    return stdout


def reproduce(lipan, failure, cwd, env):
    """Run the command of a failure report as a user would, with lipan on the
    PATH. It has to fail again."""
    path = f"{lipan.parent}{os.pathsep}{env['PATH']}"
    return run(["sh", "-c", failure["reproduce"]["command"]], cwd, env | {"PATH": path}, status=1)


def processes(home):
    """Processes started below a private home, by the environment they got."""
    found = {}
    prefix = b"HOME=" + os.fsencode(home)
    for path in Path("/proc").glob("[0-9]*"):
        try:
            env = path.joinpath("environ").read_bytes().split(b"\0")
            if any(entry == prefix or entry.startswith(prefix + b"/") for entry in env):
                found[int(path.name)] = path.joinpath("exe").readlink().name
        except OSError:
            pass
    return found


def leftovers(root):
    """What a script left running or listening, after a moment to exit."""
    deadline = time.monotonic() + 5
    while found := processes(root):
        if time.monotonic() > deadline:
            break
        time.sleep(0.05)
    sockets = [str(path) for path in root.rglob("*") if path.is_socket()]
    return [f"process {pid} ({name})" for pid, name in found.items()] + sockets


def main(check):
    """Call `check(lipan, root)` with the executable from the command line and a
    private directory. A failure prints the logs in it before they are deleted."""
    if len(sys.argv) != 2:
        sys.exit(f"usage: {sys.argv[0]} <path to lipan>")
    lipan = Path(sys.argv[1]).resolve(strict=True)
    # Unwind through the cleanup below when a CI job or `timeout` stops the script.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    # The space checks that no path goes through a shell or is split on whitespace.
    with tempfile.TemporaryDirectory(prefix="lipan ") as directory:
        root = Path(directory).resolve()
        try:
            check(lipan, root)
            left = leftovers(root)
            assert not left, f"left behind: {left}"
        except BaseException:
            for path in sorted(root.rglob("*")):
                if path.is_file() and path.suffix in (".jsonl", ".log"):
                    text = path.read_text(errors="replace")[-8000:]
                    print(f"--- {path.relative_to(root)} ---\n{text}", file=sys.stderr, flush=True)
            raise
        finally:
            for pid in processes(root):
                stop(os.kill, pid)
