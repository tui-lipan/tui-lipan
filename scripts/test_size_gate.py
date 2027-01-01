"""Verdicts, symbol controls, toolchain pinning and reports for scripts/size_gate.py."""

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
import size_gate as gate  # noqa: E402


def sample_config():
    return {
        "toolchain": "1.96.1",
        "host": "x86_64-unknown-linux-gnu",
        "recorded_with": "rustc 1.96.1 (31fca3adb 2026-06-26)",
        "slack_pct": 1.0,
        "probes": {
            name: {"baseline_bytes": 4_500_000, "max_bytes": 4_545_000}
            for name in gate.PROBE_NAMES
        },
    }


def healthy_measurements(overrides=None):
    sizes = {name: 4_500_000 for name in gate.PROBE_NAMES}
    if overrides:
        sizes.update(overrides)
    return sizes


def healthy_symbols():
    return {
        "minimal": ["0000000000001000 t tui_lipan::render::renderers::text::render_text"],
        "flowchart": ["0000000000001000 t tui_lipan::render::renderers::flowchart::render_flowchart"],
        "editor": [
            "0000000000001000 t tui_lipan::render::renderers::text_area::render_text_area_node",
            "0000000000001000 t tui_lipan::app::input::handlers::text_area::handle_key",
        ],
        "collections": [
            "0000000000001000 t tui_lipan::render::renderers::list::render_list_node",
            "0000000000001000 t tui_lipan::render::renderers::table::render_table_node",
        ],
        "charts": [
            "0000000000001000 t tui_lipan::render::renderers::chart::render_chart",
            "0000000000001000 t tui_lipan::render::renderers::sparkline::render_sparkline",
            "0000000000001000 t tui_lipan::render::renderers::heatmap::render_heatmap",
        ],
        "tabs": [
            "0000000000001000 t tui_lipan::render::renderers::draggable_tab_bar::render_draggable_tab_bar_node",
            "0000000000001000 t tui_lipan::app::input::drag::widgets::handle_draggable_tab_bar_drag",
            "0000000000001000 t tui_lipan::widgets::draggable_tab_bar::reconcile::reconcile_draggable_tab_bar",
            "0000000000001000 t tui_lipan::widgets::draggable_tab_bar::layout::measure_draggable_tab_bar",
        ],
        "default": ["0000000000001000 t tui_lipan::render::renderers::text::render_text"],
        "terminal": ["0000000000001000 t tui_lipan::render::renderers::terminal::render_terminal"],
    }


def pinned_info():
    return {
        "release": "1.96.1",
        "host": "x86_64-unknown-linux-gnu",
        "version": "rustc 1.96.1 (31fca3adb 2026-06-26)",
    }


class ThresholdTests(unittest.TestCase):
    def test_committed_thresholds_file_is_valid(self):
        config = gate.load_thresholds()
        self.assertEqual(config["toolchain"], "1.96.1")
        self.assertEqual(tuple(config["probes"].keys()), gate.PROBE_NAMES)

    def test_exact_budget_boundary_passes_and_one_byte_over_fails(self):
        cfg = sample_config()
        at_limit = gate.evaluate_sizes(cfg, healthy_measurements({"minimal": 4_545_000}))
        self.assertEqual(gate.verdict(at_limit, gate.evaluate_symbols(healthy_symbols())), "pass")
        self.assertEqual(at_limit[0]["headroom_bytes"], 0)

        over_limit = gate.evaluate_sizes(cfg, healthy_measurements({"minimal": 4_545_001}))
        self.assertEqual(
            gate.verdict(over_limit, gate.evaluate_symbols(healthy_symbols())),
            "regression",
        )
        self.assertEqual(over_limit[0]["status"], "regression")
        self.assertEqual(over_limit[0]["headroom_bytes"], -1)

    def test_smaller_binary_is_marked_improved(self):
        rows = gate.evaluate_sizes(
            sample_config(), healthy_measurements({"minimal": 4_400_000})
        )
        self.assertEqual(rows[0]["status"], "improved")
        self.assertEqual(rows[0]["delta_bytes"], -100_000)

    def test_malformed_thresholds_returns_broken_error_report(self):
        good = sample_config()
        missing_probe = copy.deepcopy(good)
        del missing_probe["probes"]["tabs"]
        inverted = copy.deepcopy(good)
        inverted["probes"]["minimal"]["max_bytes"] = 4_400_000
        for payload in ("{", "[]", json.dumps(missing_probe), json.dumps(inverted)):
            out = io.StringIO()
            with (
                tempfile.TemporaryDirectory() as tmp,
                self.subTest(payload=payload[:40]),
                mock.patch.dict(os.environ),
                contextlib.redirect_stdout(out),
            ):
                os.environ.pop("GITHUB_STEP_SUMMARY", None)
                path = Path(tmp) / "thresholds.json"
                path.write_text(payload, encoding="utf-8")
                code = gate.main(["check", "--thresholds", str(path), "--json"])
            self.assertEqual(code, gate.BROKEN)
            report = json.loads(out.getvalue())
            self.assertEqual(report["status"], "error")
            self.assertIn("thresholds.json", report["error"])


