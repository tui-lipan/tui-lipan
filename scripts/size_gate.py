#!/usr/bin/env python3
"""Check stripped downstream binary sizes and symbol controls. See docs/design/binary-size.md.

Exit status: 0 pass, 1 size or symbol regression, 2 the gate itself failed.
"""

import argparse
import json
import math
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
PROBE_DIR = ROOT / "scripts" / "size-probe"
THRESHOLDS = PROBE_DIR / "thresholds.json"
COMMAND = "python3 scripts/size_gate.py"
PASS, REGRESSION, BROKEN = 0, 1, 2
BUILD_TIMEOUT = 900

PROBES = (
    ("minimal", ("--no-default-features",)),
    ("flowchart", ("--no-default-features", "--features", "flowchart")),
    ("editor", ("--no-default-features", "--features", "editor")),
    ("collections", ("--no-default-features", "--features", "collections")),
    ("charts", ("--no-default-features", "--features", "charts")),
    ("tabs", ("--no-default-features", "--features", "tabs")),
    ("default", ()),
    ("terminal", ("--no-default-features", "--features", "terminal")),
)
PROBE_NAMES = tuple(name for name, _ in PROBES)

FLOWCHART_RE = r"::flowchart::render_flowchart$"
TEXT_AREA_RENDER_RE = r"::text_area::render_text_area(_node(_inner)?|_content_only)?$"
TEXT_AREA_KEY_RE = r"::handlers::text_area::handle_key$"
LIST_RENDER_RE = r"::renderers::list::render_list(_with_columns|_node(_inner)?|_content_only)?$"
TABLE_RENDER_RE = r"::renderers::table::render_table(_node)?$"
DRAGGABLE_TAB_BAR_RENDER_RE = (
    r"::renderers::draggable_tab_bar::render_draggable_tab_bar(_node)?$"
)
DRAGGABLE_TAB_BAR_DRAG_RE = r"::handle_draggable_tab_bar_drag$"
HEX_AREA_RENDER_RE = r"::renderers::hex_area::render_hex_area(_node)?$"
HEX_AREA_KEY_RE = r"::handlers::hex_area::handle_key$"

# Positive controls catch missing symbols or demangling drift in probes that mount each widget.
POSITIVE_CONTROLS = (
    ("flowchart", "Flowchart renderer", FLOWCHART_RE),
    ("editor", "TextArea renderer", TEXT_AREA_RENDER_RE),
    ("editor", "TextArea key handler", TEXT_AREA_KEY_RE),
    ("collections", "List renderer", LIST_RENDER_RE),
    ("collections", "Table renderer", TABLE_RENDER_RE),
    ("charts", "Chart renderer", r"::renderers::chart::render_chart$"),
    ("charts", "Sparkline renderer", r"::renderers::sparkline::render_sparkline$"),
    ("charts", "Heatmap renderer", r"::renderers::heatmap::render_heatmap$"),
    ("tabs", "DraggableTabBar renderer", DRAGGABLE_TAB_BAR_RENDER_RE),
    ("tabs", "DraggableTabBar drag handler", DRAGGABLE_TAB_BAR_DRAG_RE),
    ("tabs", "DraggableTabBar reconciler", r"::reconcile_draggable_tab_bar$"),
    ("tabs", "DraggableTabBar measurer", r"::measure_draggable_tab_bar$"),
)

