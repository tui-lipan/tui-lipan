#!/usr/bin/env python3
"""Exercise record, replay and verify on Unix with the actual Todo app, then
the failure reports of a throwaway app that crashes and hangs.

cargo build -p lipan-cli
python3 -B scripts/check-scenarios.py target/debug/lipan
"""

import importlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile

pty = importlib.import_module("check-dev-reload")
login = importlib.import_module("check-debug")
PACKAGE = "lipan-failure-smoke"


def reproduce(lipan, failure, cwd, env):
    """Run the printed command as a user would, with lipan on the PATH."""
    path = f"{lipan.parent}{os.pathsep}{env['PATH']}"
    result = subprocess.run(
        ["sh", "-c", failure["reproduce"]["command"]], cwd=cwd, env=env | {"PATH": path},
        capture_output=True, text=True, timeout=pty.BUILD_TIMEOUT,
    )
    assert result.returncode == 1, result
    return result.stdout


def failures(lipan, home):
    app = home / "login app"
    (app / "src").mkdir(parents=True)
    (app / "Cargo.toml").write_text(pty.MANIFEST.replace(pty.PACKAGE, PACKAGE))
    (app / "src/main.rs").write_text(login.MAIN_RS.replace(
        'Msg::Crash => panic!("smoke crash"),',
        """Msg::Crash if std::env::args().any(|arg| arg == "--hang") => {
                std::thread::sleep(std::time::Duration::from_secs(60));
            }
            Msg::Crash => panic!("smoke crash"),""",
    ))
    env = pty.private_env(home)
    env["CARGO_TARGET_DIR"] = str(Path(os.getenv("CARGO_TARGET_DIR", pty.ROOT / "target")).resolve())
    env.setdefault("CARGO_BUILD_JOBS", "4")

    def fail(name, steps, *args, text=False):
        case = home / f"{name}'s case.json"
        case.write_text(json.dumps({"version": 1, "steps": steps}))
        result = subprocess.run(
            [lipan, "verify", *([] if text else ["--json"]), "--scenario", case,
             "--features", "tui-lipan/devtools", "--bin", PACKAGE, *args],
            cwd=app, env=env, capture_output=True, text=True, timeout=pty.BUILD_TIMEOUT,
        )
        assert result.returncode == 1 and "hunter" not in result.stdout, result
        assert "--hang" not in result.stdout, result
        return result.stdout if text else json.loads(result.stdout)["runs"][0]["failure"]

    try:
        password = [
            {"act": "focus:#password; type:hunter2"},
            {"expect": {"id": "password", "value": "hunter3"}},
        ]
        failure = fail("password", password)
        node = failure["targets"][0]["nodes"][0]
        assert node["sensitivity"] == "masked" and node["focused"], failure
        assert failure["expect"]["value"] == "(hidden)", failure
        shown = fail("password", password, text=True)
        assert "#password is text-box" in shown and "Reproduce" in shown, shown

        failure = fail("covered", [
            {"act": "click:#help"}, {"act": "click:#user"},
            {"expect": {"id": "user", "focused": True}},
        ])
        assert failure["step"] == 3 and "code" not in failure, failure
        assert failure["targets"][0]["devtools"]["covered_by"] == "Modal", failure
        failure = fail("missing", [{"act": "focus:#user; click:#hlep"}])
        assert failure["code"] == "NO_MATCH", failure
        assert failure["targets"][0]["selector"] == "#hlep", failure
        assert failure["targets"][0]["ids"][0] == "#help", failure
        assert failure["focused"]["automation_id"] == "user", failure
        print("ok: reports name the target and what covers it, without typed text", flush=True)

        failure = fail("crash", [{"act": "click:#crash"}])
        assert failure["kind"] == "exited" and "exited" in failure["error"], failure
        assert "smoke crash" in reproduce(lipan, failure, app, env)
        failure = fail("hang", [{"act": "click:#crash"}], "--", "--hang")
        assert failure["kind"] == "unresponsive", failure
        assert failure["reproduce"]["omitted"] == ["app arguments"], failure
        print("ok: a crash and a hang are told apart and the crash command shows the panic", flush=True)
    finally:
        subprocess.run(["cargo", "clean", "--quiet", "-p", PACKAGE], cwd=app, env=env)


