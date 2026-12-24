#!/usr/bin/env python3
"""Measure lipan dev saves through a complete replacement frame on a private Unix PTY."""

import argparse
import importlib
import json
import math
from pathlib import Path
import signal
import statistics
import subprocess
import sys
import tempfile
import time

smoke = importlib.import_module("check-dev-reload")
DRAFT = "sample"
PACKAGE = "lipan-reload-bench"


class Screen(smoke.Screen):
    # A diff can span several PTY reads. Sample only complete synchronized frames.
    frame = ""
    presented = None

    def control(self, args, final):
        super().control(args, final)
        if args == "?2026" and final == "l":
            self.frame = self.text()
            if self.presented is None and self.title in self.frame:
                self.presented = time.monotonic()
                self.first_frame = self.frame


def observe(dev, events, attempt, title):
    times = {}
    dev.screen.title = title
    dev.screen.presented = None

    def ready():
        if events.exists():
            # The writer can be partway through publishing the last record.
            for line in events.read_bytes().splitlines(keepends=True):
                if line.endswith(b"\n"):
                    event = json.loads(line)
                    if event.get("attempt") == attempt:
                        times[event["event"]] = event["elapsed_ms"]
            if times.keys() & {"build_failed", "superseded", "startup_failed"}:
                dev.fail(f"unexpected events for attempt {attempt}: {times}")
        return "ready" in times and dev.screen.presented is not None

    dev.wait(f"attempt {attempt} showing {title}", ready, smoke.BUILD_TIMEOUT)
    return times


def run(lipan, samples, private, env, app, reply):
    source = (smoke.ROOT / "examples/dev_reload.rs").read_text()
    heading = 'Text::new("Draft")'
    if source.count(heading) != 1:
        sys.exit("update the benchmark for the current dev_reload heading")
    main = app / "src/main.rs"
    main.write_text(source)
    events = private / "events.jsonl"
    launch = time.monotonic()
    dev = smoke.Dev(lipan, app, env, private / "stderr", args=["--events-jsonl", events])
    origin = time.monotonic()
    try:
        dev.screen = Screen(dev.press if reply else None)
        observe(dev, events, 1, "Clear draft")
        print(f"initial launch to frame: {(dev.screen.presented - launch) * 1000:.1f} ms")
        dev.press(b"\t" + DRAFT.encode())
        dev.wait("draft input", lambda: DRAFT in dev.screen.frame)
        print("attempt   edit   detect    cargo  handoff  startup    total   ready  (ms)")
        totals = []
        for attempt in range(2, samples + 3):
            logic = attempt == samples + 2
            title = f"Length {len(DRAFT)}" if logic else f"Revision {attempt}"
            replacement = (
                'Text::new(format!("Length {}", ctx.state.text().len()))'
                if logic else f'Text::new("{title}")'
            )
            main.write_text(source.replace(heading, replacement))
            saved = time.monotonic()
            times = observe(dev, events, attempt, title)
            if DRAFT not in dev.screen.first_frame:
                dev.fail(f"draft missing after attempt {attempt}")
            first = (dev.screen.presented - origin) * 1000
            start = (saved - origin) * 1000
            detect = times["build_started"] - start
            cargo = times["build_succeeded"] - times["build_started"]
            handoff = times["starting"] - times["build_succeeded"]
            startup = first - times["starting"]
            total = first - start
            ready = times["ready"] - start
            kind = "logic" if logic else "label"
            print(f"{attempt:7} {kind:>6} {detect:8.1f} {cargo:8.1f} {handoff:8.1f} "
                  f"{startup:8.1f} {total:8.1f} {ready:7.1f}", flush=True)
            if not logic:
                totals.append(total)
        dev.press(b"x")
        dev.wait("updated logic", lambda: f"Length {len(DRAFT) + 1}" in dev.screen.frame)
        dev.press(b"\x1b")
        dev.expect_exit(success=True)
        p95 = sorted(totals)[math.ceil(samples * 0.95) - 1]
        print(f"{samples} warm labels: median {statistics.median(totals):.1f} ms, p95 {p95:.1f} ms")
    finally:
        dev.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("lipan", type=Path, help="path to the lipan executable")
    parser.add_argument("--samples", type=int, default=5, help="warm label edits before the logic edit")
    parser.add_argument("--reply", action="store_true", help="answer DA1 probes on the PTY")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    lipan = args.lipan.resolve(strict=True)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(143))
    with tempfile.TemporaryDirectory(prefix="lipan-bench-") as directory:
        private = Path(directory).resolve()
        home, app = private / "home", private / "app"
        home.mkdir(mode=0o700)
        (app / "src").mkdir(parents=True)
        manifest = smoke.MANIFEST.replace(smoke.PACKAGE, PACKAGE)
        (app / "Cargo.toml").write_text(manifest + 'serde_json = "1"\n')
        env = smoke.private_env(home)
        target = Path(env["CARGO_TARGET_DIR"]).with_name(PACKAGE)
        env["CARGO_TARGET_DIR"] = str(target)
        print("PTY: " + ("DA1 replies" if args.reply else "silent"))
        print(f"profile: dev, viewport: {smoke.COLS}x{smoke.ROWS}, target: {target}", flush=True)
        for tool in ("rustc", "cargo"):
            subprocess.run([tool, "--version"], env=env, check=True)
        try:
            run(lipan, args.samples, private, env, app, args.reply)
        finally:
            subprocess.run(["cargo", "clean", "--quiet", "-p", PACKAGE], cwd=app, env=env)


if __name__ == "__main__":
    main()
