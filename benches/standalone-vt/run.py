#!/usr/bin/env python3
"""Reproducible four-engine standalone terminal benchmark & verification runner.

Builds four separate release executables (bench-lipan, bench-alacritty,
bench-ghostty, bench-rio), executes rotating trials pinned to one logical
CPU, checks available expectations, compares cross-engine digests, and
writes raw + summary TSVs and environment metadata.
"""

from __future__ import annotations

import argparse
import collections
import datetime as dt
import json
import os
import platform
import statistics
import subprocess
import sys
from pathlib import Path

SUITE_DIR = Path(__file__).resolve().parent
REPO_ROOT = SUITE_DIR.parent.parent
CORPUS_DIR = REPO_ROOT / "tests" / "fixtures" / "terminal-corpus"

ENGINES = [
    ("lipan-vt", "bench-lipan"),
    ("alacritty_terminal", "bench-alacritty"),
    ("libghostty-vt", "bench-ghostty"),
    ("rio-vt", "bench-rio"),
]
ENGINE_NAMES = [e[0] for e in ENGINES]

WHOLE_CHUNK = 9_999_999

# Exact 56 fixed cases (first 21 are the original matrix).
FIXED_CASES: list[tuple[str, int, bool]] = [
    # Original 21
    ("plain", 64, True),
    ("mixed", 64, True),
    ("nvim", 4096, True),
    ("btop", 4096, True),
    ("sync", 4096, True),
    ("raw", 4096, True),
    ("cjk", 4096, True),
    ("emoji", 4096, True),
    ("plain", 65536, True),
    ("mixed", 65536, True),
    ("em", 65536, True),
    ("plain", WHOLE_CHUNK, True),
    ("mixed", WHOLE_CHUNK, True),
    ("sync", WHOLE_CHUNK, True),
    ("two", WHOLE_CHUNK, True),
    ("bare", WHOLE_CHUNK, True),
    ("unique", WHOLE_CHUNK, True),
    ("latin", WHOLE_CHUNK, True),
    ("cyr", WHOLE_CHUNK, True),
    ("east", WHOLE_CHUNK, True),
    ("em", WHOLE_CHUNK, True),
    # Additional 35 fragmentation & non-repeating cases
    ("plain", 32, False),
    ("plain", 128, False),
    ("plain", 4096, False),
    ("nvim", 127, False),
    ("nvim", 1024, False),
    ("nvim", 65536, False),
    ("unique", 64, False),
    ("unique", 4096, False),
    ("mixed", 4096, False),
    ("cjk", 64, False),
    ("emoji", 64, False),
    ("plain", 16, False),
    ("plain", 256, False),
    ("plain", 512, False),
    ("plain", 1024, False),
    ("plain", 2048, False),
    ("mixed", 16, False),
    ("mixed", 128, False),
    ("mixed", 256, False),
    ("mixed", 512, False),
    ("mixed", 1024, False),
    ("mixed", 2048, False),
    ("nvim", 64, False),
    ("nvim", 256, False),
    ("emoji", 256, False),
    ("emoji", 1024, False),
    ("mixed", 8, False),
    ("nvim", 16, False),
    ("bare", 16, False),
    ("plain", 192, False),
    ("plain", 384, False),
    ("changing-lines", 64, False),
    ("changing-lines", 4096, False),
    ("random-rgb", 4096, False),
    ("nvim-once", 4096, False),
]

VARIABLE_CASES: list[tuple[str, int, int]] = [
    (inp, max_chunk, 56_789_123 if max_chunk in (31, 8191) else 12_814_901)
    for inp in ("nvim", "btop", "mixed", "plain", "cjk", "emoji")
    for max_chunk in (31, 8191, 15, 63)
]

APP_IDS = ["nvim", "cargo", "btop", "bash", "bash-wide", "git"]

LATENCY_CASES = [
    "lat-ascii-1b",
    "lat-cjk-3b",
    "lat-emoji-cluster",
    "lat-styled-small",
    "lat-readline-edit",
]

MEMORY_CASES = ["mem-styled-50k", "mem-ascii-50k"]

RESIZE_CASES = [
    "resize-ascii-10k",
    "resize-styled-10k",
    "resize-cjk-10k",
    "resize-emoji-10k",
    "resize-styled-50k-full",
]

OBSERVE_CASES = [
    "viewport-full",
    "damage-cursor-only",
    "damage-single-char",
    "damage-status-row",
    "damage-scroll-region",
    "damage-full-repaint",
    "extract-ascii-50k",
    "extract-styled-50k",
    "extract-unicode-10k",
]


def cmd_output(cmd: list[str], cwd: Path | None = None, env: dict[str, str] | None = None) -> str:
    return subprocess.check_output(cmd, cwd=cwd, env=env, text=True, stderr=subprocess.STDOUT).strip()


def run_bin(binary: Path, args: list[str], cpu: int | None, timeout: int = 180) -> str:
    cmd = []
    if cpu is not None:
        cmd.extend(["taskset", "-c", str(cpu)])
    cmd.append(str(binary))
    cmd.extend(args)
    cmd.extend(["--corpus-dir", str(CORPUS_DIR)])
    return subprocess.check_output(cmd, text=True, timeout=timeout).strip()


def rotated_engines(rotation: int, case_index: int) -> list[tuple[str, str]]:
    start = (rotation + case_index) % len(ENGINES)
    return ENGINES[start:] + ENGINES[:start]


