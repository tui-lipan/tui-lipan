#!/usr/bin/env python3
"""Guard catalog-wide API, macro (`ui!`/`rsx!`), and `StyleSlot` parity.

Reads `crates/lipan-cli/src/widgets/api.json`,
`crates/tui-lipan-macro/src/rsx_expand.rs`, `src/core/ui_children.rs`, and
`docs/macros.md` to enforce five cross-catalog invariants with zero allowlists:

1. Every indexed `Element` widget and 1-arg `UiChildren` child companion is
   constructible in `rsx!`, and every `CONSTRUCTOR_KEYS` entry maps to a type
   whose `new(...)` takes at least one argument.
2. `WIDGET_OWNED_CONSTRAINTS` matches every `(widget, prop)` whose name and
   parameter type match an `Element` constraint (`Length` or `automation_id`),
   while incompatible types (such as `ContextMenu`'s `u16` widths) stay on
   `Element` in `rsx!`.
3. `KEY_OWNED_TYPES` matches every non-`Element` `CONSTRUCTOR_KEYS` companion
   that defines `.key(...)`.
4. `docs/macros.md` (`Constructor Keys` and `Children & Nesting`) matches
   `rsx_expand.rs` and `src/core/ui_children.rs`.
5. Every `StyleSlot`-backed state style across all indexed widgets exposes the
   full quadruplet (`<base>`, `extend_<base>`, `inherit_<base>`, `<base>_slot`).
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
API_JSON = ROOT / "crates/lipan-cli/src/widgets/api.json"
RSX_EXPAND = ROOT / "crates/tui-lipan-macro/src/rsx_expand.rs"
UI_CHILDREN = ROOT / "src/core/ui_children.rs"
MACROS_MD = ROOT / "docs/macros.md"

LENGTH_TYPES = {"Length", "impl Into<Length>"}
AUTOMATION_ID_TYPES = {"impl Into<Arc<str>>", "Arc<str>"}


def strip_comments(text: str) -> str:
    text = re.sub(r"//[^\n]*", "", text)
    return re.sub(r"/\*.*?\*/", "", text, flags=re.S)


def parse_const(source: str, name: str, pattern: str) -> list:
    match = re.search(rf"\bconst\s+{re.escape(name)}\s*:[^=]*=\s*&\[(.*?)\];", source, re.S)
    if not match:
        raise ValueError(f"missing `const {name}` in rsx_expand.rs")
    return re.findall(pattern, strip_comments(match.group(1)))


def new_arity(constructors: list[dict]) -> int | None:
    ctor = next((c for c in constructors if c.get("name") == "new"), None)
    if ctor is None:
        return None
    sig = ctor.get("signature", "")
    start = sig.find("(")
    if start == -1:
        return None
    depth = 0
    for i in range(start, len(sig)):
        depth += (sig[i] == "(") - (sig[i] == ")")
        if depth == 0:
            params = sig[start + 1 : i].strip()
            break
    else:
        return None
    if not params:
        return 0
    depth = commas = 0
    for i, ch in enumerate(params):
        if ch in "<([":
            depth += 1
        elif ch in ")]" or (ch == ">" and (i == 0 or params[i - 1] not in "-=")):
            depth -= 1
        elif ch == "," and depth == 0:
            commas += 1
    return commas + 1


def parse_ui_children(source: str) -> tuple[set[str], set[str]]:
    prod = strip_comments(source.split("#[cfg(test)]", 1)[0])
    parents, child_types = set(), set()
    for block in re.findall(r"convertible_children!\s*\{(.*?)\}", prod, re.S):
        for parent, child in re.findall(r"([A-Z]\w*)\s*=>\s*\w+\(([A-Z]\w*)\)", block):
            parents.add(parent)
            if child != "Element":
                child_types.add(child)
        parents.update(re.findall(r"(?m)^\s*([A-Z]\w*)\s*=>\s*\w+\s*,", block))
    for child, parent in re.findall(
        r"\bUiChildren<\s*([A-Z]\w*)(?:\s*,[^>]*)?>\s+for\s+([A-Z]\w*)", prod
    ):
        parents.add(parent)
        if child not in {"C", "Element"}:
            child_types.add(child)
    return parents, child_types


def parse_macros_md_tables(macros_md: str) -> tuple[dict[str, str], set[str]]:
    def section(heading: str) -> str:
        if heading not in macros_md:
            raise ValueError(f"missing `{heading}` section in docs/macros.md")
        body = macros_md.split(heading, 1)[1]
        end = re.search(r"(?m)^#{2,3}\s+", body)
        return body[: end.start()] if end else body

    ctor_keys = dict(
        re.findall(r"(?m)^\|\s*`([A-Z]\w*)`\s*\|\s*`(\w+)`\s*\|", section("### Constructor Keys"))
    )
    child_parents = {
        name
        for line in section("### Children & Nesting").splitlines()
        if line.startswith("|")
        for cell in [line.strip("|").split("|")[0].strip()]
        if cell and cell != "Parent" and set(cell) != {"-"}
        for name in re.findall(r"`([A-Z]\w*)`", cell)
    }
    return ctor_keys, child_parents


def matches_element_constraint_type(prop: dict) -> bool:
    params = prop.get("parameters", [])
    if len(params) != 1:
        return False
    expected = AUTOMATION_ID_TYPES if prop["name"] == "automation_id" else LENGTH_TYPES
    return params[0].get("type") in expected


def check_parity(
    api: dict,
    rsx_expand_src: str,
    ui_children_src: str,
    macros_md_src: str,
) -> list[str]:
    widgets: dict[str, dict] = api.get("widgets", {})
    companions: dict[str, dict] = api.get("types", {})
    errors: list[str] = []

    element_constraints = set(parse_const(rsx_expand_src, "ELEMENT_CONSTRAINTS", r'"([^"]+)"'))
    owned_list = parse_const(
        rsx_expand_src, "WIDGET_OWNED_CONSTRAINTS", r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)'
    )
    widget_owned = set(owned_list)
    key_owned = set(parse_const(rsx_expand_src, "KEY_OWNED_TYPES", r'"([^"]+)"'))
    default_constructed = set(
        parse_const(rsx_expand_src, "DEFAULT_CONSTRUCTED_WIDGETS", r'"([^"]+)"')
    )
    ctor_list = parse_const(
        rsx_expand_src, "CONSTRUCTOR_KEYS", r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)'
    )
    ctor_keys = dict(ctor_list)

    if len(ctor_list) != len(ctor_keys):
        errors.append("rsx_expand.rs: duplicate widget entries in CONSTRUCTOR_KEYS")
    if len(owned_list) != len(widget_owned):
        errors.append("rsx_expand.rs: duplicate entries in WIDGET_OWNED_CONSTRAINTS")

    ui_parents, ui_child_companions = parse_ui_children(ui_children_src)

    # 1. Indexed Element widgets and 1-arg UiChildren companions must be rsx!-constructible.
    for name, widget in sorted(widgets.items()):
        if not widget.get("element", True):
            continue
        arity = new_arity(widget.get("constructors", []))
        if arity is None:
            errors.append(f"rsx! constructor parity: `{name}` has no `new(...)` constructor")
        elif arity == 0 and (name in ctor_keys or name in default_constructed):
            errors.append(
                f"rsx! constructor parity: `{name}::new()` takes 0 args and must not be in "
                "CONSTRUCTOR_KEYS or DEFAULT_CONSTRUCTED_WIDGETS"
            )
        elif arity > 0 and name not in ctor_keys and name not in default_constructed:
            errors.append(
                f"rsx! constructor parity: `{name}::new(...)` takes {arity} arg(s) and cannot be "
                "constructed in `rsx!`"
            )

    for name, key in sorted(ctor_keys.items()):
        entry = widgets.get(name) or companions.get(name)
        if entry is None or not new_arity(entry.get("constructors", [])):
            errors.append(
                f"rsx! constructor parity: CONSTRUCTOR_KEYS entry `({name}, {key})` does not map "
                "to a >=1-arg `new(...)` in api.json"
            )

    for name in sorted(ui_child_companions):
        companion = companions.get(name)
        if companion and new_arity(companion.get("constructors", [])) == 1 and name not in ctor_keys:
            errors.append(
                f"rsx! constructor parity: `UiChildren` companion `{name}` takes 1 arg in `new(...)` "
                "but is missing from CONSTRUCTOR_KEYS"
            )

    # 2. Type-compatible widget-owned constraints must match WIDGET_OWNED_CONSTRAINTS.
    expected_owned = {
        (name, prop["name"])
        for name, widget in widgets.items()
        for prop in widget.get("properties", [])
        if prop["name"] in element_constraints and matches_element_constraint_type(prop)
    }
    for name, prop in sorted(expected_owned - widget_owned):
        errors.append(
            f"rsx! constraint parity: `{name}::{prop}` collides with `Element::{prop}`; "
            "add it to WIDGET_OWNED_CONSTRAINTS"
        )
    for name, prop in sorted(widget_owned - expected_owned):
        errors.append(
            f"rsx! constraint parity: WIDGET_OWNED_CONSTRAINTS entry `({name}, {prop})` is stale "
            "or incompatible with `Element`'s constraint type"
        )

    # 3. Non-Element CONSTRUCTOR_KEYS companions with `.key(...)` must match KEY_OWNED_TYPES.
    expected_key_owners = {
        name
        for name in ctor_keys
        if not (name in widgets and widgets[name].get("element", True))
        and any(b.get("name") == "key" for b in companions.get(name, {}).get("builders", []))
    }
    for name in sorted(expected_key_owners - key_owned):
        errors.append(
            f"rsx! key parity: companion `{name}` defines `.key(...)` but is missing from KEY_OWNED_TYPES"
        )
    for name in sorted(key_owned - expected_key_owners):
        errors.append(f"rsx! key parity: KEY_OWNED_TYPES entry `{name}` is stale")

    # 4. docs/macros.md tables match rsx_expand.rs and src/core/ui_children.rs.
    doc_ctor_keys, doc_child_parents = parse_macros_md_tables(macros_md_src)
    if doc_ctor_keys != ctor_keys:
        errors.append(
            "docs/macros.md Constructor Keys table is out of sync with rsx_expand.rs "
            f"(missing={sorted(set(ctor_keys) - set(doc_ctor_keys))}, "
            f"extra={sorted(set(doc_ctor_keys) - set(ctor_keys))}, "
            f"mismatched={sorted(k for k in set(ctor_keys) & set(doc_ctor_keys) if ctor_keys[k] != doc_ctor_keys[k])})"
        )
    if doc_child_parents != ui_parents:
        errors.append(
            "docs/macros.md Children & Nesting table is out of sync with src/core/ui_children.rs "
            f"(missing={sorted(ui_parents - doc_child_parents)}, "
            f"extra={sorted(doc_child_parents - ui_parents)})"
        )

    # 5. StyleSlot quadruplet completeness across all indexed widgets.
    for name, widget in sorted(widgets.items()):
        props = {p["name"]: p for p in widget.get("properties", [])}
        bases = set()
        for pname, prop in props.items():
            if pname.endswith("_style_slot"):
                bases.add(pname.removesuffix("_slot"))
            elif pname.startswith("extend_") and pname.endswith("_style"):
                bases.add(pname.removeprefix("extend_"))
            elif pname.startswith("inherit_") and pname.endswith("_style"):
                bases.add(pname.removeprefix("inherit_"))
            elif pname.endswith("_style") and (prop.get("default") or "").startswith("StyleSlot::"):
                bases.add(pname)
        for base in sorted(bases):
            for required in (base, f"extend_{base}", f"inherit_{base}", f"{base}_slot"):
                if required not in props:
                    errors.append(f"StyleSlot quadruplet parity: `{name}` is missing `{required}`")

    # 6. Generated `api["rsx"]` metadata matches `rsx_expand.rs` and `ui_children.rs`.
    rsx_meta = api.get("rsx")
    if rsx_meta is not None:
        if rsx_meta.get("constructor_keys") != ctor_keys:
            errors.append("api.json `rsx.constructor_keys` is out of sync with rsx_expand.rs")
        if set(rsx_meta.get("default_constructed", [])) != default_constructed:
            errors.append("api.json `rsx.default_constructed` is out of sync with rsx_expand.rs")
        if set(rsx_meta.get("element_constraints", [])) != element_constraints:
            errors.append("api.json `rsx.element_constraints` is out of sync with rsx_expand.rs")
        if set(rsx_meta.get("key_owned_types", [])) != key_owned:
            errors.append("api.json `rsx.key_owned_types` is out of sync with rsx_expand.rs")
        meta_owned = {
            (widget, prop)
            for widget, props in rsx_meta.get("widget_owned_constraints", {}).items()
            for prop in props
        }
        if meta_owned != widget_owned:
            errors.append("api.json `rsx.widget_owned_constraints` is out of sync with rsx_expand.rs")
        if set(rsx_meta.get("children", {}).keys()) != ui_parents:
            errors.append("api.json `rsx.children` is out of sync with src/core/ui_children.rs")

    return errors


def main() -> int:
    try:
        api = json.loads(API_JSON.read_text(encoding="utf-8"))
        rsx_src = RSX_EXPAND.read_text(encoding="utf-8")
        ui_src = UI_CHILDREN.read_text(encoding="utf-8")
        macros_src = MACROS_MD.read_text(encoding="utf-8")
        errors = check_parity(api, rsx_src, ui_src, macros_src)
    except (OSError, json.JSONDecodeError, ValueError) as exc:
        print(f"error: widget API parity check failed: {exc}", file=sys.stderr)
        return 1

    if errors:
        print("Widget API / macro / StyleSlot parity check failed:\n", file=sys.stderr)
        for item in errors:
            print(f"  - {item}", file=sys.stderr)
        return 1

    ctor_keys = parse_const(rsx_src, "CONSTRUCTOR_KEYS", r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)')
    owned = parse_const(rsx_src, "WIDGET_OWNED_CONSTRAINTS", r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)')
    print(
        f"Widget API parity OK ({len(api['widgets'])} indexed widgets, "
        f"{len(ctor_keys)} rsx! constructor keys, "
        f"{len(owned)} widget-owned constraints, 0 exceptions)."
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
