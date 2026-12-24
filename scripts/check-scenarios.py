#!/usr/bin/env python3
"""Exercise record, replay and verify on Unix with the actual Todo app.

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


def smoke(lipan, home):
    env = pty.private_env(home)
    env["CARGO_TARGET_DIR"] = str(Path(os.getenv("CARGO_TARGET_DIR", pty.ROOT / "target")).resolve())

    def run(command, path, success=True):
        result = subprocess.run(
            [lipan, command, "--scenario", path, "--json", "--example", "todo"],
            cwd=pty.ROOT, env=env, capture_output=True, timeout=pty.BUILD_TIMEOUT,
        )
        assert result.returncode == (0 if success else 1), result
        data = json.loads(result.stdout)
        assert data["ok"] is success, data
        return data

    sample = pty.ROOT / "crates/lipan-cli/scenarios/todo.yaml"
    report = run("verify", sample)
    assert [r["viewport"] for r in report["runs"]] == ["80x24", "120x40"]
    assert all(len(r["steps"]) == 7 for r in report["runs"])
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
    check.write_text('{"version":1,"steps":[{"act":"type:private"},{"redacted":true}]}')
    failure = run("replay", check, False)
    assert not failure["runs"] and "type:private" not in json.dumps(failure), failure
    print("ok: narrow failure is actionable and redacted steps block replay")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as directory:
        smoke(Path(sys.argv[1]).resolve(strict=True), Path(directory))
