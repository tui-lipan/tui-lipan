#!/usr/bin/env python3
"""Smoke test `lipan dev` end to end on a private Unix PTY.

    cargo build -p lipan-cli
    python3 scripts/check-dev-reload.py target/debug/lipan

Edits a throwaway app and checks that it is rebuilt in the background, survives a
compile error and keeps its state across reloads. The first run compiles tui-lipan.
"""

import codecs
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
PACKAGE = "lipan-dev-reload-smoke"
ROWS, COLS = 24, 80
BUILD_TIMEOUT = 300
UI_TIMEOUT = 15

MANIFEST = f"""\
[package]
name = "{PACKAGE}"
version = "0.0.0"
edition = "2024"
publish = false

[workspace]

[dependencies]
tui-lipan = {{ path = {json.dumps(str(ROOT), ensure_ascii=False)}, default-features = false, features = ["dev-reload"] }}
"""

# While `hold` exists, a rebuild stays in progress. This lets the test use the old
# app during a build without racing the compiler. The limit only stops leaked builds.
BUILD_RS = """\
use std::{fs, path::Path, thread, time::Duration};

fn main() {
    println!("cargo::rerun-if-changed=src/main.rs");
    let gate = Path::new(GATE);
    if gate.join("hold").exists() {
        fs::write(gate.join("building"), "").unwrap();
        for _ in 0..6000 {
            if !gate.join("hold").exists() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}
"""