# Negative controls require specialized widget code to drop out of probes that never construct it.
NEGATIVE_CONTROLS = (
    (
        "diagram or document code",
        ("minimal", "editor", "collections", "charts", "tabs", "default", "terminal"),
        r"::(render_(flowchart|sequence_diagram|graph|class_diagram|er_diagram|"
        r"gantt_diagram|state_diagram|document_view)|rasterize_diagram)$",
    ),
    (
        "DocumentView layout or theme code",
        PROBE_NAMES,
        r"::(measure_document_view(_constrained)?(_with)?|reconcile_document_view|"
        r"document_baking::apply_document_(theme|styles))$",
    ),
    (
        "TextArea code",
        ("minimal", "flowchart", "collections", "charts", "tabs", "default", "terminal"),
        f"({TEXT_AREA_RENDER_RE}|{TEXT_AREA_KEY_RE}"
        r"|::reconcile_text_area$|::dispatch_text_area_vim_key$"
        r"|::ui::capabilities::TextAreaClipboardContext\b)",
    ),
    (
        "List or Table code",
        ("minimal", "flowchart", "editor", "charts", "tabs", "default", "terminal"),
        f"({LIST_RENDER_RE}|{TABLE_RENDER_RE}"
        r"|::reconcile_(list|table)$|::measure_(list(_constrained)?|table)$)",
    ),
    (
        "chart code",
        ("minimal", "flowchart", "editor", "collections", "tabs", "default", "terminal"),
        r"::(render_(chart|sparkline|heatmap)"
        r"|reconcile_(chart|sparkline|heatmap_node)"
        r"|measure_(chart|sparkline|heatmap))$",
    ),
    (
        "DraggableTabBar code",
        ("minimal", "flowchart", "editor", "collections", "charts", "default", "terminal"),
        f"({DRAGGABLE_TAB_BAR_RENDER_RE}|{DRAGGABLE_TAB_BAR_DRAG_RE}"
        r"|::release_draggable_tab_bar_drag$|::reconcile_draggable_tab_bar$"
        r"|::measure_draggable_tab_bar$|::DraggableTabBar::viewport_layout$)",
    ),
    (
        "HexArea code",
        PROBE_NAMES,
        f"({HEX_AREA_RENDER_RE}|{HEX_AREA_KEY_RE}"
        r"|::reconcile_hex_area$|::measure_hex_area$"
        r"|::handle_hex_area_drag$|::hex_area::pointer_hit$"
        r"|::HexHistory::(sync_from|apply_change|undo|redo)$)",
    ),
)


class GateError(Exception):
    """The gate could not measure or compare. Not a verdict on binary size."""


def positive_int(value):
    return type(value) is int and value > 0


def max_bytes_for(baseline_bytes, slack_pct):
    return math.ceil(baseline_bytes * (1.0 + slack_pct / 100.0))


def thresholds_problem(config):
    if not isinstance(config, dict):
        return "expected a JSON object"
    if not isinstance(config.get("toolchain"), str) or not config["toolchain"].strip():
        return "toolchain is not a non-empty string"
    if not isinstance(config.get("host"), str) or not config["host"].strip():
        return "host is not a non-empty string"
    if not isinstance(config.get("recorded_with"), str) or not config["recorded_with"].strip():
        return "recorded_with is not a non-empty string"
    slack = config.get("slack_pct")
    if type(slack) not in (int, float) or slack < 0:
        return "slack_pct is not a non-negative number"
    probes = config.get("probes")
    if not isinstance(probes, dict) or tuple(probes.keys()) != PROBE_NAMES:
        expected = ", ".join(PROBE_NAMES)
        return f"probes must define exactly: {expected}"
    for name, entry in probes.items():
        if not isinstance(entry, dict):
            return f"probes.{name} is not an object"
        baseline = entry.get("baseline_bytes")
        maximum = entry.get("max_bytes")
        if not positive_int(baseline):
            return f"probes.{name}.baseline_bytes is not a positive integer"
        if not positive_int(maximum):
            return f"probes.{name}.max_bytes is not a positive integer"
        if maximum < baseline:
            return f"probes.{name}.max_bytes ({maximum}) is below baseline_bytes ({baseline})"
    return None


def load_thresholds(path=None):
    target = Path(path) if path is not None else THRESHOLDS
    try:
        label = target.relative_to(ROOT)
    except ValueError:
        label = target
    fix = f"restore it or run `{COMMAND} check --update`"
    try:
        config = json.loads(target.read_text(encoding="utf-8"))
    except (OSError, ValueError) as error:
        raise GateError(f"cannot read {label}: {error}: {fix}") from error
    problem = thresholds_problem(config)
    if problem:
        raise GateError(f"malformed {label}: {problem}: {fix}")
    return config


