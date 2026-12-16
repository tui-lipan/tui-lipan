#!/usr/bin/env python3
"""Evaluate paired Rozi session p99s against docs/native-terminal-readiness.md."""

import argparse
import csv
from math import comb, isfinite
from statistics import median

ROUNDS = {"idle": 12, "loaded": 48}
EXTENDED_ROUNDS = {**ROUNDS, "loaded": 192}
MODES = ("rapid", "paced", "burst")
ENGINES = ("native", "alacritty", "ghostty", "control")
LIMIT = 1.10


def rank(n, denominator):
    """Largest one-based tail rank with binomial probability <= 1/denominator."""
    tail = 0
    for i in range(n):
        tail += comb(n, i)
        if tail * denominator > 2**n:
            if not i:
                raise ValueError("too few independent rounds for a bound")
            return i
    raise AssertionError("unreachable binomial tail")


def compare(ratios):
    """Median paired ratio and exact one-sided bounds, assuming independent rounds."""
    values = sorted(ratios)
    n = len(values)
    # A pass requires every comparison to clear its upper bound. In contrast,
    # any one of six lower bounds can flag a regression, so adjust those six.
    upper = values[-rank(n, 20)]
    lower = values[rank(n, 20 * 6) - 1]
    result = "pass" if upper <= LIMIT else "regression" if lower > LIMIT else "inconclusive"
    return median(values), lower, upper, result


def read_sessions(file, rounds=ROUNDS):
    sessions = {}
    for row in csv.DictReader(file, delimiter="\t"):
        load, mode, engine = row["load"], row["mode"], row["engine"]
        trial = int(row["round"])
        key = (load, mode, trial, engine)
        value = float(row["p99_us"])
        if (load not in rounds or mode not in MODES or engine not in ENGINES
                or not 1 <= trial <= rounds[load] or key in sessions
                or not isfinite(value) or value <= 0
                or int(row["samples"]) != (1000 if mode == "burst" else 2000)):
            raise ValueError(f"invalid or duplicate session {key}")
        sessions[key] = value
    expected = sum(rounds.values()) * len(MODES) * len(ENGINES)
    if len(sessions) != expected:
        raise ValueError(f"expected {expected} session summaries, got {len(sessions)}")
    return sessions


def evaluate(sessions, rounds=ROUNDS):
    if len(sessions) != sum(rounds.values()) * len(MODES) * len(ENGINES):
        raise ValueError("session count disagrees with the selected protocol")
    idle = max(v for (load, _, _, k), v in sessions.items()
               if load == "idle" and k in ("native", "control"))
    results = {}
    for mode in MODES:
        for reference in ENGINES[1:]:
            ratios = [
                sessions["loaded", mode, i, "native"] / sessions["loaded", mode, i, reference]
                for i in range(1, rounds["loaded"] + 1)
            ]
            results[mode, reference] = compare(ratios)
    verdicts = [v[-1] for (_, k), v in results.items() if k != "control"]
    if idle >= 1000:
        verdict = "idle limit exceeded"
    elif any(results[m, "control"][-1] == "regression" for m in MODES):
        verdict = "inconclusive (identical engines diverged)"
    elif "regression" in verdicts:
        verdict = "regression"
    elif "inconclusive" in verdicts:
        verdict = "inconclusive"
    else:
        verdict = "pass"
    return idle, results, verdict


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sessions", type=argparse.FileType("r"), help="session summaries in TSV format")
    parser.add_argument("--extended", action="store_true", help="require 192 loaded rounds")
    args = parser.parse_args()
    rounds = EXTENDED_ROUNDS if args.extended else ROUNDS
    idle, results, verdict = evaluate(read_sessions(args.sessions, rounds), rounds)
    print(f"Maximum idle Native session p99 {idle:.2f} µs")
    print("mode\treference\tmedian\tlower\tupper\tresult")
    for (mode, engine), (point, lower, upper, result) in results.items():
        print(f"{mode}\t{engine}\t{point:.4f}\t{lower:.4f}\t{upper:.4f}\t{result}")
    print(verdict)
    return 0 if verdict == "pass" else 1


if __name__ == "__main__":
    raise SystemExit(main())