def build_binaries(target_dir: Path) -> dict[str, Path]:
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(target_dir)
    cmd = [
        "cargo",
        "build",
        "--release",
        "--locked",
        "--manifest-path",
        str(SUITE_DIR / "Cargo.toml"),
        "-p",
        "bench-lipan",
        "-p",
        "bench-alacritty",
        "-p",
        "bench-ghostty",
        "-p",
        "bench-rio",
    ]
    print("Building four separate release executables...", flush=True)
    subprocess.check_call(cmd, env=env)
    return {name: target_dir / "release" / bin_name for name, bin_name in ENGINES}


def collect_environment(bins: dict[str, Path], cpu: int | None) -> dict:
    def safe_cmd(c: list[str]) -> str:
        try:
            return cmd_output(c)
        except Exception as exc:
            return f"unavailable ({exc})"

    cpu_model = ""
    try:
        for line in Path("/proc/cpuinfo").read_text().splitlines():
            if line.startswith("model name"):
                cpu_model = line.split(":", 1)[1].strip()
                break
    except OSError:
        pass

    governor = ""
    siblings = ""
    boost = ""
    if cpu is not None:
        gov_p = Path(f"/sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_governor")
        sib_p = Path(f"/sys/devices/system/cpu/cpu{cpu}/topology/thread_siblings_list")
        if gov_p.exists():
            governor = gov_p.read_text().strip()
        if sib_p.exists():
            siblings = sib_p.read_text().strip()
    boost_p = Path("/sys/devices/system/cpu/cpufreq/boost")
    if boost_p.exists():
        boost = boost_p.read_text().strip()

    engine_info = {}
    for name, path in bins.items():
        raw = run_bin(path, ["info"], cpu=None)
        info = dict(item.split("=", 1) for item in raw.split("\t"))
        info["supports_mode_2027"] = info.pop("mode_2027")
        engine_info[name] = info

    return {
        "timestamp_utc": dt.datetime.now(dt.timezone.utc).isoformat(),
        "git_head": safe_cmd(["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"]),
        "git_branch": safe_cmd(["git", "-C", str(REPO_ROOT), "rev-parse", "--abbrev-ref", "HEAD"]),
        "os": platform.platform(),
        "kernel": safe_cmd(["uname", "-srvm"]),
        "cpu_model": cpu_model,
        "logical_cpus": os.cpu_count(),
        "pinned_cpu": cpu,
        "pinned_cpu_smt_siblings": siblings,
        "scaling_governor": governor,
        "cpu_boost": boost,
        "loadavg_start": list(os.getloadavg()),
        "rustc": safe_cmd(["rustc", "--version"]),
        "cargo": safe_cmd(["cargo", "--version"]),
        "zig": safe_cmd(["zig", "version"]),
        "rustflags": os.environ.get("RUSTFLAGS", ""),
        "ghostty_vt_optimize": os.environ.get("GHOSTTY_VT_OPTIMIZE", "ReleaseFast (default)"),
        "ghostty_vt_cpu": os.environ.get("GHOSTTY_VT_CPU", "baseline (default)"),
        "engines": engine_info,
    }


