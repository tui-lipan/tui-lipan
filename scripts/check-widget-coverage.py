#!/usr/bin/env python3
"""Check the widget inventory and optionally show one widget's evidence."""

from __future__ import annotations

import argparse
import re
import sys
from collections import Counter
from functools import lru_cache
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
INVENTORY = Path("tests/widget-coverage.md")
AXES = ("Update", "Interaction", "Accessibility", "Cost", "Documentation")
INDEX_ROW = re.compile(r"^\s*\|\s*`([A-Z]\w*)`\s*\|", re.MULTILINE)
TEST_LINK = re.compile(r'\[([^\]]+)\]\(([\w./-]+\.rs) "(\w+)"\)')
DOC_LINK = re.compile(r"\[([^\]]+)\]\(([\w./-]+\.md)#([\w-]+)\)")
TEST = re.compile(
    r"^[ \t]*((?:#\[[^\n]*\]\s*)+)fn\s+(\w+)\s*\(",
    re.MULTILINE,
)


@lru_cache(maxsize=None)
def read(path: Path) -> str:
    return path.read_text(encoding="utf-8")


def check_guide(path: Path, slug: str, widget: str) -> None:
    for section in re.split(r"(?m)(?=^#{1,6} )", read(path)):
        if not section.startswith("#"):
            continue
        heading = section.splitlines()[0].lstrip("# ")
        anchor = re.sub(r"[^\w -]", "", heading.lower()).replace(" ", "-")
        if anchor == slug and re.search(rf"\b{widget}\b", section):
            return
    raise ValueError(f"missing section #{slug} mentioning {widget}")


def test_location(root: Path, path: Path, name: str) -> int:
    text = read(path)
    matches = [
        m for m in TEST.finditer(text)
        if m[2] == name and "#[test]" in m[1] and "#[ignore" not in m[1]
    ]
    if len(matches) != 1:
        raise ValueError(f"expected one #[test] fn {name} in {path.relative_to(root)}")
    if path.is_relative_to(root / "tests/suites"):
        suite = path.relative_to(root / "tests/suites").parts[0]
        harness = root / f"tests/{suite}_suite.rs"
        module = re.escape(path.relative_to(root / "tests").as_posix())
        if not re.search(rf'(?m)^#\[path\s*=\s*"{module}"\]\s*mod\s+\w+;', read(harness)):
            raise ValueError(f"{path.name} is not registered in {harness.name}")
    return text.count("\n", 0, matches[0].start(2)) + 1


def evidence(root: Path, widget: str, axis: str, cell: str) -> str:
    if re.fullmatch(r"(Open|N/A) — \S.*", cell):
        return cell
    docs = axis == "Documentation"
    link = (DOC_LINK if docs else TEST_LINK).fullmatch(cell)
    if not link:
        raise ValueError(f"expected a {'guide' if docs else 'test'} link or a reason")
    label, target, key = link.groups()
    path = (root / INVENTORY.parent / target).resolve()
    allowed = ("docs",) if docs else ("src", "tests", "crates", "examples")
    if not any(path.is_relative_to(root / folder) for folder in allowed):
        raise ValueError(f"unexpected path {target}")
    location = path.relative_to(root)
    if docs:
        check_guide(path, key, widget)
        return f"{location}#{key}"
    line = test_location(root, path, key)
    return f"{label} — {location}:{line}  {key}"


def check(root: Path, show: str | None = None) -> list[str]:
    read.cache_clear()
    index = INDEX_ROW.findall(read(root / "docs/widgets/index.md"))
    found = []
    errors = []
    if not index:
        errors.append("no widget rows found in docs/widgets/index.md")
    if show and show not in index:
        errors.append(f"unknown widget {show}")

    for number, line in enumerate(read(root / INVENTORY).splitlines(), 1):
        if not line.startswith("|"):
            continue
        cells = [c.strip() for c in line.strip("|").split("|")]
        if cells == ["Widget", *AXES] or all(c == "---" for c in cells):
            continue
        match = re.fullmatch(r"`([A-Z]\w*)`", cells[0])
        if not match or len(cells) != len(AXES) + 1:
            errors.append(f"{INVENTORY}:{number} expected a widget and five axes")
            continue
        widget = match[1]
        found.append(widget)
        for axis, cell in zip(AXES, cells[1:]):
            try:
                detail = evidence(root, widget, axis, cell)
            except (OSError, ValueError) as error:
                errors.append(f"{INVENTORY}:{number} {widget} {axis}: {error}")
            else:
                if widget == show:
                    print(f"{axis:<15} {detail}")

    for widget, count in Counter(found).items():
        if count > 1:
            errors.append(f"duplicate inventory row {widget}")
    if index != found:
        for name in sorted(set(index) - set(found)):
            errors.append(f"missing inventory row {name}")
        for name in sorted(set(found) - set(index)):
            errors.append(f"unindexed widget {name}")
        if set(index) == set(found):
            errors.append("match the row order in docs/widgets/index.md")
    return errors


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("widget", nargs="?", help="Print source locations for this widget")
    errors = check(ROOT, parser.parse_args().widget)
    if errors:
        print("\n".join(errors), file=sys.stderr)
        return 1
    widgets = INDEX_ROW.findall(read(ROOT / "docs/widgets/index.md"))
    print(f"Widget inventory OK ({len(widgets)} widgets).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