MAIN_RS = """\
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


class Dev:
    def __init__(self, lipan, app, env, errors, interactive=False, args=(), command="dev"):
        self.screen = Screen()
        self.output = bytearray()
        self.errors = errors
        self.pids = set()
        self.master, self.slave = pty.openpty()
        fcntl.ioctl(self.slave, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLS, 0, 0))
        self.modes = termios.tcgetattr(self.slave)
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
                self.fail(f"lipan dev exited with {self.process.returncode}, expected {what}")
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

    def press(self, key):
        os.write(self.master, key)

    def expect_exit(self, success, timeout=UI_TIMEOUT, screens=1):
        deadline = time.monotonic() + timeout
        while self.process.poll() is None:
            if time.monotonic() > deadline:
                self.fail("lipan dev did not exit after the app quit")
            self.read()
        # A fast exit can leave the final terminal commands queued on the PTY.
        while select.select([self.master], [], [], 0)[0]:
            self.read()
        if (self.process.returncode == 0) != success:
            self.fail(f"lipan dev exited with {self.process.returncode}")
        if self.screen.transitions != ["enter", "leave"] * screens:
            self.fail(f"unexpected alternate screen transitions: {self.screen.transitions}")
        assert termios.tcgetattr(self.slave) == self.modes, "TTY modes were not restored"
        leaked = [pid for pid in self.pids if session_of(pid) == self.process.pid]
        assert not leaked, f"app processes outlived lipan dev: {leaked}"

    def close(self):
        # Match on the private session so a recycled PID is never signalled.
        for sig in (signal.SIGTERM, signal.SIGKILL):
            if self.process.poll() is None:
                os.killpg(self.process.pid, sig)
                try:
                    self.process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    pass
        for pid in self.pids:
            if session_of(pid) == self.process.pid:
                os.kill(pid, signal.SIGKILL)
        os.close(self.slave)
        os.close(self.master)


def smoke(lipan, app, env, private):
    main = app / "src/main.rs"
    hold, building = private / "hold", private / "building"
    dark, green = (10, 20, 30), (20, 90, 40)

    def edit(*changes):
        source = main.read_text()
        for old, new in changes:
            assert source.count(old) == 1, old
            source = source.replace(old, new)
        main.write_text(source)

    asset, flag = private / "theme.txt", private / "broken"
    asset.write_text("day mode")
    events = private / "events.jsonl"
    control = private / "control.sock"
    env = env | {"TUI_LIPAN_CONTROL": str(control)}

    def launch(interactive=False):
        args = ["--events-jsonl", events, "--watch", asset, "--explain-restore",
                "--", asset, flag]
        return Dev(lipan, app, env, private / "stderr", interactive, args)

    def records():
        # A writer may still be appending the last line.
        return [json.loads(line) for line in events.read_bytes().splitlines(True)
                if line.endswith(b"\n")]

    def ready(pid, event="ready"):
        dev.wait(event, lambda: any(row["event"] == event and row["pid"] == pid
                                    for row in records()))
        if event != "recovered":
            assert records()[-1]["event"] == event
        # The listener must already be reachable on receipt of the ready event.
        import socket
        with socket.socket(socket.AF_UNIX) as sock:
            sock.settimeout(5)
            sock.connect(str(control))
            sock.sendall(b"tui-lipan/1 smoke 5000 hello\n")
            assert sock.recv(256).startswith(b"tui-lipan/1 smoke ok ")

    dev = launch()
    try:
        first = dev.started("alpha", 0, dark)
        ready(first)
        dev.press(b"a")
        dev.expect("alpha", 1, dark, first)
        print("ok: app runs and accepts input", flush=True)

        # Input during the build must reach the old app and the saved state.
        hold.touch()
        edit(
            ('"alpha"', '"obsolete"'),
            ("Rgb(10, 20, 30)", "Rgb(20, 90, 40)"),
            (r"\nold footer", ""),
        )
        dev.wait("a background build", building.exists, BUILD_TIMEOUT)
        dev.press(b"a")
        dev.expect("alpha", 2, dark, first)
        dev.wait("the original footer", lambda: "old footer" in dev.screen.text())
        edit(('"obsolete"', '"intermediate"'))
        edit(('"intermediate"', '"beta"'))
        hold.unlink()
        second = dev.started("beta", 2, green, replaces=first)
        ready(second)
        assert dev.output.count(b"\x1b[c") == 1, "repeated a silent startup probe"
        rows = records()
        assert rows[-1]["restore"]["restored"] == 1
        assert rows[-1]["attempt"] == 3
        assert [row["event"] for row in rows if row["attempt"] == 2] == [
            "build_started", "superseded"
        ]
        dev.wait("the old footer to clear", lambda: "old footer" not in dev.screen.text())
        print("ok: style and content reloaded in the background with state", flush=True)

        # A broken final edit should keep the last ready process alive too.
        building.unlink()
        hold.touch()
        edit(('"beta"', '"temporary"'))
        dev.wait("a build before a broken edit", building.exists, BUILD_TIMEOUT)
        edit(('"temporary"', '"beta"'), ("ctx.state += STEP;", "ctx.state += reload_smoke_missing;"))
        hold.unlink()
        dev.wait(
            "build failed with the compiler diagnostic",
            lambda: "build failed" in dev.log() and "reload_smoke_missing" in dev.log(),
            BUILD_TIMEOUT,
        )
        dev.wait("failed build event", lambda: records()[-1]["event"] == "build_failed")
        assert records()[-1]["pid"] == second
        assert [row["event"] for row in records()[-4:]] == [
            "build_started", "superseded", "build_started", "build_failed"
        ]
        assert "reload_smoke_missing" not in events.read_text()
        dev.wait("error location in the app", lambda: "src/main.rs:" in dev.screen.text())
        dev.press(b"a")
        dev.expect("beta", 3, green, second)
        print("ok: compile failure left the same app usable", flush=True)

        edit(
            ("ctx.state += reload_smoke_missing;", "ctx.state += STEP;"),
            ("STEP: u32 = 1", "STEP: u32 = 10"),
            ('"beta"', '"gamma"'),
            ("App::new()", "App::new().require_utf8(true)"),
        )
        third = dev.started("gamma", 3, green, replaces=second)
        assert dev.output.count(b"\x1b[c") == 2, "missed a new UTF-8 check"
        dev.press(b"a")
        dev.expect("gamma", 13, green, third)
        print("ok: logic reloaded with state after the failure", flush=True)

        ready(third)
        tmp = private / "temp"
        tmp.write_text("night mode")
        tmp.replace(asset)
        fourth = dev.started("gamma", 13, green, replaces=third)
        ready(fourth)
        dev.wait("changed theme", lambda: "night mode" in dev.screen.text())
        assert "reload_smoke_missing" not in dev.screen.text()
        started = [row for row in records() if row["event"] == "build_started"]
        assert started[-1]["paths"] == [str(asset)]
        expected = {first, second, third, fourth}
        assert dev.pids == expected, f"restarted without an edit: {dev.pids - expected}"
        # Do not let a blocked build swallow the quit or leave a raw terminal.
        building.unlink()
        hold.touch()
        edit(('"gamma"', '"delta"'), (".require_utf8(true)", ""))
        dev.wait("a stalled build", building.exists, BUILD_TIMEOUT)
        dev.press(b"q")
        dev.expect_exit(success=True)
        logs = dev.errors.read_bytes()
        assert b"\x1b" not in logs and b"\r" not in logs, "animated redirected output"
        assert b"reload #3 in " in logs and b"3 reloads" in logs, logs[-1000:]
        print("ok: quitting during a build restored the terminal and logged reloads", flush=True)
    finally:
        hold.unlink(missing_ok=True)
        dev.close()

    # A replacement that exits before mounting cannot restore the terminal itself.
    # Hold the initial build long enough to verify that progress advances even
    # when Cargo stops emitting messages. Now both streams share the terminal.
    building.unlink()
    hold.touch()
    main.write_text(main.read_text() + "\n// force a fresh build\n")
    events = private / "interactive.jsonl"
    dev = launch(interactive=True)
    dev.screen.reply = dev.press
    try:
        dev.wait("the foreground build", building.exists, BUILD_TIMEOUT)
        dev.wait("live Cargo progress", lambda: dev.log().count(f"Compiling {PACKAGE}") >= 2)
        hold.unlink()
        original = dev.started("delta", 0, green)
        ready(original)
        assert f"Built {PACKAGE}" in dev.log(), "missing build result"
        print("ok: foreground progress follows Cargo and ticks during a quiet build", flush=True)
        dev.press(b"a")
        dev.expect("delta", 10, green, original)
        good = main.read_text()
        broken = 'fn main() { eprintln!("early exit"); std::process::exit(42); }\n'
        main.write_text(broken)
        restored = dev.started("delta", 10, green, replaces=original)
        ready(restored, "recovered")
        assert records()[-1]["restore"]["restored"] == 1
        main.write_text(good.replace('"delta"', '"fixed"'))
        fixed = dev.started("fixed", 10, green, replaces=restored)
        ready(fixed)
        # Three startup probes plus the two drains on handoff.
        assert dev.output.count(b"\x1b[c") == 5, "lost a responding host probe or exit drain"
        print("ok: startup failure restored the draft and watching continued", flush=True)

        # Exit while the new runner owns raw mode, bypassing TerminalGuard.
        # Recovery must reset the console before starting the good app again.
        main.write_text(good.replace("    fn view(", """
    fn init(&mut self, _: &mut Context<Self>) -> Update {
        std::process::exit(44);
    }

    fn view("""))
        dev.wait("recovery after raw-mode exit",
                 lambda: sum(row["event"] == "recovered" for row in records()) == 2,
                 BUILD_TIMEOUT)
        recovered = records()[-1]["pid"]
        dev.expect("fixed", 10, green, recovered)
        dev.press(b"a")
        dev.expect("fixed", 20, green, recovered)
        flag.touch()
        main.write_text(broken)
        dev.expect_exit(success=False, timeout=BUILD_TIMEOUT, screens=2)
        primary = dev.output.rsplit(b"\x1b[?1049l", 1)[-1]
        assert b"early exit" in primary and b"fallback blocked" in primary, primary
        rows = records()
        assert rows[-1]["event"] == "stopped"
        assert sum(row["event"] == "startup_failed" for row in rows) == 4
        print("ok: one failed fallback restored the terminal and diagnostics", flush=True)
    finally:
        hold.unlink(missing_ok=True)
        dev.close()


def private_env(home):
    """Keep the toolchain, but hide user config, live sessions and capture hooks."""
    env = {
        name: value for name, value in os.environ.items()
        if not name.startswith(("TUI_LIPAN_", "LIPAN_", "ROZI"))
        and name not in ("NO_COLOR", "TMUX", "STY", "TERM_PROGRAM", "DISPLAY", "WAYLAND_DISPLAY")
    }
    # Reuse compiled dependencies between runs, as tests/AGENTS.md asks.
    target = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    return env | {
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home),
        "XDG_CACHE_HOME": str(home),
        "XDG_STATE_HOME": str(home),
        "XDG_DATA_HOME": str(home),
        "XDG_RUNTIME_DIR": str(home),
        "CARGO_HOME": os.environ.get("CARGO_HOME", str(Path.home() / ".cargo")),
        "RUSTUP_HOME": os.environ.get("RUSTUP_HOME", str(Path.home() / ".rustup")),
        "CARGO_TARGET_DIR": str(target / "dev-reload-smoke"),
        "TERM": "xterm-256color",
        "COLORTERM": "truecolor",
    }


def main():
    if len(sys.argv) != 2:
        sys.exit(f"usage: {sys.argv[0]} <path to lipan>")
    lipan = Path(sys.argv[1]).resolve(strict=True)
    # Unwind through the cleanup below when a CI job or `timeout` stops the script.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    # The space checks that no path goes through a shell or is split on whitespace.
    with tempfile.TemporaryDirectory(prefix="lipan dev ") as directory:
        private = Path(directory).resolve()
        app, home = private / "app", private / "home"
        (app / "src").mkdir(parents=True)
        home.mkdir(mode=0o700)
        (app / "Cargo.toml").write_text(MANIFEST)
        gate = json.dumps(str(private), ensure_ascii=False)
        (app / "build.rs").write_text(BUILD_RS.replace("GATE", gate))
        (app / "src/main.rs").write_text(MAIN_RS)
        env = private_env(home)
        # Compile dependencies with visible progress before taking over the PTY.
        subprocess.run(["cargo", "build"], cwd=app, env=env, check=True)
        try:
            smoke(lipan, app, env, private)
        finally:
            subprocess.run(["cargo", "clean", "--quiet", "-p", PACKAGE], cwd=app, env=env)
    print("dev reload smoke passed")


if __name__ == "__main__":
    main()
