#!/usr/bin/env python3
"""Smoke test `lipan dev` end to end on a private Unix PTY.

    cargo build -p lipan-cli
    python3 -B scripts/check-dev-reload.py target/debug/lipan

Edits a throwaway app and checks that it is rebuilt in the background, survives a
compile error and keeps its state across reloads. The first run compiles tui-lipan.
"""

import json
import socket
import subprocess

import cli_smoke as common
from cli_smoke import BUILD_TIMEOUT, Dev

PACKAGE = "lipan-dev-reload-smoke"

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


def smoke(lipan, app, env, private):
    main = app / "src/main.rs"
    hold, building = private / "hold", private / "building"
    dark, green = (10, 20, 30), (20, 90, 40)

    def edit(*changes):
        source = main.read_text()
        for old, new in changes:
            assert source.count(old) == 1, old
            source = source.replace(old, new)
        common.save(main, source)

    asset, flag = private / "theme.txt", private / "broken"
    asset.write_text("day mode")
    events = private / "events.jsonl"
    control = private / "control.sock"
    env = env | {"TUI_LIPAN_CONTROL": str(control)}

    def launch(interactive=False):
        args = ["--events-jsonl", events, "--watch", asset, "--explain-restore",
                "--", asset, flag]
        return Dev(lipan, app, env, private / "stderr.log", interactive, args)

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
        # However far apart, all saves during one build make one more build.
        names = ["obsolete", "one", "two", "three", "four", "beta"]
        for old, new in zip(names, names[1:]):
            edit((f'"{old}"', f'"{new}"'))
        common.save(asset, "dusk mode")
        hold.unlink()
        second = dev.started("beta", 2, green, replaces=first)
        ready(second)
        assert dev.output.count(b"\x1b[c") == 1, "repeated a silent startup probe"
        rows = records()
        assert rows[-1]["restore"]["restored"] == 1
        assert rows[-1]["attempt"] == 3, rows
        outdated = [row["event"] for row in rows if row["attempt"] == 2]
        assert outdated == ["build_started", "superseded"], rows
        final = next(row for row in rows if row["attempt"] == 3)
        assert set(final["paths"]) == {str(main), str(asset)}, final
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
        common.save(asset, "night mode")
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
        common.save(main, broken)
        restored = dev.started("delta", 10, green, replaces=original)
        ready(restored, "recovered")
        assert records()[-1]["restore"]["restored"] == 1
        # In place, as some editors save. A build of a half-written file may fail first.
        main.write_text(good.replace('"delta"', '"fixed"'))
        fixed = dev.started("fixed", 10, green, replaces=restored)
        ready(fixed)
        # Three startup probes plus the two drains on handoff.
        assert dev.output.count(b"\x1b[c") == 5, "lost a responding host probe or exit drain"
        print("ok: startup failure restored the draft and watching continued", flush=True)

        # Exit while the new runner owns raw mode, bypassing TerminalGuard.
        # Recovery must reset the console before starting the good app again.
        common.save(main, good.replace("    fn view(", """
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
        common.save(main, broken)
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


def check(lipan, private):
    env = common.private_env(private / "home")
    with common.throwaway_app(private / "app", PACKAGE, common.COUNTER_RS, env) as app:
        gate = json.dumps(str(private), ensure_ascii=False)
        (app / "build.rs").write_text(BUILD_RS.replace("GATE", gate))
        # Compile dependencies with visible progress before taking over the PTY.
        subprocess.run(["cargo", "build"], cwd=app, env=env, check=True)
        smoke(lipan, app, env, private)


if __name__ == "__main__":
    common.main(check)
