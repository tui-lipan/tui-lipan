"""Verdicts of the performance gate on known measurements."""

import contextlib
import copy
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
import perf_gate as gate  # noqa: E402


def counts(**metrics):
    base = {"allocations": 100, "allocated_bytes": 1000, "frames": 4, "damaged_cells": 8,
            "wait_us": 0}
    phases = {"view": [60, 600], "paint": [40, 400]}
    return {"interactions": 4, "workloads": {"typing": {"metrics": base | metrics,
                                                        "phases": phases}}}


def failures(current):
    return {row["metric"]: row for row in gate.evaluate(counts(), current)
            if row["status"] == "regression"}


class CountTests(unittest.TestCase):
    def test_slack_applies_to_allocations_only(self):
        self.assertFalse(failures(counts(allocations=105, allocated_bytes=1050)))
        found = failures(counts(allocations=106, allocated_bytes=1051, frames=5, damaged_cells=9))
        self.assertEqual(found.keys(), {"allocations", "allocated_bytes", "frames",
                                        "damaged_cells"})

    def test_a_wait_where_there_was_none_fails_without_a_ratio(self):
        self.assertIsNone(failures(counts(wait_us=1))["wait_us"]["ratio"])

    def test_a_regression_names_the_phases_that_grew(self):
        current = counts(allocated_bytes=1300)
        current["workloads"]["typing"]["phases"] = {"view": [60, 950], "paint": [40, 350]}
        self.assertEqual(failures(current)["allocated_bytes"]["phases"],
                         [{"phase": "view", "baseline": 600, "current": 950}])

    def test_a_dropped_workload_is_not_a_pass(self):
        current = copy.deepcopy(counts())
        current["workloads"]["other"] = current["workloads"].pop("typing")
        with self.assertRaises(gate.GateError):
            gate.evaluate(counts(), current)


class BaselineTests(unittest.TestCase):
    def test_the_committed_baseline_is_well_formed(self):
        self.assertEqual(gate.load_baseline().keys(), {"recorded_with", "interactions",
                                                       "workloads"})

    def test_a_malformed_baseline_is_a_setup_error_in_the_report(self):
        good = {"recorded_with": "x", **counts()}
        missing = copy.deepcopy(good)
        del missing["workloads"]["typing"]["metrics"]["frames"]
        for text in ("{", "[]", json.dumps(good | {"workloads": {}}), json.dumps(missing),
                     json.dumps({"recorded_with": "x", **counts(frames="4")})):
            out = io.StringIO()
            with (tempfile.TemporaryDirectory() as root, self.subTest(text=text[:40]),
                  mock.patch.object(gate, "ROOT", Path(root)),
                  mock.patch.object(gate, "BASELINE", Path(root, "base.json")),
                  mock.patch.object(gate, "build"), mock.patch.object(gate, "toolchain"),
                  mock.patch.object(gate, "run", return_value=counts()),
                  mock.patch.dict(os.environ), contextlib.redirect_stdout(out)):
                os.environ.pop("GITHUB_STEP_SUMMARY", None)
                Path(root, "base.json").write_text(text)
                self.assertEqual(gate.main(["check", "--json"]), gate.BROKEN)
            report = json.loads(out.getvalue())
            self.assertEqual(report["status"], "error")
            self.assertIn("base.json", report["error"])


class SelfTestTests(unittest.TestCase):
    def test_a_fault_that_goes_unnoticed_leaves_no_passing_report(self):
        out = io.StringIO()
        with (mock.patch.object(gate, "build"), mock.patch.object(gate, "toolchain"),
              mock.patch.object(gate, "load_baseline",
                                return_value={"recorded_with": "x", **counts()}),
              mock.patch.object(gate, "run", return_value=counts()),
              mock.patch.dict(os.environ), contextlib.redirect_stdout(out)):
            os.environ.pop("GITHUB_STEP_SUMMARY", None)
            self.assertEqual(gate.main(["check", "--self-test", "--json"]), gate.BROKEN)
        self.assertEqual(json.loads(out.getvalue())["status"], "error")

    def test_a_hung_workload_is_reported_with_its_output(self):
        with self.assertRaisesRegex(gate.GateError, "(?s)base did not finish.*running typing"):
            gate.execute([sys.executable, "-uc",
                          "import time; print('running typing'); time.sleep(9)"],
                         "the base", 0.3, capture_output=True)


class TimeTests(unittest.TestCase):
    def judge(self, ratios):
        def side(values):
            return [{"typing": {"p50_ns": v, "p95_ns": v}} for v in values]
        base = side([1000] * len(ratios))
        return gate.verdict(gate.judge_times(base, side([1000 * r for r in ratios])))

    def test_verdicts(self):
        self.assertEqual(self.judge([1.0] * 20), "pass")
        self.assertEqual(self.judge([1.3] * 20), "regression")
        # A few slow rounds are noise. A split is neither a pass nor a regression.
        self.assertEqual(self.judge([1.0] * 16 + [3.0] * 4), "pass")
        self.assertEqual(self.judge([1.0] * 10 + [1.3] * 10), "inconclusive")


if __name__ == "__main__":
    unittest.main()