class SymbolControlTests(unittest.TestCase):
    def test_healthy_controls_pass(self):
        summary = gate.evaluate_symbols(healthy_symbols())
        self.assertEqual(summary["failures"], [])
        self.assertEqual(summary["positive_passed"], summary["positive_total"])
        self.assertEqual(summary["negative_passed"], summary["negative_total"])

    def test_missing_positive_control_symbol_fails(self):
        syms = healthy_symbols()
        syms["tabs"] = [line for line in syms["tabs"] if "render_draggable_tab_bar" not in line]
        summary = gate.evaluate_symbols(syms)
        self.assertEqual(len(summary["failures"]), 1)
        self.assertEqual(summary["failures"][0]["kind"], "positive")
        self.assertEqual(summary["failures"][0]["probe"], "tabs")

    def test_leaked_draggable_tab_bar_symbol_in_minimal_fails(self):
        syms = healthy_symbols()
        syms["minimal"].append(
            "0000000000002000 t tui_lipan::widgets::draggable_tab_bar::DraggableTabBar::viewport_layout"
        )
        summary = gate.evaluate_symbols(syms)
        self.assertEqual(len(summary["failures"]), 1)
        self.assertEqual(summary["failures"][0]["kind"], "negative")
        self.assertEqual(summary["failures"][0]["probe"], "minimal")
        self.assertIn("DraggableTabBar", summary["failures"][0]["control"])

    def test_flowchart_does_not_exempt_document_layout(self):
        syms = healthy_symbols()
        syms["flowchart"].append(
            "0000000000002000 t tui_lipan::widgets::document_view::reconcile::reconcile_document_view"
        )
        summary = gate.evaluate_symbols(syms)
        self.assertEqual(len(summary["failures"]), 1)
        self.assertIn("DocumentView", summary["failures"][0]["control"])

    def test_leaked_hex_area_symbol_in_minimal_fails(self):
        leaked = (
            "0000000000002000 t tui_lipan::render::renderers::hex_area::render_hex_area_node",
            "0000000000002000 t tui_lipan::app::input::handlers::hex_area::handle_key",
            "0000000000002000 t tui_lipan::app::input::drag::widgets::handle_hex_area_drag",
            "0000000000002000 t tui_lipan::app::input::hex_history::HexHistory::apply_change",
            "0000000000002000 t tui_lipan::widgets::hex_area::reconcile::reconcile_hex_area",
            "0000000000002000 t tui_lipan::widgets::hex_area::layout::measure_hex_area",
            "0000000000002000 t tui_lipan::widgets::hex_area::pointer_hit",
        )
        for symbol in leaked:
            with self.subTest(symbol=symbol):
                syms = healthy_symbols()
                syms["minimal"].append(symbol)
                summary = gate.evaluate_symbols(syms)
                self.assertEqual(len(summary["failures"]), 1)
                self.assertEqual(summary["failures"][0]["kind"], "negative")
                self.assertEqual(summary["failures"][0]["probe"], "minimal")
                self.assertIn("HexArea", summary["failures"][0]["control"])