def execute(command, what, timeout=BUILD_TIMEOUT, *, cwd=PROBE_DIR, env=None):
    try:
        completed = subprocess.run(
            command,
            cwd=cwd,
            env=env,
            text=True,
            capture_output=True,
            timeout=timeout,
            check=False,
        )
    except FileNotFoundError as error:
        raise GateError(f"{what} failed: command not found: {command[0]}") from error
    except subprocess.TimeoutExpired as error:
        # TimeoutExpired keeps partial output as bytes even in text mode.
        output = ((error.stdout or b"") + (error.stderr or b"")).decode(errors="replace").strip()
        tail = f"\n{output[-1200:]}" if output else ""
        raise GateError(f"{what} did not finish within {timeout}s{tail}") from error
    if completed.returncode != 0:
        output = (completed.stdout + completed.stderr).strip()
        tail = f"\n{output[-1600:]}" if output else ""
        raise GateError(f"{what} exited with status {completed.returncode}{tail}")
    return completed.stdout


def rustc_info(env):
    verbose = execute(["rustc", "-vV"], "rustc -vV", timeout=30, env=env)
    version = execute(["rustc", "--version"], "rustc --version", timeout=30, env=env).strip()
    release = None
    host = None
    for line in verbose.splitlines():
        if line.startswith("release: "):
            release = line.split(": ", 1)[1].strip()
        elif line.startswith("host: "):
            host = line.split(": ", 1)[1].strip()
    if not release or not host:
        raise GateError(f"could not parse release/host from `rustc -vV`:\n{verbose}")
    return {"release": release, "host": host, "version": version}


def has_rustup_toolchain(toolchain, env):
    try:
        result = subprocess.run(
            ["rustup", "which", "--toolchain", toolchain, "rustc"],
            env=env,
            text=True,
            capture_output=True,
            timeout=15,
            check=False,
        )
    except (FileNotFoundError, subprocess.TimeoutExpired):
        return False
    return result.returncode == 0


def prepare_toolchain(config, allow_mismatch):
    env = dict(os.environ)
    expected_toolchain = config["toolchain"]
    expected_host = config["host"]
    info = rustc_info(env)

    # Auto-select the pinned rustup toolchain when the caller did not override it explicitly.
    if (
        info["release"] != expected_toolchain
        and not env.get("RUSTUP_TOOLCHAIN")
        and has_rustup_toolchain(expected_toolchain, env)
    ):
        env["RUSTUP_TOOLCHAIN"] = expected_toolchain
        info = rustc_info(env)

    toolchain_match = info["release"] == expected_toolchain
    host_match = info["host"] == expected_host
    if not (toolchain_match and host_match) and not allow_mismatch:
        problems = []
        if not toolchain_match:
            problems.append(
                f"expected Rust {expected_toolchain} (pinned in thresholds.json), "
                f"got {info['release']}"
            )
        if not host_match:
            problems.append(f"expected host {expected_host}, got {info['host']}")
        raise GateError(
            "; ".join(problems)
            + f". Install/select it (`rustup toolchain install {expected_toolchain}` and "
            f"`export RUSTUP_TOOLCHAIN={expected_toolchain}`) or pass --allow-toolchain-mismatch."
        )
    return env, info, toolchain_match and host_match


