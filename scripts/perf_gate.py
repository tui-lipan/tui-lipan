#!/usr/bin/env python3
"""Catch rendering, allocation and input latency regressions. See docs/perf.md#regression-gate.

Exit status: 0 pass, 1 regression, 2 the gate itself failed, 3 timing was inconclusive.
"""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from terminal_latency import rank

ROOT = Path(__file__).resolve().parents[1]
BENCH = Path("benches/perf_gate.rs")
BASELINE = ROOT / "benches/perf_gate.json"
COMMAND = "python3 scripts/perf_gate.py"
FEATURES = "markdown,terminal,syntax-lipan"
PASS, REGRESSION, BROKEN, INCONCLUSIVE = 0, 1, 2, 3

# Counts repeat exactly on one toolchain. The slack on allocations absorbs changes in std and in
# dependencies, which CI resolves without a lockfile. Nothing outside the framework moves the rest.
LIMITS = {
    "allocations": 1.05,
    "allocated_bytes": 1.05,
    "frames": 1.0,
    "damaged_cells": 1.0,
    "wait_us": 1.0,
}
HINTS = {
    "allocations": "More allocations. The phases that grew are listed with it.",
    "allocated_bytes": "Larger allocations or copies. The phases that grew are listed with it.",
    "frames": "More frames per interaction. Look for repeated dirty marks or animation ticks.",
    "damaged_cells": "More cells repainted. Look for a wider style, layout or damage change.",
    "wait_us": "The answer waits for the clock. Look for a timer, frame pacing or a missed wake.",
}
# Which metric has to catch each fault that benches/perf_gate.rs can inject.
FAULTS = {"allocations": "allocated_bytes", "damage": "damaged_cells", "wait": "wait_us"}
# Seconds. A hung build or workload is a failure of the gate and must not hang its caller.
BUILD_TIMEOUT = 900
RUN_TIMEOUT = 120
TIME_LIMIT = 1.10
MIN_ROUNDS = 12


class GateError(Exception):
    """The gate could not measure or compare. Not a verdict on performance."""


def count(value):
    return type(value) is int and value >= 0


