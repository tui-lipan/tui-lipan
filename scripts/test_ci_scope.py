import unittest

from scripts.ci_scope import docs_only


class DocumentationScope(unittest.TestCase):
    def test_prose_and_site_changes(self):
        self.assertTrue(
            docs_only(
                b"README.md\0ROADMAP.md\0docs/design/large collections.md\0"
                b"docs/.vitepress/config.ts\0crates/lipan-cli/AGENTS.md\0"
            )
        )

    def test_rust_inputs_and_unrecognized_paths_need_full_ci(self):
        for path in (
            b"docs/widgets/input.md",
            b"docs/agents.md",
            b"docs/agent-checks.md",
            b"docs/automation.md",
            b"docs/debugger.md",
            b"docs/diagnose.md",
            b"docs/semantic-diff.md",
            b"docs/macros.md",
            b"docs/keybindings.md",
            b"docs/perf.md",
            b"docs/text-editing.md",
            b"crates/lipan-game/README.md",
            b"Cargo.toml",
            b".github/workflows/ci.yml",
            b"scripts/check-format",
            b"docs/example.rs",
            b"src/file\nREADME.md",
            b"tests/fixture.md",
        ):
            with self.subTest(path=path):
                self.assertFalse(docs_only(b"README.md\0" + path + b"\0"))

    def test_code_anywhere_in_the_diff_keeps_full_ci(self):
        self.assertFalse(docs_only(b"docs/page.md\0" * 301 + b"src/lib.rs\0"))
        self.assertFalse(docs_only(b"src/lib.rs\0docs/page.md\0"))

    def test_empty_or_incomplete_diff_keeps_full_ci(self):
        self.assertFalse(docs_only(b""))
        self.assertFalse(docs_only(b"README.md"))