def measure_probes(env, host):
    target_dir = Path(env.get("CARGO_TARGET_DIR") or (PROBE_DIR / "target")).resolve()
    build_env = dict(
        env,
        CARGO_TARGET_DIR=str(target_dir),
        CARGO_PROFILE_RELEASE_STRIP="none",
    )
    measurements = {}
    symbols = {}
    with tempfile.TemporaryDirectory() as scratch:
        scratch_dir = Path(scratch)
        for name, extra_args in PROBES:
            execute(
                ["cargo", "build", "--release", "--target", host, *extra_args],
                f"building size-probe ({name})",
                env=build_env,
            )
            binary = target_dir / host / "release" / "size-probe"
            if not binary.is_file():
                raise GateError(f"built binary missing for probe {name}: {binary}")
            sym_out = execute(
                ["nm", "-C", "--defined-only", str(binary)],
                f"inspecting symbols for {name}",
                timeout=60,
                env=build_env,
            )
            stripped = scratch_dir / name
            execute(
                ["strip", "-o", str(stripped), str(binary)],
                f"stripping binary for {name}",
                timeout=60,
                env=build_env,
            )
            measurements[name] = stripped.stat().st_size
            symbols[name] = sym_out.splitlines()
    return measurements, symbols


def evaluate_symbols(symbols_by_probe):
    missing = [name for name in PROBE_NAMES if name not in symbols_by_probe]
    if missing:
        raise GateError(f"symbol dump missing probes: {', '.join(missing)}")

    positive_failures = []
    for probe, label, pattern in POSITIVE_CONTROLS:
        regex = re.compile(pattern)
        if not any(regex.search(line) for line in symbols_by_probe[probe]):
            positive_failures.append(
                {
                    "kind": "positive",
                    "probe": probe,
                    "control": label,
                    "pattern": pattern,
                    "message": (
                        f"{label} absent from {probe} control. "
                        "Check symbol names and build flags."
                    ),
                }
            )

    negative_failures = []
    negative_checks = 0
    for label, probes, pattern in NEGATIVE_CONTROLS:
        regex = re.compile(pattern)
        for probe in probes:
            negative_checks += 1
            matches = [line.strip() for line in symbols_by_probe[probe] if regex.search(line)]
            if matches:
                negative_failures.append(
                    {
                        "kind": "negative",
                        "probe": probe,
                        "control": label,
                        "pattern": pattern,
                        "matches": matches[:5],
                        "message": f"Unexpected {label} in {probe}: {matches[0]}",
                    }
                )

    return {
        "positive_total": len(POSITIVE_CONTROLS),
        "positive_passed": len(POSITIVE_CONTROLS) - len(positive_failures),
        "negative_total": negative_checks,
        "negative_passed": negative_checks - len(negative_failures),
        "failures": [*positive_failures, *negative_failures],
    }


def evaluate_sizes(config, measurements):
    if set(measurements.keys()) != set(PROBE_NAMES):
        missing = sorted(set(PROBE_NAMES) - set(measurements.keys()))
        extra = sorted(set(measurements.keys()) - set(PROBE_NAMES))
        raise GateError(
            f"measured probes differ from thresholds (missing={missing}, extra={extra})"
        )
    rows = []
    for name in PROBE_NAMES:
        current = measurements[name]
        if not positive_int(current):
            raise GateError(f"invalid measured byte count for {name}: {current!r}")
        entry = config["probes"][name]
        baseline = entry["baseline_bytes"]
        maximum = entry["max_bytes"]
        delta = current - baseline
        delta_pct = round((delta / baseline) * 100.0, 2)
        headroom = maximum - current
        if current > maximum:
            status = "regression"
        elif current < baseline:
            status = "improved"
        else:
            status = "pass"
        rows.append(
            {
                "probe": name,
                "baseline_bytes": baseline,
                "current_bytes": current,
                "delta_bytes": delta,
                "delta_pct": delta_pct,
                "max_bytes": maximum,
                "headroom_bytes": headroom,
                "status": status,
            }
        )
    return rows


def verdict(size_rows, symbol_summary):
    if any(row["status"] == "regression" for row in size_rows) or symbol_summary["failures"]:
        return "regression"
    return "pass"


def format_signed(value):
    return f"+{value:,}" if value > 0 else f"{value:,}"