def write_tsv(path: Path, header: list[str], rows: list[list[object]]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8") as f:
        f.write("\t".join(header) + "\n")
        for row in rows:
            if len(row) != len(header):
                raise ValueError(f"{path}: expected {len(header)} columns, got {len(row)}")
            f.write("\t".join(str(x) for x in row) + "\n")


def record_result(
    results: dict[str, dict[str, str]], engine: str, case: object, result: dict[str, str]
) -> None:
    """Check every rotation before reporting a single set of digests per engine."""
    for value in result.values():
        if value.startswith("fail:"):
            raise ValueError(f"{engine} {case}: {value}")
    if result.get("consistent", "true") != "true":
        raise ValueError(f"{engine} {case}: timed and reference passes disagree")
    previous = results.setdefault(engine, result)
    if previous != result:
        changed = [key for key in result if previous.get(key) != result[key]]
        raise ValueError(f"{engine} {case}: inconsistent across trials: {changed}")


def run_fixed_suite(
    bins: dict[str, Path], cpu: int | None, rotations: int, out_dir: Path
) -> list[list[object]]:
    print(f"\n=== Fixed-chunk ingestion ({len(FIXED_CASES)} cases x {rotations} rotations) ===", flush=True)
    raw_rows: list[list[object]] = []
    scores: dict[tuple[str, int], dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    meta: dict[tuple[str, int], dict[str, dict[str, str]]] = collections.defaultdict(dict)

    for rot in range(rotations):
        for j, (inp, chunk, orig21) in enumerate(FIXED_CASES):
            for name, _ in rotated_engines(rot, j):
                line = run_bin(bins[name], ["fixed", inp, str(chunk)], cpu)
                cols = line.split("\t")
                # engine, input, chunk, bytes, elapsed_ms, mib_s, history, cursor, text_bytes,
                # text_lines, text_digest, vp_digest, vp_text_digest, expected
                raw_rows.append([rot, int(orig21)] + cols)
                key = (inp, chunk)
                scores[key][name].append(float(cols[5]))
                record_result(meta[key], name, key, {
                    "bytes": cols[3],
                    "history": cols[6],
                    "cursor": cols[7],
                    "text_lines": cols[9],
                    "text_digest": cols[10],
                    "vp_digest": cols[11],
                    "vp_text_digest": cols[12],
                    "expected": cols[13],
                })
        print(f"  fixed rotation {rot + 1}/{rotations} complete", flush=True)

    write_tsv(
        out_dir / "fixed-raw.tsv",
        [
            "rotation",
            "orig21",
            "engine",
            "input",
            "chunk_bytes",
            "input_bytes",
            "elapsed_ms",
            "mib_s",
            "history_rows",
            "cursor",
            "text_bytes",
            "text_lines",
            "text_digest",
            "vp_digest",
            "vp_text_digest",
            "expected",
        ],
        raw_rows,
    )

    summary_rows: list[list[object]] = []
    verify_rows: list[list[object]] = []
    for inp, chunk, orig21 in FIXED_CASES:
        key = (inp, chunk)
        m = meta[key]
        meds = {e: statistics.median(scores[key][e]) for e in ENGINE_NAMES}
        # Determine excluded engines for ranking (mismatched semantics/work).
        excluded: dict[str, str] = {}
        if inp == "emoji":
            excluded["alacritty_terminal"] = "no DEC 2027 grapheme clustering"
        if inp == "em":
            excluded["libghostty-vt"] = "legacy-mode Regional Indicators are width 2 vs unicode-width 1"
        if inp in ("sync", "raw") and int(m["libghostty-vt"]["history"]) == 0:
            excluded["libghostty-vt"] = "ED 2 clears without pushing scrollback (0 vs 2000 history rows)"

        eligible = {e: v for e, v in meds.items() if e not in excluded}
        leader = max(eligible, key=eligible.get) if eligible else "-"
        lipan_vs_rio = (
            f"{meds['lipan-vt'] / meds['rio-vt']:.2f}x"
            if "lipan-vt" in eligible and "rio-vt" in eligible
            else "-"
        )
        lipan_vs_ghostty = (
            f"{meds['lipan-vt'] / meds['libghostty-vt']:.2f}x"
            if "lipan-vt" in eligible and "libghostty-vt" in eligible
            else "-"
        )
        lipan_vs_alac = (
            f"{meds['lipan-vt'] / meds['alacritty_terminal']:.2f}x"
            if "lipan-vt" in eligible and "alacritty_terminal" in eligible
            else "-"
        )
        excl_str = "; ".join(f"{k}: {v}" for k, v in excluded.items()) if excluded else "none"
        summary_rows.append(
            [
                inp,
                chunk,
                int(orig21),
                m["lipan-vt"]["bytes"],
                f"{meds['lipan-vt']:.2f}",
                f"{meds['alacritty_terminal']:.2f}",
                f"{meds['libghostty-vt']:.2f}",
                f"{meds['rio-vt']:.2f}",
                leader,
                lipan_vs_alac,
                lipan_vs_ghostty,
                lipan_vs_rio,
                excl_str,
            ]
        )
        eligible_engines = [e for e in ENGINE_NAMES if e not in excluded]
        vp_digests = {m[e]["vp_digest"] for e in eligible_engines}
        vp_text_digests = {m[e]["vp_text_digest"] for e in eligible_engines}
        text_digests = {m[e]["text_digest"] for e in eligible_engines}
        cursors = {m[e]["cursor"] for e in eligible_engines}
        verify_rows.append(
            [
                "fixed",
                f"{inp}@{chunk}",
                len(text_digests) == 1,
                len(vp_digests) == 1,
                len(vp_text_digests) == 1,
                len(cursors) == 1,
                ",".join(f"{e}:{m[e]['history']}" for e in ENGINE_NAMES),
                ",".join(f"{e}:{m[e]['cursor']}" for e in ENGINE_NAMES),
                ",".join(f"{e}:{m[e]['expected']}" for e in ENGINE_NAMES),
                excl_str,
            ]
        )

    write_tsv(
        out_dir / "fixed-summary.tsv",
        [
            "input",
            "chunk_bytes",
            "orig21",
            "input_bytes",
            "lipan_mib_s",
            "alacritty_mib_s",
            "ghostty_mib_s",
            "rio_mib_s",
            "leader",
            "lipan_vs_alacritty",
            "lipan_vs_ghostty",
            "lipan_vs_rio",
            "excluded_from_ranking",
        ],
        summary_rows,
    )
    return verify_rows


def run_variable_suite(
    bins: dict[str, Path], cpu: int | None, rotations: int, out_dir: Path
) -> list[list[object]]:
    print(f"\n=== Variable-chunk ingestion ({len(VARIABLE_CASES)} cases x {rotations} rotations) ===", flush=True)
    raw_rows: list[list[object]] = []
    scores: dict[tuple[str, int], dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    meta: dict[tuple[str, int], dict[str, dict[str, str]]] = collections.defaultdict(dict)

    for rot in range(rotations):
        for j, (inp, max_chunk, base_seed) in enumerate(VARIABLE_CASES):
            seed = base_seed + 331 * rot
            for name, _ in rotated_engines(rot, j):
                line = run_bin(bins[name], ["variable", inp, str(max_chunk), str(seed)], cpu)
                cols = line.split("\t")
                # engine, input, max_chunk, seed, num_reads, bytes, elapsed_ms, mib_s,
                # history, cursor, text_lines, text_digest, vp_digest, vp_text_digest, expected
                raw_rows.append([rot] + cols)
                key = (inp, max_chunk)
                scores[key][name].append(float(cols[7]))
                record_result(meta[key], name, key, {
                    "bytes": cols[5],
                    "history": cols[8],
                    "cursor": cols[9],
                    "text_digest": cols[11],
                    "vp_digest": cols[12],
                    "vp_text_digest": cols[13],
                    "expected": cols[14],
                })
        print(f"  variable rotation {rot + 1}/{rotations} complete", flush=True)

    write_tsv(
        out_dir / "variable-raw.tsv",
        [
            "rotation",
            "engine",
            "input",
            "max_chunk",
            "seed",
            "num_reads",
            "input_bytes",
            "elapsed_ms",
            "mib_s",
            "history_rows",
            "cursor",
            "text_lines",
            "text_digest",
            "vp_digest",
            "vp_text_digest",
            "expected",
        ],
        raw_rows,
    )

    summary_rows: list[list[object]] = []
    verify_rows: list[list[object]] = []
    for inp, max_chunk, _ in VARIABLE_CASES:
        key = (inp, max_chunk)
        m = meta[key]
        meds = {e: statistics.median(scores[key][e]) for e in ENGINE_NAMES}
        excluded: dict[str, str] = {}
        if inp == "emoji":
            excluded["alacritty_terminal"] = "no DEC 2027 grapheme clustering"
        eligible = {e: v for e, v in meds.items() if e not in excluded}
        leader = max(eligible, key=eligible.get) if eligible else "-"
        excl_str = "; ".join(f"{k}: {v}" for k, v in excluded.items()) if excluded else "none"
        summary_rows.append(
            [
                inp,
                max_chunk,
                m["lipan-vt"]["bytes"],
                f"{meds['lipan-vt']:.2f}",
                f"{meds['alacritty_terminal']:.2f}",
                f"{meds['libghostty-vt']:.2f}",
                f"{meds['rio-vt']:.2f}",
                leader,
                f"{meds['lipan-vt'] / meds['rio-vt']:.2f}x",
                excl_str,
            ]
        )
        eligible_engines = [e for e in ENGINE_NAMES if e not in excluded]
        verify_rows.append(
            [
                "variable",
                f"{inp}@<= {max_chunk}",
                len({m[e]["text_digest"] for e in eligible_engines}) == 1,
                len({m[e]["vp_digest"] for e in eligible_engines}) == 1,
                len({m[e]["vp_text_digest"] for e in eligible_engines}) == 1,
                len({m[e]["cursor"] for e in eligible_engines}) == 1,
                ",".join(f"{e}:{m[e]['history']}" for e in ENGINE_NAMES),
                ",".join(f"{e}:{m[e]['cursor']}" for e in ENGINE_NAMES),
                ",".join(f"{e}:{m[e]['expected']}" for e in ENGINE_NAMES),
                excl_str,
            ]
        )

    write_tsv(
        out_dir / "variable-summary.tsv",
        [
            "input",
            "max_chunk",
            "input_bytes",
            "lipan_mib_s",
            "alacritty_mib_s",
            "ghostty_mib_s",
            "rio_mib_s",
            "leader",
            "lipan_vs_rio",
            "excluded_from_ranking",
        ],
        summary_rows,
    )
    return verify_rows


def run_apps_suite(
    bins: dict[str, Path], cpu: int | None, rotations: int, out_dir: Path
) -> list[list[object]]:
    print(f"\n=== Recorded applications ({len(APP_IDS)} apps x single & sustained x {rotations} rotations) ===", flush=True)
    raw_rows: list[list[object]] = []
    single_us: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    sustained_mib: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    meta: dict[tuple[str, str], dict[str, dict[str, str]]] = collections.defaultdict(dict)

    for rot in range(rotations):
        for j, app_id in enumerate(APP_IDS):
            for name, _ in rotated_engines(rot, j):
                s_line = run_bin(bins[name], ["app-single", app_id], cpu)
                sc = s_line.split("\t")
                single_us[app_id][name].append(float(sc[5]))
                rc = run_bin(bins[name], ["app-sustained", app_id], cpu).split("\t")
                sustained_mib[app_id][name].append(float(rc[6]))
                # Align single-pass percentiles and sustained elapsed time in one schema.
                for row in (sc[:8] + ["-"] + sc[8:], rc[:5] + ["-"] * 3 + rc[5:]):
                    raw_rows.append([rot] + row)
                    key = (app_id, row[2])
                    record_result(meta[key], name, key, {
                        "geom": row[3],
                        "bytes": row[4],
                        "history": row[10],
                        "cursor": row[11],
                        "text_digest": row[13],
                        "vp_digest": row[14],
                        "vp_text_digest": row[15],
                        "expected": row[16],
                    })
        print(f"  apps rotation {rot + 1}/{rotations} complete", flush=True)

    write_tsv(
        out_dir / "apps-raw.tsv",
        ["rotation", "engine", "app", "mode", "geometry", "bytes", "median_us", "mean_us", "p95_us", "elapsed_ms", "mib_s", "history", "cursor", "lines", "text_digest", "vp_digest", "vp_text_digest", "expected"],
        raw_rows,
    )

    summary_rows: list[list[object]] = []
    verify_rows: list[list[object]] = []
    for app_id in APP_IDS:
        m = meta[app_id, "single"]
        s_med = {e: statistics.median(single_us[app_id][e]) for e in ENGINE_NAMES}
        r_med = {e: statistics.median(sustained_mib[app_id][e]) for e in ENGINE_NAMES}
        summary_rows.append(
            [
                app_id,
                m["lipan-vt"]["geom"],
                m["lipan-vt"]["bytes"],
                f"{s_med['lipan-vt']:.2f}",
                f"{s_med['alacritty_terminal']:.2f}",
                f"{s_med['libghostty-vt']:.2f}",
                f"{s_med['rio-vt']:.2f}",
                min(s_med, key=s_med.get),
                f"{r_med['lipan-vt']:.2f}",
                f"{r_med['alacritty_terminal']:.2f}",
                f"{r_med['libghostty-vt']:.2f}",
                f"{r_med['rio-vt']:.2f}",
                max(r_med, key=r_med.get),
            ]
        )
        for mode in ("single", "sustained"):
            m = meta[app_id, mode]
            verify_rows.append(
                [
                    f"app-{mode}",
                    app_id,
                    len({m[e]["text_digest"] for e in ENGINE_NAMES}) == 1,
                    len({m[e]["vp_digest"] for e in ENGINE_NAMES}) == 1,
                    len({m[e]["vp_text_digest"] for e in ENGINE_NAMES}) == 1,
                    len({m[e]["cursor"] for e in ENGINE_NAMES}) == 1,
                    ",".join(f"{e}:{m[e]['history']}" for e in ENGINE_NAMES),
                    ",".join(f"{e}:{m[e]['cursor']}" for e in ENGINE_NAMES),
                    ",".join(f"{e}:{m[e]['expected']}" for e in ENGINE_NAMES),
                    "none",
                ]
            )

    write_tsv(
        out_dir / "apps-summary.tsv",
        [
            "app",
            "geometry",
            "single_bytes",
            "lipan_single_us",
            "alacritty_single_us",
            "ghostty_single_us",
            "rio_single_us",
            "single_leader",
            "lipan_sustained_mib_s",
            "alacritty_sustained_mib_s",
            "ghostty_sustained_mib_s",
            "rio_sustained_mib_s",
            "sustained_leader",
        ],
        summary_rows,
    )
    return verify_rows


def run_latency_suite(
    bins: dict[str, Path], cpu: int | None, rotations: int, out_dir: Path
) -> list[list[object]]:
    print(f"\n=== Single-char & small-write latency ({len(LATENCY_CASES)} cases x {rotations} rotations) ===", flush=True)
    raw_rows: list[list[object]] = []
    amort: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    p50s: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    p99s: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    overheads: list[float] = []
    meta: dict[str, dict[str, dict[str, str]]] = collections.defaultdict(dict)

    for rot in range(rotations):
        for j, case in enumerate(LATENCY_CASES):
            for name, _ in rotated_engines(rot, j):
                line = run_bin(bins[name], ["latency", case], cpu)
                c = line.split("\t")
                raw_rows.append([rot] + c)
                amort[case][name].append(float(c[4]))
                overheads.append(float(c[5]))
                p50s[case][name].append(float(c[6]))
                p99s[case][name].append(float(c[8]))
                record_result(meta[case], name, case, {
                    "cursor": c[10],
                    "text_digest": c[11],
                    "vp_digest": c[12],
                    "consistent": c[13],
                    "req_2027": c[14],
                })
        print(f"  latency rotation {rot + 1}/{rotations} complete", flush=True)

    write_tsv(
        out_dir / "latency-raw.tsv",
        [
            "rotation",
            "engine",
            "case",
            "writes",
            "total_bytes",
            "amortized_ns",
            "timer_overhead_ns",
            "p50_ns",
            "p95_ns",
            "p99_ns",
            "max_ns",
            "cursor",
            "text_digest",
            "vp_digest",
            "consistent",
            "requires_2027",
        ],
        raw_rows,
    )

    summary_rows: list[list[object]] = []
    verify_rows: list[list[object]] = []
    med_overhead = statistics.median(overheads)
    for case in LATENCY_CASES:
        m = meta[case]
        a_med = {e: statistics.median(amort[case][e]) for e in ENGINE_NAMES}
        p99_med = {e: statistics.median(p99s[case][e]) for e in ENGINE_NAMES}
        excluded = (
            {"alacritty_terminal": "no DEC 2027 grapheme clustering"}
            if m["lipan-vt"]["req_2027"] == "true"
            else {}
        )
        eligible = {e: v for e, v in a_med.items() if e not in excluded}
        leader = min(eligible, key=eligible.get)
        excl_str = "; ".join(f"{k}: {v}" for k, v in excluded.items()) if excluded else "none"
        summary_rows.append(
            [
                case,
                f"{med_overhead:.1f}",
                f"{a_med['lipan-vt']:.1f}",
                f"{a_med['alacritty_terminal']:.1f}",
                f"{a_med['libghostty-vt']:.1f}",
                f"{a_med['rio-vt']:.1f}",
                f"{p99_med['lipan-vt']:.0f}",
                f"{p99_med['alacritty_terminal']:.0f}",
                f"{p99_med['libghostty-vt']:.0f}",
                f"{p99_med['rio-vt']:.0f}",
                leader,
                excl_str,
            ]
        )
        elig_e = [e for e in ENGINE_NAMES if e not in excluded]
        verify_rows.append(
            [
                "latency",
                case,
                len({m[e]["text_digest"] for e in elig_e}) == 1,
                len({m[e]["vp_digest"] for e in elig_e}) == 1,
                "na",
                len({m[e]["cursor"] for e in elig_e}) == 1,
                "-",
                ",".join(f"{e}:{m[e]['cursor']}" for e in ENGINE_NAMES),
                ",".join(f"{e}:{m[e]['consistent']}" for e in ENGINE_NAMES),
                excl_str,
            ]
        )

    write_tsv(
        out_dir / "latency-summary.tsv",
        [
            "case",
            "timer_overhead_ns",
            "lipan_amort_ns",
            "alacritty_amort_ns",
            "ghostty_amort_ns",
            "rio_amort_ns",
            "lipan_p99_ns",
            "alacritty_p99_ns",
            "ghostty_p99_ns",
            "rio_p99_ns",
            "leader_amort",
            "excluded_from_ranking",
        ],
        summary_rows,
    )
    return verify_rows


def run_memory_suite(
    bins: dict[str, Path], cpu: int | None, rotations: int, out_dir: Path
) -> list[list[object]]:
    print(f"\n=== Active/idle memory & repeated history rollovers ({len(MEMORY_CASES)} cases x {rotations} rotations) ===", flush=True)
    raw_rows: list[list[object]] = []
    agg: dict[tuple[str, str], dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    meta: dict[str, dict[str, dict[str, str]]] = collections.defaultdict(dict)

    for rot in range(rotations):
        for j, case in enumerate(MEMORY_CASES):
            for name, _ in rotated_engines(rot, j):
                line = run_bin(bins[name], ["memory", case], cpu, timeout=240)
                c = line.split("\t")
                raw_rows.append([rot] + c)
                d = agg[(case, name)]
                d["fill_ms"].append(float(c[2]))
                d["roll_ms"].append(float(c[3]))
                d["active_pss"].append(float(c[6]))
                d["idle_comp_ms"].append(float(c[9]))
                d["idle_pss"].append(float(c[10]))
                d["extract_ms"].append(float(c[11]))
                d["after_read_pss"].append(float(c[12]))
                record_result(meta[case], name, case, {
                    "idle_supported": c[8],
                    "history": c[13],
                    "retained": c[14],
                    "tail_digest": c[15],
                    "expected": c[16],
                })
        print(f"  memory rotation {rot + 1}/{rotations} complete", flush=True)

    write_tsv(
        out_dir / "memory-rollover-raw.tsv",
        [
            "rotation",
            "engine",
            "case",
            "fill_50k_ms",
            "median_rollover_50k_ms",
            "rounds_ms",
            "rounds_pss_kib",
            "active_pss_kib",
            "active_rss_kib",
            "idle_supported",
            "idle_compress_ms",
            "idle_pss_kib",
            "extract_ms",
            "after_read_pss_kib",
            "history_rows",
            "retained_lines",
            "tail_49000_digest",
            "expected",
        ],
        raw_rows,
    )

    summary_rows: list[list[object]] = []
    verify_rows: list[list[object]] = []
    for case in MEMORY_CASES:
        for e in ENGINE_NAMES:
            d = agg[(case, e)]
            m = meta[case][e]
            idle_pss_mib = (
                f"{statistics.median(d['idle_pss']) / 1024.0:.2f}"
                if m["idle_supported"] == "true"
                else "n/a"
            )
            idle_ms = (
                f"{statistics.median(d['idle_comp_ms']):.2f}"
                if m["idle_supported"] == "true"
                else "n/a"
            )
            summary_rows.append(
                [
                    case,
                    e,
                    f"{statistics.median(d['fill_ms']):.2f}",
                    f"{statistics.median(d['roll_ms']):.2f}",
                    f"{statistics.median(d['active_pss']) / 1024.0:.2f}",
                    idle_ms,
                    idle_pss_mib,
                    f"{statistics.median(d['extract_ms']):.2f}",
                    f"{statistics.median(d['after_read_pss']) / 1024.0:.2f}",
                    m["history"],
                    m["retained"],
                    m["expected"],
                ]
            )
        m = meta[case]
        verify_rows.append(
            [
                "memory",
                case,
                len({m[e]["tail_digest"] for e in ENGINE_NAMES}) == 1,
                "na",
                "na",
                "na",
                ",".join(f"{e}:{m[e]['history']}" for e in ENGINE_NAMES),
                "-",
                ",".join(f"{e}:{m[e]['expected']}" for e in ENGINE_NAMES),
                "libghostty-vt prunes whole ~400 KiB pages (~49,700 vs 50,000 rows); verified on shared 49,000-line suffix",
            ]
        )

    write_tsv(
        out_dir / "memory-rollover-summary.tsv",
        [
            "case",
            "engine",
            "fill_50k_ms",
            "median_rollover_50k_ms",
            "active_pss_mib",
            "idle_compress_ms",
            "idle_pss_mib",
            "extract_ms",
            "after_read_pss_mib",
            "history_rows",
            "retained_lines",
            "expected",
        ],
        summary_rows,
    )
    return verify_rows


def run_resize_suite(
    bins: dict[str, Path], cpu: int | None, rotations: int, out_dir: Path
) -> list[list[object]]:
    print(f"\n=== Narrowing & widening distinct history ({len(RESIZE_CASES)} cases x {rotations} rotations) ===", flush=True)
    raw_rows: list[list[object]] = []
    narrow_ms: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    widen_ms: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    meta: dict[str, dict[str, dict[str, str]]] = collections.defaultdict(dict)

    for rot in range(rotations):
        for j, case in enumerate(RESIZE_CASES):
            for name, _ in rotated_engines(rot, j):
                line = run_bin(bins[name], ["resize", case], cpu)
                c = line.split("\t")
                raw_rows.append([rot] + c)
                narrow_ms[case][name].append(float(c[3]))
                widen_ms[case][name].append(float(c[4]))
                record_result(meta[case], name, case, {
                    "widths": c[2],
                    "before_hist": c[5],
                    "narrow_hist": c[6],
                    "after_hist": c[7],
                    "roundtrip": c[8],
                    "before_digest": c[9],
                    "after_digest": c[10],
                    "before_exp": c[11],
                    "after_exp": c[12],
                    "req_2027": c[13],
                })
        print(f"  resize rotation {rot + 1}/{rotations} complete", flush=True)

    write_tsv(
        out_dir / "resize-raw.tsv",
        [
            "rotation",
            "engine",
            "case",
            "widths",
            "narrow_ms",
            "widen_ms",
            "before_history",
            "narrow_history",
            "after_history",
            "roundtrip_exact",
            "before_digest",
            "after_digest",
            "before_expected",
            "after_expected",
            "requires_2027",
        ],
        raw_rows,
    )

    summary_rows: list[list[object]] = []
    verify_rows: list[list[object]] = []
    for case in RESIZE_CASES:
        m = meta[case]
        n_med = {e: statistics.median(narrow_ms[case][e]) for e in ENGINE_NAMES}
        w_med = {e: statistics.median(widen_ms[case][e]) for e in ENGINE_NAMES}
        excluded: dict[str, str] = {}
        if m["lipan-vt"]["req_2027"] == "true":
            excluded["alacritty_terminal"] = "no DEC 2027 grapheme clustering"
        elig_n = {e: v for e, v in n_med.items() if e not in excluded}
        elig_w = {e: v for e, v in w_med.items() if e not in excluded}
        excl_str = "; ".join(f"{k}: {v}" for k, v in excluded.items()) if excluded else "none"
        summary_rows.append(
            [
                case,
                m["lipan-vt"]["widths"],
                f"{n_med['lipan-vt']:.3f}",
                f"{n_med['alacritty_terminal']:.3f}",
                f"{n_med['libghostty-vt']:.3f}",
                f"{n_med['rio-vt']:.3f}",
                min(elig_n, key=elig_n.get) if elig_n else "-",
                f"{w_med['lipan-vt']:.3f}",
                f"{w_med['alacritty_terminal']:.3f}",
                f"{w_med['libghostty-vt']:.3f}",
                f"{w_med['rio-vt']:.3f}",
                min(elig_w, key=elig_w.get) if elig_w else "-",
                excl_str,
            ]
        )
        elig_e = [e for e in ENGINE_NAMES if e not in excluded]
        verify_rows.append(
            [
                "resize",
                case,
                len({m[e]["after_digest"] for e in elig_e}) == 1,
                "na",
                "na",
                "na",
                ",".join(f"{e}:{m[e]['before_hist']}->{m[e]['narrow_hist']}->{m[e]['after_hist']}" for e in ENGINE_NAMES),
                "-",
                ",".join(f"{e}:{m[e]['after_exp']}(rt={m[e]['roundtrip']})" for e in ENGINE_NAMES),
                excl_str,
            ]
        )

    write_tsv(
        out_dir / "resize-summary.tsv",
        [
            "case",
            "widths",
            "lipan_narrow_ms",
            "alacritty_narrow_ms",
            "ghostty_narrow_ms",
            "rio_narrow_ms",
            "narrow_leader",
            "lipan_widen_ms",
            "alacritty_widen_ms",
            "ghostty_widen_ms",
            "rio_widen_ms",
            "widen_leader",
            "excluded_from_ranking",
        ],
        summary_rows,
    )
    return verify_rows


def run_observe_suite(
    bins: dict[str, Path], cpu: int | None, rotations: int, out_dir: Path
) -> list[list[object]]:
    print(f"\n=== Viewport, incremental damage & text extraction ({len(OBSERVE_CASES)} cases x {rotations} rotations) ===", flush=True)
    raw_rows: list[list[object]] = []
    primary_metric: dict[str, dict[str, list[float]]] = collections.defaultdict(
        lambda: collections.defaultdict(list)
    )
    meta: dict[str, dict[str, dict[str, str]]] = collections.defaultdict(dict)

    for rot in range(rotations):
        for j, case in enumerate(OBSERVE_CASES):
            for name, _ in rotated_engines(rot, j):
                line = run_bin(bins[name], ["observe", case], cpu)
                c = line.split("\t")
                primary_metric[case][name].append(float(c[2]))
                if case.startswith("extract-"):
                    raw_rows.append([rot] + c[:2] + ["-"] * 4 + c[2:])
                    record_result(meta[case], name, case, {
                        "unit": "ms",
                        "extra": f"bytes={c[4]},lines={c[5]},hist={c[6]}",
                        "digest": c[7],
                        "text_digest": c[7],
                        "status": c[8],
                    })
                else:
                    raw_rows.append([rot] + c[:6] + ["-"] * 5 + c[6:])
                    record_result(meta[case], name, case, {
                        "unit": "ns",
                        "extra": f"rows={c[3]},fresh_eq={c[4]}",
                        "digest": c[5],
                        "text_digest": c[6],
                        "status": c[7],
                    })
        print(f"  observe rotation {rot + 1}/{rotations} complete", flush=True)

    write_tsv(
        out_dir / "observe-raw.tsv",
        ["rotation", "engine", "case", "ns_per_op", "rows_read", "fresh_eq", "vp_digest", "ms_per_op", "mib_s", "bytes", "lines", "history", "text_digest", "status"],
        raw_rows,
    )

    summary_rows: list[list[object]] = []
    verify_rows: list[list[object]] = []
    for case in OBSERVE_CASES:
        m = meta[case]
        meds = {e: statistics.median(primary_metric[case][e]) for e in ENGINE_NAMES}
        excluded: dict[str, str] = {}
        eligible = {e: v for e, v in meds.items() if e not in excluded}
        leader = min(eligible, key=eligible.get) if eligible else "-"
        unit = m["lipan-vt"]["unit"]
        excl_str = "; ".join(f"{k}: {v}" for k, v in excluded.items()) if excluded else "none"
        fmt = (lambda v: f"{v:.3f}") if unit == "ms" else (lambda v: f"{v:.1f}")
        summary_rows.append(
            [
                case,
                unit,
                fmt(meds["lipan-vt"]),
                fmt(meds["alacritty_terminal"]),
                fmt(meds["libghostty-vt"]),
                fmt(meds["rio-vt"]),
                leader,
                "; ".join(f"{e}({m[e]['extra']})" for e in ENGINE_NAMES),
                excl_str,
            ]
        )
        elig_e = [e for e in ENGINE_NAMES if e not in excluded]
        verify_rows.append(
            [
                "observe",
                case,
                len({m[e]["text_digest"] for e in elig_e}) == 1 if unit == "ms" else "na",
                len({m[e]["digest"] for e in elig_e}) == 1 if unit == "ns" else "na",
                len({m[e]["text_digest"] for e in elig_e}) == 1 if unit == "ns" else "na",
                "na",
                ",".join(f"{e}:{m[e]['extra']}" for e in ENGINE_NAMES),
                "-",
                ",".join(f"{e}:{m[e]['status']}" for e in ENGINE_NAMES),
                excl_str,
            ]
        )

    write_tsv(
        out_dir / "observe-summary.tsv",
        [
            "case",
            "unit",
            "lipan",
            "alacritty",
            "ghostty",
            "rio",
            "leader",
            "details",
            "excluded_from_ranking",
        ],
        summary_rows,
    )
    return verify_rows


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cpu", type=int, default=6, help="Logical CPU core for taskset (-1 to disable)")
    parser.add_argument(
        "--target-dir",
        type=Path,
        default=Path(os.environ.get("CARGO_TARGET_DIR", str(REPO_ROOT / "target"))),
    )
    parser.add_argument("--out-dir", type=Path, default=REPO_ROOT / "target" / "standalone-vt-results")
    parser.add_argument("--build", action="store_true", help="Build release binaries before running")
    parser.add_argument(
        "--suite",
        choices=["all", "fixed", "variable", "apps", "latency", "memory", "resize", "observe"],
        default="all",
    )
    parser.add_argument("--quick", action="store_true", help="Fast smoke run (2 rotations)")
    parser.add_argument("--rotations-fixed", type=int, default=9)
    parser.add_argument("--rotations-variable", type=int, default=9)
    parser.add_argument("--rotations-apps", type=int, default=9)
    parser.add_argument("--rotations-latency", type=int, default=9)
    parser.add_argument("--rotations-memory", type=int, default=5)
    parser.add_argument("--rotations-resize", type=int, default=7)
    parser.add_argument("--rotations-observe", type=int, default=7)
    args = parser.parse_args()

    cpu = None if args.cpu < 0 else args.cpu
    if args.quick:
        args.rotations_fixed = 2
        args.rotations_variable = 2
        args.rotations_apps = 2
        args.rotations_latency = 2
        args.rotations_memory = 1
        args.rotations_resize = 2
        args.rotations_observe = 2

    if args.build:
        bins = build_binaries(args.target_dir)
    else:
        bins = {name: args.target_dir / "release" / bin_name for name, bin_name in ENGINES}
        missing = [str(p) for p in bins.values() if not p.exists()]
        if missing:
            bins = build_binaries(args.target_dir)

    args.out_dir.mkdir(parents=True, exist_ok=True)
    env_info = collect_environment(bins, cpu)

    verify_rows: list[list[object]] = []
    suites = (
        ["fixed", "variable", "apps", "latency", "memory", "resize", "observe"]
        if args.suite == "all"
        else [args.suite]
    )

    if "fixed" in suites:
        verify_rows.extend(run_fixed_suite(bins, cpu, args.rotations_fixed, args.out_dir))
    if "variable" in suites:
        verify_rows.extend(run_variable_suite(bins, cpu, args.rotations_variable, args.out_dir))
    if "apps" in suites:
        verify_rows.extend(run_apps_suite(bins, cpu, args.rotations_apps, args.out_dir))
    if "latency" in suites:
        verify_rows.extend(run_latency_suite(bins, cpu, args.rotations_latency, args.out_dir))
    if "memory" in suites:
        verify_rows.extend(run_memory_suite(bins, cpu, args.rotations_memory, args.out_dir))
    if "resize" in suites:
        verify_rows.extend(run_resize_suite(bins, cpu, args.rotations_resize, args.out_dir))
    if "observe" in suites:
        verify_rows.extend(run_observe_suite(bins, cpu, args.rotations_observe, args.out_dir))

    env_info["loadavg_end"] = list(os.getloadavg())
    env_info["rotations"] = {
        "fixed": args.rotations_fixed,
        "variable": args.rotations_variable,
        "apps": args.rotations_apps,
        "latency": args.rotations_latency,
        "memory": args.rotations_memory,
        "resize": args.rotations_resize,
        "observe": args.rotations_observe,
    }
    (args.out_dir / "environment.json").write_text(
        json.dumps(env_info, indent=2) + "\n", encoding="utf-8"
    )

    if verify_rows:
        write_tsv(
            args.out_dir / "verification.tsv",
            [
                "suite",
                "case",
                "eligible_text_match",
                "eligible_vp_match",
                "eligible_vp_text_match",
                "eligible_cursor_match",
                "history_by_engine",
                "cursor_by_engine",
                "expected_by_engine",
                "exclusions",
            ],
            verify_rows,
        )

    print(f"\nDone. Results written to {args.out_dir}", flush=True)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
