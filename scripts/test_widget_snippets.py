"""Regression cases for the widget guide documentation check."""
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

CHECKER = Path(__file__).with_name("check-widget-snippets.py")


class WidgetSnippetTests(unittest.TestCase):
    def check(self, markdown: str, expected: str) -> None:
        with tempfile.TemporaryDirectory() as directory:
            guide = Path(directory) / "guide.md"
            guide.write_text(markdown, encoding="utf-8")
            result = subprocess.run(
                [sys.executable, CHECKER, guide],
                # Exercise diagnostic mapping even when CI forces colored output.
                env={**os.environ, "CARGO_TERM_COLOR": "always"},
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(f"{guide}:{expected}", result.stderr)

    def test_removed_builder_is_reported_at_the_markdown_line(self):
        self.check(
            "# Demo\n\n```rust\nMouseRegion::new()\n    .enabled(true)\n```\n",
            "5:6: error[E0599]",
        )

    def test_optional_api_requires_its_feature_even_after_a_feature_build(self):
        self.check('```rust\ntui_lipan::QrCode::new("Hi")\n```\n', "2:")

    def test_missing_example_cannot_hide_a_fragment(self):
        self.check(
            "```rust\n// Fragment. See examples/no_such_app.rs.\napp.view()\n```\n",
            "2: missing examples/no_such_app.rs",
        )

    def test_ignore_is_not_a_fragment_marker(self):
        self.check("```rust,ignore\napp.view()\n```\n", "1: unsupported fence")

    def test_unclosed_fence_is_reported(self):
        self.check("## Title\n```rust\nText::new(\"Hi\")\n", "2: unclosed Rust fence")