def format_markdown(report):
    lines = ["## Binary size gate", ""]
    if report["status"] == "error":
        lines.append(f"**Status:** error — {report['error']}")
        return "\n".join(lines) + "\n"

    lines.append(f"- **Status:** `{report['status']}`")
    lines.append(
        f"- **Toolchain:** `{report['toolchain']}` on `{report['host']}` "
        f"(pinned: `{report['pinned_toolchain']}` on `{report['pinned_host']}`)"
    )
    sym = report["symbols"]
    lines.append(
        f"- **Symbol controls:** {sym['positive_passed']}/{sym['positive_total']} positive, "
        f"{sym['negative_passed']}/{sym['negative_total']} negative"
    )
    lines.append("")
    lines.append("| Probe | Baseline | Current | Delta | Max | Headroom | Status |")
    lines.append("| --- | ---: | ---: | ---: | ---: | ---: | --- |")
    for row in report["probes"]:
        delta = f"{format_signed(row['delta_bytes'])} ({row['delta_pct']:+.2f}%)"
        lines.append(
            f"| `{row['probe']}` | {row['baseline_bytes']:,} | {row['current_bytes']:,} | "
            f"{delta} | {row['max_bytes']:,} | {format_signed(row['headroom_bytes'])} | "
            f"{row['status']} |"
        )
    if sym["failures"]:
        lines.append("")
        lines.append("### Symbol control failures")
        for failure in sym["failures"]:
            lines.append(f"- `{failure['probe']}` ({failure['kind']}): {failure['message']}")
    if report["next"]:
        lines.append("")
        lines.append("### Next steps")
        for step in report["next"]:
            lines.append(f"- {step}")
    return "\n".join(lines) + "\n"


def format_text(report):
    if report["status"] == "error":
        return f"size-gate: error: {report['error']}\n"
    lines = [
        f"{report['toolchain']} ({report['host']})",
        f"{'probe':<13} {'baseline':>10} {'current':>10} {'delta':>17} {'max':>10} {'status':<10}",
    ]
    for row in report["probes"]:
        delta = f"{format_signed(row['delta_bytes'])} ({row['delta_pct']:+.2f}%)"
        lines.append(
            f"{row['probe']:<13} {row['baseline_bytes']:>10,} {row['current_bytes']:>10,} "
            f"{delta:>17} {row['max_bytes']:>10,} {row['status']:<10}"
        )
    sym = report["symbols"]
    lines.append(
        f"symbols: {sym['positive_passed']}/{sym['positive_total']} positive controls, "
        f"{sym['negative_passed']}/{sym['negative_total']} negative controls"
    )
    for failure in sym["failures"]:
        lines.append(f"FAIL [{failure['kind']}] {failure['message']}")
    for step in report["next"]:
        lines.append(f"note: {step}")
    return "\n".join(lines) + "\n"


def write_summary(report, markdown_out=None, json_out=None):
    markdown = format_markdown(report)
    if markdown_out:
        Path(markdown_out).write_text(markdown, encoding="utf-8")
    if json_out:
        Path(json_out).write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    step_summary = os.environ.get("GITHUB_STEP_SUMMARY")
    if step_summary:
        with open(step_summary, "a", encoding="utf-8") as handle:
            handle.write(markdown)


def publish(report, *, as_json=False, markdown_out=None, json_out=None):
    write_summary(report, markdown_out=markdown_out, json_out=json_out)
    if as_json:
        print(json.dumps(report, indent=2))
    else:
        sys.stdout.write(format_text(report))
    return {"pass": PASS, "regression": REGRESSION, "error": BROKEN}[report["status"]]


def update_thresholds(path, config, info, measurements):
    slack_pct = config["slack_pct"]
    updated = {
        "toolchain": info["release"],
        "host": info["host"],
        "recorded_with": info["version"],
        "slack_pct": slack_pct,
        "probes": {
            name: {
                "baseline_bytes": measurements[name],
                "max_bytes": max_bytes_for(measurements[name], slack_pct),
            }
            for name in PROBE_NAMES
        },
    }
    Path(path).write_text(json.dumps(updated, indent=2) + "\n", encoding="utf-8")
    return updated