def smoke(lipan, home):
    env = pty.private_env(home)
    env["CARGO_TARGET_DIR"] = str(Path(os.getenv("CARGO_TARGET_DIR", pty.ROOT / "target")).resolve())

    def run(command, path, success=True, *extra):
        result = subprocess.run(
            [lipan, command, "--scenario", path, "--json", "--example", "todo", *extra],
            cwd=pty.ROOT, env=env, capture_output=True, timeout=pty.BUILD_TIMEOUT,
        )
        assert result.returncode == (0 if success else 1), result
        data = json.loads(result.stdout)
        assert data["ok"] is success, data
        return data

    sample = pty.ROOT / "crates/lipan-cli/scenarios/todo.yaml"
    report = run("verify", sample)
    assert [r["viewport"] for r in report["runs"]] == ["80x24", "120x40"]
    assert all(len(r["steps"]) == 7 and "failure" not in r for r in report["runs"])
    print("ok: keyboard flow at two viewport sizes", flush=True)

    recording = home / "input.json"
    debug = home / "debug.log"
    record_env = env | {"TUI_LIPAN_DEBUG": "1", "TUI_LIPAN_DEBUG_FILE": str(debug)}
    app = pty.Dev(lipan, pty.ROOT, record_env, home / "record.log", command="record",
                  args=["--output", recording, "--example", "todo"])
    try:
        app.wait("Todo", lambda: "Todos" in app.screen.text(), pty.BUILD_TIMEOUT)
        app.press(b"tea; milk")
        app.wait("draft", lambda: "tea; milk" in app.screen.text())
        app.press(b"\x11")  # Ctrl+Q
        app.expect_exit(success=True)
    finally:
        app.close()
    assert not debug.exists(), "record leaked keystrokes to inherited debug log"
    assert recording.stat().st_mode & 0o077 == 0
    scenario = json.loads(recording.read_text())
    assert scenario["viewport"] == "80x24"
    scenario["steps"].append({"expect": {"id": "draft", "value": "tea; milk"}})
    check = home / "replay.json"
    check.write_text(json.dumps(scenario))
    run("replay", check)
    print("ok: native recording replays the exact draft", flush=True)

    scenario["steps"].extend([
        {"act": "type:A; repeat:A; repeat:,"},
        {"expect": {"id": "draft", "value": "tea; milkAA,"}},
    ])
    check.write_text(json.dumps(scenario))
    run("replay", check)
    print("ok: repeated literal keys preserve case and punctuation", flush=True)

    # Keep sending input after the limit. The terminal must remain usable until
    # the user quits and the recorded portion must never pass as a complete run.
    overflow = home / "partial.json"
    app = pty.Dev(lipan, pty.ROOT, env, home / "overflow.log", command="record",
                  args=["--output", overflow, "--example", "todo"])
    try:
        app.wait("Todo", lambda: "Todos" in app.screen.text(), pty.BUILD_TIMEOUT)
        for _ in range(42):
            app.press(b"\x7f" * 100)
        app.press(b"still running")
        app.wait("live input after overflow", lambda: "still running" in app.screen.text())
        app.press(b"\x11")
        app.expect_exit(success=False)
        assert "4096-step limit" in app.log(), app.log()
    finally:
        app.close()
    partial = json.loads(overflow.read_text())
    assert partial["truncated"] and len(partial["steps"]) in (4095, 4096)
    failure = run("replay", overflow, False)
    assert not failure["runs"] and "incomplete" in failure["error"], failure
    print("ok: overflow preserves input and blocks partial replay", flush=True)

    check.write_text(sample.read_text().replace("min_width: 20", "min_width: 40"))
    narrow, wide = run("verify", check, False)["runs"]
    assert not narrow["ok"] and wide["ok"], (narrow, wide)
    assert all(s in narrow["error"] for s in ("draft", "40", "24")), narrow
    failure = narrow["failure"]
    assert failure["version"] == 1 and failure["kind"] == "assertion", failure
    assert (failure["viewport"], failure["step"]) == ("80x24", 1), failure
    assert failure["targets"][0]["nodes"][0]["bounds"]["w"] == 24, failure
    assert failure["targets"][0]["nodes"][0]["neighbors"][0]["automation_id"] == "add", failure
    assert "failure" not in wide
    shown = reproduce(lipan, failure, pty.ROOT, env)
    assert "min_width" in shown and "120x40" not in shown, shown
    check.write_text('{"version":1,"steps":[{"act":"type:private"},{"redacted":true}]}')
    failure = run("replay", check, False)
    assert not failure["runs"] and "type:private" not in json.dumps(failure), failure
    print("ok: narrow failure is actionable and redacted steps block replay")

    # Keep failures inside the disposable home. No environment flag should
    # turn a verification pass into a baseline update.
    env.update(TMPDIR=str(home), TUI_LIPAN_UPDATE_BASELINES="1")
    visual = sample.with_name("todo-visual.yaml")
    baseline_dir = home / "accepted"
    flags = ["--baseline-dir", baseline_dir]

    def shots(report):
        return [r["steps"][2]["visual"] for r in report["runs"]]

    # A blank, highly compressible image could otherwise allocate hundreds
    # of MiB before the encoded response limit kicks in.
    for viewport, actions in [("1024x512", []), ("80x24", [{"act": "resize:257x256"}])]:
        check.write_text(json.dumps({
            "version": 1, "viewport": viewport,
            "steps": [*actions, {"screenshot": "oversized"}],
        }))
        oversized = run("verify", check, False, *flags, "--update-baselines")["runs"][0]
        step = oversized["steps"][-1]
        assert step["visual"]["status"] == "error" and "65536" in step["error"], oversized
        assert not baseline_dir.exists()
    print("ok: screenshot limits apply on startup and after resize", flush=True)

    missing = shots(run("verify", visual, False, *flags))
    assert [s["status"] for s in missing] == ["missing", "missing"]
    assert not baseline_dir.exists()
    assert all(Path(s["actual_path"]).is_file() for s in missing)

    created = shots(run("verify", visual, True, *flags, "--update-baselines"))
    assert [s["status"] for s in created] == ["created", "created"], created
    narrow, wide = [Path(s["baseline_path"]) for s in created]
    assert [narrow.name, wide.name] == ["draft-80x24.png", "draft-120x40.png"]
    original = narrow.read_bytes()
    assert original != wide.read_bytes() and narrow.stat().st_mode & 0o077 == 0
    assert all(s["status"] == "match" for s in shots(run("replay", visual, True, *flags)))

    changed = visual.read_text().replace("buy milk", "buy bread")
    check.write_text(changed)
    for shot in shots(run("verify", check, False, *flags)):
        assert shot["status"] == "changed", shot
        assert 0 < shot["changed_pixels"] < shot["total_pixels"]
        assert shot["ratio"] == shot["changed_pixels"] / shot["total_pixels"]
        diff = Path(shot["diff_path"])
        assert diff.read_bytes().startswith(b"\x89PNG") and diff.parent.stat().st_mode & 0o077 == 0
        assert diff.read_bytes() != Path(shot["actual_path"]).read_bytes()
    assert narrow.read_bytes() == original
    check.write_text(changed + "  - expect: { id: draft, min_width: 40 }\n")
    run("verify", check, False, *flags, "--update-baselines")
    assert narrow.read_bytes() == original, "failed run replaced baseline"

    narrow.write_bytes(wide.read_bytes())
    resized, matched = shots(run("verify", visual, False, *flags))
    assert resized["status"] == "size_changed" and matched["status"] == "match"
    assert resized["baseline_size"] != resized["actual_size"]
    assert shots(run("verify", visual, True, *flags, "--update-baselines"))[0]["status"] == "updated"
    assert narrow.read_bytes() == original
    print("ok: screenshot creation, replay, pixel/size diffs and explicit updates")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory).resolve()
        for check in (smoke, failures):
            home = root / check.__name__
            home.mkdir(mode=0o700)
            check(Path(sys.argv[1]).resolve(strict=True), home)
