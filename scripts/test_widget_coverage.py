"""Regression cases for stale widget inventory references."""

import runpy
import tempfile
import unittest
from pathlib import Path

check = runpy.run_path(str(Path(__file__).with_name("check-widget-coverage.py")))["check"]


class WidgetCoverageTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.put("docs/widgets/index.md", "| `Grid` | Tracks |")
        self.put("docs/widgets/layout.md", "## Grid\n")
        self.put("tests/widget_behavior_suite.rs", '''#[path = "suites/widget_behavior/grid.rs"]
mod grid;
''')
        self.test = "tests/suites/widget_behavior/grid.rs"
        self.put(self.test, "#[test]\nfn resize() { assert!(true); }\n")
        self.row = (
            '| `Grid` | [Tracks](suites/widget_behavior/grid.rs "resize") | '
            'N/A — Passive | Open — Reading order | Open — Measures | '
            '[Guide](../docs/widgets/layout.md#grid) |'
        )
        self.inventory = "tests/widget-coverage.md"
        self.put(self.inventory, self.row)
        self.assertEqual(check(self.root), [])

    def put(self, path, text):
        output = self.root / path
        output.parent.mkdir(exist_ok=True, parents=True)
        output.write_text(text, encoding="utf-8")

    def test_inventory_must_follow_index_and_explain_every_axis(self):
        self.put("docs/widgets/index.md", "| `Grid` | Tracks |\n| `Flow` | Wrap |")
        self.put(self.inventory, self.row + "\n" + self.row.replace("Open — Measures", ""))
        errors = "\n".join(check(self.root))
        self.assertIn("duplicate inventory row Grid", errors)
        self.assertIn("missing inventory row Flow", errors)
        self.assertIn("Grid Cost", errors)

    def test_renamed_ignored_or_unregistered_cases_lose_their_evidence(self):
        for content in (
            "#[test]\nfn renamed() {}",
            "#[ignore]\n#[test]\nfn resize() {}",
            "fn resize() {}",
        ):
            with self.subTest(content=content):
                self.put(self.test, content)
                self.assertIn("Grid Update", "\n".join(check(self.root)))
        self.put(self.test, "#[test]\nfn resize() {}")
        self.put("tests/widget_behavior_suite.rs", "")
        self.assertIn("not registered", "\n".join(check(self.root)))

    def test_guide_must_still_cover_the_widget_in_the_linked_section(self):
        self.put("docs/widgets/layout.md", "## Grid layout\n")
        self.assertIn("Grid Documentation", "\n".join(check(self.root)))
