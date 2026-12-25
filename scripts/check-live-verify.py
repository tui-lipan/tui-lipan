#!/usr/bin/env python3
"""Exercise lipan dev --verify on Unix, both headless and on a private PTY.

    cargo build -p lipan-cli
    python3 -B scripts/check-live-verify.py target/debug/lipan
"""

import json
import os
from pathlib import Path
import select
import signal
import subprocess

import cli_smoke as smoke

PACKAGE = "lipan-live-verify-smoke"
SOURCE = smoke.COUNTER_RS.replace(".bg(COLOR)).into()", '.bg(COLOR)).automation_id("counter")')


def edit_scenario(path, label, slow=False):
    # Each verification should start from zero.
    smoke.save(path, json.dumps({
        "version": 1,
        "viewports": ["80x24", "120x40"],
        "steps": [
            # As long as a request may take, so that a new save always interrupts it.
            *([{"act": "sleep:4500"}] if slow else []),
            {"act": "key:a"},
            {"expect": {"id": "counter", "text_contains": f"{label} count=1 "}},
        ],
    }))


def check_report(report, ok, directory=False):
    assert report["ok"] is ok, report
    scenarios = report["scenarios"]
    expected = ["increment.json", "initial.yaml"] if directory else ["increment.json"]
    assert [Path(s["path"]).name for s in scenarios] == expected, report
    if directory:
        assert scenarios[1]["ok"] is True, report
    counter = scenarios[0]
    assert counter["ok"] is ok, report
    assert [r["viewport"] for r in counter["runs"]] == ["80x24", "120x40"], report
    for run in counter["runs"]:
        assert run["ok"] is ok, run
        assert [step["ok"] for step in run["steps"]] == [True, ok], run
        if not ok:
            assert "counter" in run["error"], run
            failure = run["failure"]
            assert failure["targets"][0]["nodes"][0]["automation_id"] == "counter", failure
            command = failure["reproduce"]["command"]
            assert f"--viewport {run['viewport']} " in command and PACKAGE in command, command
            assert "dev-reload" not in command and "theme.txt" not in command, command
            assert failure["reproduce"]["omitted"] == ["app arguments"], failure


def headless(lipan, app, env, args, scenario):
    main = app / "src/main.rs"
    command = [lipan, "dev", "--verify", scenario.parent, "--json", *args]
    proc = subprocess.Popen(
        command, cwd=app, env=env, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        start_new_session=True,
    )
    pending = b""

    def expect(event, timeout=smoke.UI_TIMEOUT):
        nonlocal pending
        while b"\n" not in pending:
            if not select.select([proc.stdout], [], [], timeout)[0]:
                raise AssertionError(f"timed out waiting for {event}: {pending!r}")
            chunk = os.read(proc.stdout.fileno(), 65536)
            assert chunk, f"stdout closed before {event}: {pending!r}"
            pending += chunk
        line, pending = pending.split(b"\n", 1)
        record = json.loads(line)
        assert record["event"] == event, (event, record)
        return record

    def verify(ok):
        expect("verify_started")
        check_report(expect("verify_finished"), ok, directory=True)

    try:
        expect("build_started")
        expect("build_succeeded", smoke.BUILD_TIMEOUT)
        verify(True)
        edit_scenario(scenario, "beta")
        verify(False)
        print("ok: editing a scenario reruns the directory without rebuilding", flush=True)

        smoke.save(main, SOURCE + '\ncompile_error!("broken edit");\n')
        expect("build_started")
        error = expect("build_failed", smoke.BUILD_TIMEOUT)
        assert "broken edit" in error["error"], error
        smoke.save(main, SOURCE.replace('"alpha"', '"beta"'))
        expect("build_started")
        expect("build_succeeded", smoke.BUILD_TIMEOUT)
        verify(True)
        edit_scenario(scenario, "stale", slow=True)
        expect("verify_started")
        edit_scenario(scenario, "beta")
        expect("verify_superseded")
        verify(True)
        print("ok: a new save supersedes a pending failure", flush=True)
        proc.send_signal(signal.SIGINT)
        expect("stopped")
        tail, _ = proc.communicate(timeout=smoke.UI_TIMEOUT)
        assert proc.returncode == 0, proc.returncode
        assert pending + tail == b"", "unexpected output after stopped"
        print("ok: fixed build passes the edited scenario and SIGINT ends the watch", flush=True)
    finally:
        if proc.poll() is None:
            smoke.stop(os.killpg, proc.pid, signal.SIGTERM)
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                smoke.stop(os.killpg, proc.pid)
                proc.wait()
        proc.stdout.close()


def interactive(lipan, app, env, args, scenario, private):
    events = private / "events.jsonl"
    options = ["--verify", scenario, "--events-jsonl", events, *args]
    dev = smoke.Dev(lipan, app, env, private / "stderr.log", args=options)
    color = (10, 20, 30)

    def records(kind):
        rows = (json.loads(line) for line in events.read_bytes().splitlines(True)
                if line.endswith(b"\n"))
        return [r for r in rows if r["event"] == kind]

    def verify(number, ok):
        dev.wait(f"verification {number}", lambda: len(records("verify_finished")) >= number)
        check_report(records("verify_finished")[number - 1], ok)

    def ready(pid):
        dev.wait(f"ready pid {pid}", lambda: any(r["pid"] == pid for r in records("ready")))

    try:
        first = dev.started("beta", 0, color)
        ready(first)
        verify(1, True)
        dev.press(b"a")
        dev.expect("beta", 1, color, first)

        edit_scenario(scenario, "gamma")
        verify(2, False)
        dev.wait("the report", lambda: (private / "stderr.log").read_text().count("Reproduce") == 2)
        dev.press(b"a")
        dev.expect("beta", 2, color, first)
        assert len(records("build_started")) == 1
        print("ok: a failed assertion leaves the same app accepting keys", flush=True)

        smoke.save(app / "src/main.rs", SOURCE.replace('"alpha"', '"gamma"'))
        second = dev.started("gamma", 2, color, replaces=first)
        ready(second)
        verify(3, True)
        dev.press(b"a")
        dev.expect("gamma", 3, color, second)
        dev.press(b"q")
        dev.expect_exit(success=True)
        assert records("stopped")
        print("ok: reload preserves live state and verifies with fresh state", flush=True)
    finally:
        dev.close()


def check(lipan, private):
    env = smoke.private_env(private / "home")
    asset = private / "theme.txt"
    asset.write_text("day mode")
    args = ["--bin", PACKAGE, "--", asset, private / "broken"]
    with smoke.throwaway_app(private / "app", PACKAGE, SOURCE, env) as app:
        scenarios = app / "scenarios"
        scenarios.mkdir()
        (scenarios / "initial.yaml").write_text(
            "version: 1\nsteps:\n  - expect: { id: counter, text_contains: 'count=0 ' }\n"
        )
        scenario = scenarios / "increment.json"
        edit_scenario(scenario, "alpha")
        headless(lipan, app, env, args, scenario)
        interactive(lipan, app, env, args, scenario, private)


if __name__ == "__main__":
    smoke.main(check)