def check(args):
    thresholds_path = Path(args.thresholds) if args.thresholds else THRESHOLDS
    config = load_thresholds(thresholds_path)
    env, info, toolchain_match = prepare_toolchain(config, args.allow_toolchain_mismatch)
    if args.update and not toolchain_match:
        raise GateError("Updating thresholds requires the pinned compiler and host.")
    measurements, symbols = measure_probes(env, info["host"])
    symbol_summary = evaluate_symbols(symbols)

    if args.update:
        if symbol_summary["failures"]:
            report = {
                "command": "check",
                "status": "regression",
                "toolchain": info["version"],
                "host": info["host"],
                "pinned_toolchain": config["toolchain"],
                "pinned_host": config["host"],
                "toolchain_match": toolchain_match,
                "probes": evaluate_sizes(config, measurements),
                "symbols": symbol_summary,
                "next": [
                    "Fix the failing symbol controls before updating thresholds.json.",
                ],
            }
            return publish(
                report,
                as_json=args.json,
                markdown_out=args.markdown_out,
                json_out=args.json_out,
            )
        update_thresholds(thresholds_path, config, info, measurements)
        try:
            label = thresholds_path.relative_to(ROOT)
        except ValueError:
            label = thresholds_path
        print(f"Wrote {label}. Review the diff and explain it in the PR.")
        return PASS

    size_rows = evaluate_sizes(config, measurements)
    status = verdict(size_rows, symbol_summary)
    steps = []
    if not toolchain_match:
        steps.append(
            f"Thresholds were recorded on Rust {config['toolchain']} ({config['host']}); "
            f"this run used {info['release']} ({info['host']}). Compare on the pinned "
            "toolchain before updating thresholds."
        )
    elif status == "regression":
        steps.append(
            f"Reproduce with `./scripts/size-probe/check` on Rust {config['toolchain']}. "
            "If growth is expected and justified, update thresholds with "
            "`./scripts/size-probe/check --update` and explain the delta in the PR."
        )
    elif any(row["status"] == "improved" for row in size_rows):
        steps.append(
            "One or more probes shrank below baseline. Run `./scripts/size-probe/check --update` "
            "to tighten thresholds."
        )

    report = {
        "command": "check",
        "status": status,
        "toolchain": info["version"],
        "host": info["host"],
        "pinned_toolchain": config["toolchain"],
        "pinned_host": config["host"],
        "toolchain_match": toolchain_match,
        "probes": size_rows,
        "symbols": symbol_summary,
        "next": steps,
    }
    return publish(
        report,
        as_json=args.json,
        markdown_out=args.markdown_out,
        json_out=args.json_out,
    )


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    checker = commands.add_parser(
        "check",
        help="build probes, check positive/negative symbol controls and enforce size thresholds",
    )
    checker.add_argument(
        "--update",
        action="store_true",
        help="record measured sizes into thresholds.json after symbol controls pass",
    )
    checker.add_argument(
        "--allow-toolchain-mismatch",
        action="store_true",
        help="run even when rustc version or host differs from thresholds.json",
    )
    checker.add_argument(
        "--thresholds",
        help="override path to thresholds.json",
    )
    checker.add_argument("--json", action="store_true", help="print the report as JSON")
    checker.add_argument("--json-out", help="write the JSON report to a file")
    checker.add_argument("--markdown-out", help="write the Markdown report to a file")
    checker.set_defaults(action=check)

    args = parser.parse_args(argv)
    try:
        return args.action(args)
    except (GateError, OSError, ValueError) as error:
        report = {"command": args.command, "status": "error", "error": str(error)}
        return publish(
            report,
            as_json=args.json,
            markdown_out=args.markdown_out,
            json_out=args.json_out,
        )


if __name__ == "__main__":
    sys.exit(main())
