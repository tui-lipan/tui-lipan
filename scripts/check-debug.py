#!/usr/bin/env python3
"""Exercise lipan debug on Unix over pipes and on a private PTY.

    cargo build -p lipan-cli
    python3 -B scripts/check-debug.py target/debug/lipan

Steps through the Todo scenario, then debugs a throwaway app with a password
field, a covered button and a crash. The first run compiles tui-lipan.
"""

from concurrent.futures import ThreadPoolExecutor
import importlib
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import sys
import tempfile
import termios
import time

pty = importlib.import_module("check-dev-reload")
PACKAGE = "lipan-debug-smoke"
TODO = pty.ROOT / "crates/lipan-cli/scenarios/todo.yaml"

MAIN_RS = """\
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


def app_processes(name, home):
    """Live processes of the inspected app, told apart by their private home."""
    found = []
    for path in Path("/proc").glob("[0-9]*"):
        try:
            if path.joinpath("exe").readlink().name.split(" ")[0] == name:
                env = path.joinpath("environ").read_bytes().split(b"\0")
                if any(e.startswith(b"HOME=" + os.fsencode(home)) for e in env):
                    found.append(int(path.name))
        except OSError:
            pass
    return found


class Debug:
    """One JSON session, driven the way an agent would, a command at a time."""

    def __init__(self, lipan, cwd, env, *args):
        self.process = subprocess.Popen(
            [lipan, "debug", "--json", *args], cwd=cwd, env=env, stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, start_new_session=True,
        )
        self.pending = b""
        self.started = self.reply("start", pty.BUILD_TIMEOUT)

    def reply(self, command, timeout=pty.UI_TIMEOUT):
        while b"\n" not in self.pending:
            ready = select.select([self.process.stdout], [], [], timeout)[0]
            assert ready, f"timed out waiting for {command}"
            chunk = os.read(self.process.stdout.fileno(), 1 << 20)
            if not chunk:
                raise AssertionError(f"no reply to {command}: {self.process.stderr.read()}")
            self.pending += chunk
        line, self.pending = self.pending.split(b"\n", 1)
        reply = json.loads(line)
        assert reply["command"] == command, reply
        return reply

    def __call__(self, line, ok=True):
        self.process.stdin.write(line.encode() + b"\n")
        self.process.stdin.flush()
        reply = self.reply(line.split(" ")[0])
        assert reply["ok"] is ok, (line, reply)
        return reply

    def step(self, line, ok=True):
        return self(line, ok)["steps"][-1]

    def close(self):
        if self.process.poll() is None:
            os.killpg(self.process.pid, signal.SIGKILL)
        self.process.communicate()


def changes(step):
    return {c["id"]: c["fields"] for c in step["changes"] if c["change"] == "changed" and c["id"]}


def scenario(lipan, env, home):
    wrong = home / "wrong.yaml"
    wrong.write_text(TODO.read_text().replace("value: ''", "value: 'milk'"))
    shot = home / "shot.yaml"
    shot.write_text("version: 1\nsteps:\n  - act: 'focus:#draft; type:secret'\n  - screenshot: draft\n")
    debug = Debug(lipan, pty.ROOT, env, "--example", "todo", "--scenario", shot)
    try:
        assert "secret" not in json.dumps(debug("scenario"))
        visual = debug("continue", ok=False)["steps"][-1]["visual"]
        actual = Path(visual["actual_path"])
        assert visual["status"] == "missing" and actual.is_file(), visual
        debug("quit")
        assert debug.process.wait(pty.UI_TIMEOUT) == 1
        assert not actual.exists() and not list((home / "tmp").iterdir()), "left images behind"
        print("ok: listed steps hide text and screenshots last as long as the session", flush=True)
    finally:
        debug.close()

    debug = Debug(lipan, pty.ROOT, env, "--example", "todo", "--scenario", wrong,
                  "--viewport", "100x30")
    try:
        assert debug.started["version"] == 1 and debug.started["viewport"] == "100x30"
        assert debug("scenario")["next"] == 1
        typed = debug.step("step 2")
        assert changes(typed)["draft"]["value"] == {"before": "", "after": "buy milk"}, typed
        assert debug("inspect")["node"]["automation_id"] == "draft"

        run = debug("continue", ok=False)
        failed = run["steps"][-1]
        assert [s["scenario_step"] for s in run["steps"]] == [3, 4, 5, 6, 7], run
        assert "value differs" in failed["error"] and failed["targets"][0]["count"] == 1, failed
        assert failed["focused"]["automation_id"] == "add", failed
        assert changes(run["steps"][1])["add"]["focused"]["after"] is True
        print("ok: a failing step names the control, its state and the focus", flush=True)

        typo = debug.step("act click:#ad", ok=False)
        assert typo["targets"][0]["ids"][0] == "#add", typo
        debug("drop 8")
        debug("drop 7")
        debug.step("act focus:#draft; type:tea")
        debug.step("expect { id: draft, value: tea }")
        assert debug("history 9")["history"][0]["act"] == "focus:#draft; type:tea"

        saved = home / "saved.json"
        result = debug(f"save {saved}")
        assert result["saved_steps"] == 8 and not result["failing"], result
        assert saved.stat().st_mode & 0o077 == 0
        original = saved.read_bytes()
        assert "already exists" in debug(f"save {saved}", ok=False)["error"]
        assert saved.read_bytes() == original
        debug.process.stdin.close()
        assert debug.reply("quit")["ok"] is True
        assert debug.process.wait(pty.UI_TIMEOUT) == 1, "a failed command needs an exit status"
    finally:
        debug.close()
    replay = subprocess.run(
        [lipan, "replay", "--json", "--example", "todo", "--scenario", saved],
        cwd=pty.ROOT, env=env, capture_output=True, timeout=pty.BUILD_TIMEOUT,
    )
    report = json.loads(replay.stdout)
    assert replay.returncode == 0 and report["ok"], report
    assert report["runs"][0]["viewport"] == "100x30"
    print("ok: the saved steps replay without the dropped ones", flush=True)


def crash(lipan, app, env, home):
    debug = Debug(lipan, app, env, "--bin", PACKAGE,
                  "--features", "tui-lipan/devtools,tui-lipan/ui-snapshot-png")
    try:
        assert debug.started["devtools"] and debug.started["png"], debug.started
        before = home / "before.json"
        after = home / "after.json"
        debug(f"snapshot {before}")
        debug.step("act focus:#password")
        secret = debug.step("act type:hunter2")
        assert secret["redacted"] and "act" not in secret, secret
        debug.step("expect { id: password, value: hunter2 }", ok=False)
        assert "act" in debug.step("act focus:#user")
        assert "act" in debug.step("act type:ada")
        assert debug("inspect #password")["node"]["value"]["sensitivity"] == "masked"
        result = debug(f"snapshot {after}")
        assert result["schema"] == "tui-lipan.semantic/2" and Path(result["path"]) == after
        assert after.stat().st_mode & 0o077 == 0 and "hunter2" not in after.read_text()
        debug(f"snapshot {before}", ok=False)
        change = subprocess.run(
            [lipan, "diff", before, after, "--json"], cwd=home, env=env,
            capture_output=True, check=True, timeout=pty.UI_TIMEOUT,
        )
        assert b"hunter2" not in change.stdout and b"ada" in change.stdout
        assert json.loads(change.stdout)["ok"]
        waited = debug.step("act wait-for:value=hunter2,#password,50", ok=False)
        assert waited["redacted"], waited
        # The prompt is gone again by the time anyone could look.
        assert debug.step("act click:#unlock; focus:#prompt; type:hunter2; key:Enter")["redacted"]
        assert debug("tree #user")["nodes"]
        assert "hunter2" not in json.dumps([debug("history"), debug("tree")])

        assert debug.step("trace click:#help")["trace"]["target"], "no trace"
        assert debug("inspect #crash")["devtools"]["widget"]
        assert "\x1b[31mhelp" in debug("log")["log"]
        image = home / "screen.png"
        debug(f"png {image}")
        assert image.read_bytes().startswith(b"\x89PNG") and image.stat().st_mode & 0o077 == 0

        saved = home / "private.json"
        result = debug(f"save {saved}")
        assert result["redacted"] == [2, 3, 6, 7] and result["traced"] == [8], result
        assert "hunter2" not in saved.read_text()
        print("ok: private input stays out of replies and saved files", flush=True)

        debug("restart")
        assert debug("history")["history"] == []
        crashed = debug.step("act click:#crash", ok=False)
        assert "exited" in crashed["error"], crashed
        assert "smoke crash" in debug("log")["log"]
        assert "restart" in debug("tree", ok=False)["error"]
        debug(f"save {home / 'crash.json'}")
        debug("restart")
        debug("tree #user")
        apps = app_processes(PACKAGE, home)
        assert len(apps) == 1, apps
        print("ok: a crash keeps its history and stderr, and restart recovers", flush=True)

        # A long wait must not hold up the exit or leave the app running.
        debug.process.stdin.write(b"act sleep:4500\n")
        debug.process.stdin.flush()
        time.sleep(0.3)
        started = time.monotonic()
        debug.process.send_signal(signal.SIGTERM)
        assert debug.process.wait(pty.UI_TIMEOUT) == 130
        assert time.monotonic() - started < 2, "slow to stop"
        assert not app_processes(PACKAGE, home), "the app outlived lipan debug"
        assert not list(home.glob("tmp/.tmp*")), "left private files behind"
        print("ok: a signal ends a wait and removes the app and its files", flush=True)
    finally:
        debug.close()


def terminal(lipan, env, home):
    debug = pty.Dev(lipan, pty.ROOT, env, home / "stderr", command="debug",
                    args=["--example", "todo"])
    try:
        debug.wait("a prompt", lambda: "lipan>" in debug.screen.text(), pty.BUILD_TIMEOUT)
        debug.press(b"tree #draft\n")
        debug.wait("the draft", lambda: "text-box #draft" in debug.screen.text())
        debug.press(b"act click:#nope\n")
        debug.wait("a hint", lambda: "IDs on screen" in debug.screen.text())
        debug.press(b"\x04")
        debug.process.wait(pty.UI_TIMEOUT)
        assert debug.process.returncode == 0, debug.process.returncode
        assert termios.tcgetattr(debug.slave) == debug.modes
    finally:
        debug.close()

    # The reader leaves before the replies are done.
    args = [lipan, "debug", "--example", "todo"]
    piped = subprocess.Popen(args, cwd=pty.ROOT, env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    piped.stdout.readline()
    piped.stdout.close()
    _, errors = piped.communicate(b"tree\n" * 50, timeout=pty.UI_TIMEOUT)
    assert piped.returncode == 1 and b"panicked" not in errors, errors
    print("ok: the prompt, Ctrl+D and a closed pipe end cleanly", flush=True)


def main():
    if len(sys.argv) != 2:
        sys.exit(f"usage: {sys.argv[0]} <path to lipan>")
    lipan = Path(sys.argv[1]).resolve(strict=True)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    with tempfile.TemporaryDirectory(prefix="lipan-debug-") as directory:
        root = Path(directory).resolve()
        app = root / "app"
        (app / "src").mkdir(parents=True)
        (app / "Cargo.toml").write_text(pty.MANIFEST.replace(pty.PACKAGE, PACKAGE))
        (app / "src/main.rs").write_text(MAIN_RS)

        def run(*parts):
            for part in parts:
                check(part)

        def check(part):
            home = root / part.__name__
            (home / "tmp").mkdir(mode=0o700, parents=True)
            env = pty.private_env(home) | {"TMPDIR": str(home / "tmp")}
            env.setdefault("CARGO_BUILD_JOBS", "4")
            target = os.getenv("CARGO_TARGET_DIR", pty.ROOT / "target")
            env["CARGO_TARGET_DIR"] = str(Path(target).resolve())
            if part is crash:
                try:
                    part(lipan, app, env, home)
                finally:
                    subprocess.run(["cargo", "clean", "--quiet", "-p", PACKAGE], cwd=app, env=env)
            else:
                part(lipan, env, home)

        # Builds of Todo with other features replace each other's executable, so
        # those two parts take turns.
        with ThreadPoolExecutor() as pool:
            for result in [pool.submit(run, scenario, terminal), pool.submit(run, crash)]:
                result.result()


if __name__ == "__main__":
    main()