def load_baseline():
    """Read the committed baseline, or say what is wrong with it."""
    name = BASELINE.relative_to(ROOT)
    fix = f"restore it or run `{COMMAND} check --update`"
    try:
        baseline = json.loads(BASELINE.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise GateError(f"cannot read {name}: {error}: {fix}") from error
    problem = baseline_problem(baseline)
    if problem:
        raise GateError(f"malformed {name}: {problem}: {fix}")
    return baseline


def baseline_problem(baseline):
    if not isinstance(baseline, dict):
        return "expected an object"
    if not isinstance(baseline.get("recorded_with"), str):
        return "recorded_with is not a string"
    if not count(baseline.get("interactions")):
        return "interactions is not a count"
    workloads = baseline.get("workloads")
    if not isinstance(workloads, dict) or not workloads:
        return "workloads is not a filled object"
    for name, workload in workloads.items():
        metrics = workload.get("metrics") if isinstance(workload, dict) else None
        if not isinstance(metrics, dict) or metrics.keys() != LIMITS.keys():
            return f"{name}.metrics does not hold {', '.join(LIMITS)}"
        if bad := [m for m, value in metrics.items() if not count(value)]:
            return f"{name}.metrics.{bad[0]} is not a count"
        phases = workload.get("phases")
        if not isinstance(phases, dict) or not all(
            isinstance(pair, list) and len(pair) == 2 and all(map(count, pair))
            for pair in phases.values()
        ):
            return f"{name}.phases does not hold pairs of counts"
    return None


def growth(old, new):
    return round(new / old, 4) if old else (1.0 if not new else None)


def grown_phases(old, new, column):
    """Phases of one workload that grew, largest growth first."""
    names = old.keys() | new.keys()
    pairs = [(n, old.get(n, [0, 0])[column], new.get(n, [0, 0])[column]) for n in names]
    grown = sorted((p for p in pairs if p[2] > p[1]), key=lambda p: (p[1] - p[2], p[0]))
    return [{"phase": n, "baseline": a, "current": b} for n, a, b in grown]


def evaluate(baseline, current):
    """Judge every metric of every workload. Regressions come first."""
    if (baseline["interactions"] != current["interactions"]
            or baseline["workloads"].keys() != current["workloads"].keys()):
        raise GateError(
            "the workloads differ from the baseline: "
            f"review them and run `{COMMAND} check --update`"
        )
    results = []
    for workload, new in current["workloads"].items():
        old = baseline["workloads"][workload]
        for metric, limit in LIMITS.items():
            before, after = old["metrics"][metric], new["metrics"][metric]
            status = "pass"
            if after > before * limit:
                status = "regression"
            elif after * limit < before:
                status = "improved"
            row = {
                "workload": workload, "metric": metric, "baseline": before, "current": after,
                "ratio": growth(before, after), "limit": limit, "status": status,
            }
            if status == "regression":
                row["hint"] = HINTS[metric]
                if metric.startswith("alloc"):
                    column = int(metric == "allocated_bytes")
                    row["phases"] = grown_phases(old["phases"], new["phases"], column)
            results.append(row)
    order = ("regression", "improved", "pass")
    return sorted(results, key=lambda row: order.index(row["status"]))


def judge_times(base, candidate, limit=TIME_LIMIT):
    """Compare paired rounds with exact one-sided bounds on the median ratio."""
    names = [(w, p) for w in candidate[0] for p in ("p50_ns", "p95_ns")]
    rounds = len(candidate)
    results = []
    for workload, metric in names:
        ratios = sorted(c[workload][metric] / b[workload][metric]
                        for b, c in zip(base, candidate, strict=True))
        # Passing takes every upper bound. Any one lower bound can fail the run, so share the
        # error rate between them.
        upper = ratios[-rank(rounds, 20)]
        lower = ratios[rank(rounds, 20 * len(names)) - 1]
        status = "pass" if upper <= limit else "regression" if lower > limit else "inconclusive"
        middle = rounds // 2
        results.append({
            "workload": workload, "metric": metric,
            "baseline": sorted(b[workload][metric] for b in base)[middle],
            "current": sorted(c[workload][metric] for c in candidate)[middle],
            "ratio": round((ratios[middle] + ratios[~middle]) / 2, 4),
            "lower": round(lower, 4), "upper": round(upper, 4),
            "limit": limit, "status": status,
        })
    order = ("regression", "inconclusive", "pass")
    return sorted(results, key=lambda row: order.index(row["status"]))


def verdict(results):
    statuses = {row["status"] for row in results}
    return next((s for s in ("regression", "inconclusive") if s in statuses), "pass")


def table(report):
    timed = report["command"] == "time"
    head = ["Workload", "Metric", "Baseline", "Current", "Ratio", "Limit", "Status"]
    lines = [f"| {' | '.join(head)} |", "| --- | --- | ---: | ---: | ---: | ---: | --- |"]
    for row in report["results"]:
        ratio = "new" if row["ratio"] is None else f"{row['ratio']:.3f}"
        if timed:
            ratio += f" [{row['lower']:.3f}, {row['upper']:.3f}]"
        lines.append(
            f"| {row['workload']} | {row['metric']} | {row['baseline']} | {row['current']} "
            f"| {ratio} | {row['limit']:.2f} | {row['status']} |"
        )
    for row in report["results"]:
        if "hint" in row:
            lines += ["", f"{row['workload']} / {row['metric']}: {row['hint']}"]
            lines += [f"- {p['phase']}: {p['baseline']} -> {p['current']}"
                      for p in row.get("phases", [])]
    if tested := report.get("self_test"):
        lines += ["", "Self-test:", *(f"- {t['fault']}: {t['outcome']}" for t in tested)]
    return "\n".join(lines + ["", *report["next"]]).rstrip()


def publish(report, as_json):
    text = f"error: {report['error']}" if "error" in report else table(report)
    if as_json:
        print(json.dumps(report, indent=2))
    else:
        print(text, file=sys.stderr if "error" in report else sys.stdout)
    if summary := os.getenv("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as file:
            print(f"### Performance: {report['status']}\n\n{text}", file=file)
    return {"pass": PASS, "regression": REGRESSION, "inconclusive": INCONCLUSIVE,
            "error": BROKEN}[report["status"]]


def execute(command, what, timeout, **options):
    """Run a subprocess within `timeout`, turning every failure into one that names it."""
    try:
        done = subprocess.run(command, text=True, timeout=timeout, **options)
    except subprocess.TimeoutExpired as error:
        output = "".join(
            part.decode(errors="replace") if isinstance(part, bytes) else part
            for part in (error.stdout, error.stderr) if part
        )
        raise GateError(f"{what} did not finish in {timeout} s\n{output[-4000:]}") from error
    except OSError as error:
        raise GateError(f"{what} did not start: {error}") from error
    if done.returncode:
        output = (done.stdout or "") + (done.stderr or "")
        raise GateError(f"{what} failed with status {done.returncode}\n{output[-4000:]}")
    return done.stdout


def toolchain():
    out = execute(["rustc", "-vV"], "rustc -vV", 60, cwd=ROOT, capture_output=True)
    facts = dict(line.split(": ", 1) for line in out.splitlines() if ": " in line)
    return f"{facts['release']} {facts['host']}"


def build(root, target, features, locked=False):
    """Build the release benchmark once and return its executable. Cargo reports to stderr."""
    what = "the build (cargo's reason is on stderr)"
    if locked:
        what = ("the build of the base (cargo's reason is on stderr, a --locked error means that "
                "it needs other dependencies than this tree)")
    # Leave the artifact messages out of an error: cargo has already printed the reason.
    with tempfile.TemporaryFile("w+", encoding="utf-8") as messages:
        execute(
            ["cargo", "test", "--release", "--bench", "perf_gate", "--no-run",
             "--no-default-features", "--features", features,
             "--message-format=json-render-diagnostics", *(["--locked"] if locked else [])],
            what, BUILD_TIMEOUT, cwd=root, env=dict(os.environ, CARGO_TARGET_DIR=str(target)),
            stdout=messages,
        )
        messages.seek(0)
        for line in messages:
            message = json.loads(line)
            if message.get("executable") and message["target"]["name"] == "perf_gate":
                return message["executable"]
    raise GateError("cargo reported no perf_gate executable")


def run(binary, what="the candidate", fault=None):
    with tempfile.TemporaryDirectory() as directory:
        result = Path(directory) / "result.json"
        env = dict(os.environ, PERF_GATE_RESULT=str(result))
        env.pop("PERF_GATE_FAULT", None)
        if fault:
            env["PERF_GATE_FAULT"] = fault
            what += f" with the {fault} fault"
        # Uncaptured, so that a timeout or panic shows which workload was running.
        execute([binary, "--nocapture"], what, RUN_TIMEOUT, env=env, cwd=ROOT,
                capture_output=True)
        return json.loads(result.read_text(encoding="utf-8"))


def target_dir():
    return Path(os.getenv("CARGO_TARGET_DIR", ROOT / "target")).resolve()


def check(args):
    binary = build(ROOT, target_dir(), f"alloc-probe,{FEATURES}")
    current = run(binary, fault=args.fault)
    here = toolchain()
    if args.update:
        BASELINE.write_text(json.dumps({"recorded_with": here, **current}, indent=2) + "\n")
        print(f"Wrote {BASELINE.relative_to(ROOT)}. Review the diff and explain it in the PR.")
        return PASS
    baseline = load_baseline()
    results = evaluate(baseline, current)
    status = verdict(results)
    steps = []
    if status == "regression":
        steps.append(f"Reproduce with `{COMMAND} check`. If the cost is intended, run "
                     f"`{COMMAND} check --update` and justify the diff in the PR.")
        if baseline["recorded_with"] != here:
            steps.append(f"The baseline comes from {baseline['recorded_with']} and this run from "
                         f"{here}. Check the base revision here to rule the toolchain out.")
    elif any(row["status"] == "improved" for row in results):
        steps.append(f"Run `{COMMAND} check --update` to keep the improvement.")
    report = {
        "command": "check", "status": status, "toolchain": here,
        "baseline_toolchain": baseline["recorded_with"],
        "interactions": current["interactions"], "results": results, "next": steps,
    }
    # Before the verdict is printed, so that a broken gate never reports a pass.
    if args.self_test and status == "pass":
        report["self_test"] = self_test(binary, current)
    return publish(report, args.json)


def self_test(binary, healthy):
    """Prove that the gate fails, for the right reason, on each fault and on nothing else."""
    outcomes = []
    for fault, metric in FAULTS.items():
        found = {(row["workload"], row["metric"])
                 for row in evaluate(healthy, run(binary, fault=fault))
                 if row["status"] == "regression"}
        if ("type_in_prompt", metric) not in found or {w for w, _ in found} != {"type_in_prompt"}:
            raise GateError(f"self-test: the {fault} fault should fail type_in_prompt / {metric} "
                            f"and no other workload, but failed {sorted(found)}")
        outcomes.append({"fault": fault, "outcome": f"caught by {metric}"})
    if run(binary, fault="time")["workloads"] != healthy["workloads"]:
        raise GateError("self-test: the counts changed on a slower host")
    return [*outcomes, {"fault": "time", "outcome": "ignored, counts do not follow host speed"}]


def time(args):
    if args.rounds < MIN_ROUNDS:
        raise GateError(f"the bounds need at least {MIN_ROUNDS} rounds")
    if args.cpu is not None and not hasattr(os, "sched_setaffinity"):
        raise GateError("--cpu needs Linux")
    base_revision = execute(
        ["git", "rev-parse", "--verify", f"{args.base}^{{commit}}"],
        f"finding {args.base}", 60, cwd=ROOT, capture_output=True,
    ).strip()
    target = target_dir()
    candidate = build(ROOT, target, FEATURES)
    with tempfile.TemporaryDirectory() as directory:
        # Run the same workloads and dependencies on both revisions. A base that needs other
        # dependencies fails to build. Separate targets avoid stale binaries.
        temp = Path(directory)
        archive = temp / "base.tar"
        tree = temp / "base"
        tree.mkdir()
        execute(["git", "archive", "-o", archive, base_revision], "git archive", 60, cwd=ROOT)
        execute(["tar", "-xmf", archive, "-C", tree], "tar", 60)
        shutil.copyfile(ROOT / BENCH, tree / BENCH)
        shutil.copyfile(ROOT / "Cargo.lock", tree / "Cargo.lock")
        base = build(tree, target / "perf-base", FEATURES, locked=True)
        if args.cpu is not None:
            os.sched_setaffinity(0, {args.cpu})
        samples = {base: [], candidate: []}
        for i in range(args.rounds + 1):
            # Alternate the order, so that drift favors neither side. The first round warms up.
            for binary in (base, candidate) if i % 2 else (candidate, base):
                what, fault = (("the base", None) if binary == base
                               else ("the candidate", args.fault))
                samples[binary].append(run(binary, what, fault)["workloads"])
    results = judge_times(samples[base][1:], samples[candidate][1:])
    status = verdict(results)
    steps = {
        "pass": [],
        "regression": ["Profile the workload in a release build, then confirm with a second run."],
        "inconclusive": ["Rerun on an idle machine with `--cpu N` or more `--rounds`. "
                         "Do not read this as a pass."],
    }[status]
    return publish({
        "command": "time", "status": status, "toolchain": toolchain(), "base": base_revision,
        "rounds": args.rounds, "results": results, "next": steps,
    }, args.json)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    checker = commands.add_parser("check", help="compare exact counts with the baseline")
    checker.add_argument("--update", action="store_true", help="record a new baseline")
    checker.add_argument("--self-test", action="store_true",
                         help="also inject faults and require the gate to catch them")
    checker.add_argument("--fault", choices=FAULTS, help="inject one regression")
    checker.set_defaults(action=check)
    timer = commands.add_parser("time", help="compare elapsed time with a local revision")
    timer.add_argument("base", help="local revision to compare against")
    timer.add_argument("--rounds", type=int, default=20)
    timer.add_argument("--cpu", type=int, help="pin the runs to one CPU")
    timer.add_argument("--fault", choices=["time"], help="slow the candidate down")
    timer.set_defaults(action=time)
    for command in (checker, timer):
        command.add_argument("--json", action="store_true", help="print the report as JSON")
    args = parser.parse_args(argv)
    if args.command == "check" and args.fault and (args.update or args.self_test):
        parser.error("--fault cannot be combined with --update or --self-test")
    try:
        return args.action(args)
    except (GateError, OSError, ValueError) as error:
        return publish({"command": args.command, "status": "error", "error": str(error)},
                       args.json)


if __name__ == "__main__":
    sys.exit(main())
