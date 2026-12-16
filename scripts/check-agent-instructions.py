#!/usr/bin/env python3
"""Check repository-specific agent routes and source paths from the repository root."""

import re
import sys
from pathlib import Path

errors = []
root = Path("AGENTS.md")
guide = root.read_text(encoding="utf-8")
if Path("CLAUDE.md").read_text(encoding="utf-8").strip() != "@AGENTS.md":
    errors.append("CLAUDE.md must import only @AGENTS.md")

# Git checks out symlinks as plain files when core.symlinks is false.
link = Path(".claude/skills")
target = link.readlink().as_posix() if link.is_symlink() else (
    link.read_text(encoding="utf-8") if link.is_file() else None
)
if target != "../.agents/skills":
    errors.append(f"{link} must point to ../.agents/skills")

instructions = list(Path(".agents/instructions").glob("*.md"))
skills = Path(".agents/skills")
for path in [*instructions, *skills.glob("*/SKILL.md")]:
    if f"({path.as_posix()})" not in guide:
        errors.append(f"{path} has no link from {root}")

# Check literal paths only. Skip example placeholders and generated output.
source_path = re.compile(r"`((?:src|examples|tests|docs|crates|scripts)/[\w./-]+)`")
local_link = re.compile(r"\[[^\]\n]*\]\((?![a-z]+:)([^#)\s]+)(?:#[^)]*)?\)")
for path in [
    root,
    Path("tests/AGENTS.md"),
    *Path("crates").glob("*/AGENTS.md"),
    *instructions,
    *skills.rglob("*.md"),
]:
    text = path.read_text(encoding="utf-8")
    for name in source_path.findall(text):
        if not Path(name).exists():
            errors.append(f"{path} names missing repository path {name}")
    for name in local_link.findall(text):
        if not (path.parent / name).exists():
            errors.append(f"{path} links to missing file {name}")

if errors:
    sys.exit("\n".join(errors))