class ToolchainAndReportTests(unittest.TestCase):
    def test_toolchain_mismatch_fails_unless_explicitly_allowed(self):
        wrong = {"release": "1.101.0", "host": "x86_64-unknown-linux-gnu", "version": "rustc 1.101.0"}
        with (
            mock.patch.dict(os.environ, {"RUSTUP_TOOLCHAIN": "1.101.0"}),
            mock.patch.object(gate, "rustc_info", return_value=wrong),
        ):
            with self.assertRaisesRegex(gate.GateError, "expected Rust 1.96.1"):
                gate.prepare_toolchain(sample_config(), allow_mismatch=False)
            _, info, matched = gate.prepare_toolchain(sample_config(), allow_mismatch=True)
            self.assertEqual(info["release"], "1.101.0")
            self.assertFalse(matched)

    def test_advisory_run_cannot_repin_thresholds(self):
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(gate, "prepare_toolchain", return_value=({}, pinned_info(), False)),
            mock.patch.object(gate, "measure_probes") as measure,
            mock.patch.dict(os.environ),
            contextlib.redirect_stdout(io.StringIO()) as out,
        ):
            os.environ.pop("GITHUB_STEP_SUMMARY", None)
            path = Path(tmp) / "thresholds.json"
            original = json.dumps(sample_config())
            path.write_text(original, encoding="utf-8")
            code = gate.main(["check", "--thresholds", str(path), "--allow-toolchain-mismatch",
                              "--update", "--json"])
            self.assertEqual(code, gate.BROKEN)
            self.assertIn("pinned", json.loads(out.getvalue())["error"])
            measure.assert_not_called()
            self.assertEqual(path.read_text(encoding="utf-8"), original)

    def test_timeout_keeps_partial_stderr_in_the_gate_error(self):
        timeout = gate.subprocess.TimeoutExpired(["cargo"], 1, stderr=b"build lock")
        with mock.patch.object(gate.subprocess, "run", side_effect=timeout):
            with self.assertRaisesRegex(gate.GateError, "build lock"):
                gate.execute(["cargo"], "probe", timeout=1)

    def test_auto_selects_pinned_rustup_toolchain_when_env_unset(self):
        wrong = {"release": "1.98.1", "host": "x86_64-unknown-linux-gnu", "version": "rustc 1.98.1"}
        calls = []

        def fake_rustc_info(env):
            calls.append(env.get("RUSTUP_TOOLCHAIN"))
            return pinned_info() if env.get("RUSTUP_TOOLCHAIN") == "1.96.1" else wrong

        with (
            mock.patch.dict(os.environ, {}, clear=False),
            mock.patch.object(gate, "rustc_info", side_effect=fake_rustc_info),
            mock.patch.object(gate, "has_rustup_toolchain", return_value=True),
        ):
            os.environ.pop("RUSTUP_TOOLCHAIN", None)
            env, info, matched = gate.prepare_toolchain(sample_config(), allow_mismatch=False)
        self.assertEqual(calls, [None, "1.96.1"])
        self.assertEqual(env["RUSTUP_TOOLCHAIN"], "1.96.1")
        self.assertEqual(info["release"], "1.96.1")
        self.assertTrue(matched)

    def test_check_writes_json_markdown_and_step_summary(self):
        out = io.StringIO()
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(gate, "load_thresholds", return_value=sample_config()),
            mock.patch.object(
                gate,
                "prepare_toolchain",
                return_value=({}, pinned_info(), True),
            ),
            mock.patch.object(
                gate,
                "measure_probes",
                return_value=(healthy_measurements({"minimal": 4_490_000}), healthy_symbols()),
            ),
            mock.patch.dict(os.environ),
            contextlib.redirect_stdout(out),
        ):
            tmp_dir = Path(tmp)
            md_path = tmp_dir / "report.md"
            json_path = tmp_dir / "report.json"
            summary_path = tmp_dir / "summary.md"
            os.environ["GITHUB_STEP_SUMMARY"] = str(summary_path)
            code = gate.main(
                [
                    "check",
                    "--json",
                    "--markdown-out",
                    str(md_path),
                    "--json-out",
                    str(json_path),
                ]
            )
            self.assertEqual(code, gate.PASS)
            report = json.loads(out.getvalue())
            self.assertEqual(report["status"], "pass")
            self.assertEqual(json.loads(json_path.read_text(encoding="utf-8")), report)
            md = md_path.read_text(encoding="utf-8")
            self.assertIn("## Binary size gate", md)
            self.assertIn("| `minimal` |", md)
            self.assertIn("| `tabs` |", md)
            self.assertEqual(summary_path.read_text(encoding="utf-8"), md)

    def test_update_refuses_to_write_when_symbol_control_fails(self):
        syms = healthy_symbols()
        syms["minimal"].append(
            "0000000000002000 t tui_lipan::render::renderers::draggable_tab_bar::render_draggable_tab_bar"
        )
        out = io.StringIO()
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(
                gate,
                "prepare_toolchain",
                return_value=({}, pinned_info(), True),
            ),
            mock.patch.object(
                gate,
                "measure_probes",
                return_value=(healthy_measurements(), syms),
            ),
            mock.patch.dict(os.environ),
            contextlib.redirect_stdout(out),
        ):
            os.environ.pop("GITHUB_STEP_SUMMARY", None)
            path = Path(tmp) / "thresholds.json"
            original = json.dumps(sample_config(), indent=2) + "\n"
            path.write_text(original, encoding="utf-8")
            code = gate.main(["check", "--thresholds", str(path), "--update", "--json"])
            self.assertEqual(code, gate.REGRESSION)
            self.assertEqual(path.read_text(encoding="utf-8"), original)

    def test_update_writes_baseline_and_recomputes_budget(self):
        out = io.StringIO()
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(
                gate,
                "prepare_toolchain",
                return_value=({}, pinned_info(), True),
            ),
            mock.patch.object(
                gate,
                "measure_probes",
                return_value=(healthy_measurements({"minimal": 4_000_000}), healthy_symbols()),
            ),
            mock.patch.dict(os.environ),
            contextlib.redirect_stdout(out),
        ):
            os.environ.pop("GITHUB_STEP_SUMMARY", None)
            path = Path(tmp) / "thresholds.json"
            path.write_text(json.dumps(sample_config(), indent=2) + "\n", encoding="utf-8")
            code = gate.main(["check", "--thresholds", str(path), "--update"])
            self.assertEqual(code, gate.PASS)
            updated = json.loads(path.read_text(encoding="utf-8"))
            self.assertEqual(updated["probes"]["minimal"]["baseline_bytes"], 4_000_000)
            self.assertEqual(updated["probes"]["minimal"]["max_bytes"], 4_040_000)


if __name__ == "__main__":
    unittest.main()
