#!/usr/bin/env python3
"""Exercise lipan debug on Unix over pipes and on a private PTY.

    cargo build -p lipan-cli
    python3 -B scripts/check-debug.py target/debug/lipan

Steps through the Todo scenario, then debugs a throwaway app with a password
field, a covered button and a crash. The first run compiles tui-lipan.
"""

from concurrent.futures import ThreadPoolExecutor
import json
import os
from pathlib import Path
import select
import signal
import subprocess
import termios
import time

import cli_smoke as common

PACKAGE = "lipan-debug-smoke"
TODO = common.ROOT / "crates/lipan-cli/scenarios/todo.yaml"


def app_processes(home):
    # The kernel appends " (deleted)" to the name of a replaced executable.
    return [pid for pid, name in common.processes(home).items() if name.split(" ")[0] == PACKAGE]


class Debug:
    """One JSON session, driven the way an agent would, a command at a time."""

    def __init__(self, lipan, cwd, env, *args):
        with Path(env["HOME"], "debug.log").open("ab") as stderr:
            self.process = subprocess.Popen(
                [lipan, "debug", "--json", *args], cwd=cwd, env=env, stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=stderr, start_new_session=True,
            )
        self.pending = b""
        self.started = self.reply("start", common.BUILD_TIMEOUT)

    def reply(self, command, timeout=common.UI_TIMEOUT):
        while b"\n" not in self.pending:
            ready = select.select([self.process.stdout], [], [], timeout)[0]
            assert ready, f"timed out waiting for {command}"
            chunk = os.read(self.process.stdout.fileno(), 1 << 20)
            assert chunk, f"no reply to {command}"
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
    debug = Debug(lipan, common.ROOT, env, "--example", "todo", "--scenario", shot)
    try:
        assert "secret" not in json.dumps(debug("scenario"))
        visual = debug("continue", ok=False)["steps"][-1]["visual"]
        actual = Path(visual["actual_path"])
        assert visual["status"] == "missing" and actual.is_file(), visual
        debug("quit")
        assert debug.process.wait(common.UI_TIMEOUT) == 1
        assert not actual.exists() and not list((home / "tmp").iterdir()), "left images behind"
        print("ok: listed steps hide text and screenshots last as long as the session", flush=True)
    finally:
        debug.close()

    debug = Debug(lipan, common.ROOT, env, "--example", "todo", "--scenario", wrong,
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
        assert debug.process.wait(common.UI_TIMEOUT) == 1, "a failed command needs an exit status"
    finally:
        debug.close()
    report = json.loads(common.run(
        [lipan, "replay", "--json", "--example", "todo", "--scenario", saved], common.ROOT, env,
    ))
    assert report["ok"], report
    assert report["runs"][0]["viewport"] == "100x30"
    print("ok: the saved steps replay without the dropped ones", flush=True)


def crash(lipan, app, env, home):
    waiting = home / "waiting"
    debug = Debug(lipan, app, env, "--bin", PACKAGE,
                  "--features", "tui-lipan/devtools,tui-lipan/ui-snapshot-png",
                  "--", f"--marker={waiting}")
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
        change = common.run([lipan, "diff", before, after, "--json"], home, env)
        assert "hunter2" not in change and "ada" in change, change
        assert json.loads(change)["ok"], change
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
        apps = app_processes(home)
        assert len(apps) == 1, apps
        print("ok: a crash keeps its history and stderr, and restart recovers", flush=True)

        # A long wait must not hold up the exit or leave the app running.
        waiting.unlink()
        started = time.monotonic()
        debug.process.stdin.write(b"act click:#help; sleep:4500\n")
        debug.process.stdin.flush()
        while not waiting.exists():
            assert time.monotonic() - started < 4, "the action did not start"
            time.sleep(0.01)
        debug.process.send_signal(signal.SIGTERM)
        assert debug.process.wait(common.UI_TIMEOUT) == 130
        assert time.monotonic() - started < 4.5, "waited for the action to end"
        assert not app_processes(home), "the app outlived lipan debug"
        assert not list(home.glob("tmp/.tmp*")), "left private files behind"
        print("ok: a signal ends a wait and removes the app and its files", flush=True)
    finally:
        debug.close()


def terminal(lipan, env, home):
    debug = common.Dev(lipan, common.ROOT, env, home / "stderr.log", command="debug",
                    args=["--example", "todo"])
    try:
        debug.wait("a prompt", lambda: "lipan>" in debug.screen.text(), common.BUILD_TIMEOUT)
        debug.press(b"tree #draft\n")
        debug.wait("the draft", lambda: "text-box #draft" in debug.screen.text())
        debug.press(b"act click:#nope\n")
        debug.wait("a hint", lambda: "IDs on screen" in debug.screen.text())
        debug.press(b"\x04")
        debug.process.wait(common.UI_TIMEOUT)
        assert debug.process.returncode == 0, debug.process.returncode
        assert termios.tcgetattr(debug.slave) == debug.modes
    finally:
        debug.close()

    # The reader leaves before the replies are done.
    args = [lipan, "debug", "--example", "todo"]
    piped = subprocess.Popen(args, cwd=common.ROOT, env=env, stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                             start_new_session=True)
    try:
        assert select.select([piped.stdout], [], [], common.BUILD_TIMEOUT)[0], "no first reply"
        piped.stdout.readline()
        piped.stdout.close()
        _, errors = piped.communicate(b"tree\n" * 50, timeout=common.UI_TIMEOUT)
        assert piped.returncode == 1 and b"panicked" not in errors, errors
    finally:
        if piped.poll() is None:
            os.killpg(piped.pid, signal.SIGKILL)
            piped.wait()
    print("ok: the prompt, Ctrl+D and a closed pipe end cleanly", flush=True)


def check(lipan, root):
    def todo():
        for part in (scenario, terminal):
            home = root / part.__name__
            part(lipan, common.private_env(home), home)

    def login():
        home = root / "crash"
        env = common.private_env(home)
        with common.throwaway_app(root / "app", PACKAGE, common.LOGIN_RS, env) as app:
            crash(lipan, app, env, home)

    # Builds of Todo with other features replace each other's executable, so
    # those two parts take turns.
    with ThreadPoolExecutor() as pool:
        for result in [pool.submit(todo), pool.submit(login)]:
            result.result()


if __name__ == "__main__":
    common.main(check)
