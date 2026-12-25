"""Identify PRs that can skip Rust CI. Unknown paths need the full suite."""

from pathlib import PurePosixPath
import subprocess


def documentation(path: str) -> bool:
    # Rust includes these pages in the CLI, benchmarks, or contract tests, and
    # check-agent-workflow.py runs or checks the commands in the CLI guides.
    if path.startswith("docs/widgets/") or path in {
        "docs/agent-checks.md",
        "docs/agents.md",
        "docs/automation.md",
        "docs/debugger.md",
        "docs/diagnose.md",
        "docs/keybindings.md",
        "docs/macros.md",
        "docs/perf.md",
        "docs/semantic-diff.md",
        "docs/text-editing.md",
    }:
        return False

    if path.startswith(("docs/.vitepress/", "docs/public/")):
        return True

    file = PurePosixPath(path)
    if file.suffix != ".md":
        return False
    # In particular, crate READMEs can contain rustdoc tests.
    return (
        len(file.parts) == 1
        or path.startswith(("docs/", ".agents/"))
        or path in {"tests/AGENTS.md", ".github/PULL_REQUEST_TEMPLATE.md"}
        or (len(file.parts) == 3 and file.match("crates/*/AGENTS.md"))
    )


def docs_only(diff: bytes) -> bool:
    if not diff or not diff.endswith(b"\0"):
        return False
    paths = diff[:-1].split(b"\0")
    return all(documentation(path.decode(errors="surrogateescape")) for path in paths)


if __name__ == "__main__":
    # Compare the PR merge commit with its base. Treat a rename as deletion
    # plus addition so moving a source file into docs cannot hide the deletion.
    changes = subprocess.check_output(
        ["git", "diff", "--name-only", "--no-renames", "-z", "HEAD^1", "HEAD"]
    )
    print("docs_only=true" if docs_only(changes) else "docs_only=false")
