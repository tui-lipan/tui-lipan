#!/usr/bin/env python3
"""Generate the widget API data that `lipan widgets` and `lipan describe` embed.

The Rust source supplies builders, defaults, callback payloads and feature
gates. docs/widgets/index.md names the widgets, tests/widget-coverage.md links
each one to its guide and Cargo.toml lists example features. The CLI reads
descriptions from the guides it embeds, so prose is never copied here.
"""

from __future__ import annotations

import argparse
import json
import re
import runpy
import sys
import tomllib
from dataclasses import dataclass, field, replace
from functools import cached_property
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "crates/lipan-cli/src/widgets/api.json"
FIX_COMMAND = "python3 scripts/generate-widget-api.py --write"

_defaults = runpy.run_path(str(Path(__file__).with_name("generate-widget-defaults.py")))
find_matching = _defaults["find_matching"]
parse_initializer = _defaults["parse_fields"]
INDEX_ROW = runpy.run_path(str(Path(__file__).with_name("check-widget-coverage.py")))["INDEX_ROW"]
GUIDE_ROW = re.compile(r"^\| `(\w+)` \|.*\[\w+\]\(\.\./docs/([\w./-]+)#([\w-]+)\) \|$", re.M)

# Comments, strings and character literals can hold unbalanced brackets.
OPAQUE = re.compile(
    r'//[^\n]*|/\*.*?\*/|b?r(#*)".*?"\1|b?"(?:\\.|[^"\\])*"|b?\'(?:\\[^\n]+?|[^\\\'\n])\'', re.S
)
ATTRIBUTES = re.compile(r"\s*(?:#!?\[)")
ITEM = re.compile(
    r"\s*(?P<vis>pub(?:\s*\([^)]*\))?\s+)?"
    r"(?:(?:default|const|async|unsafe|extern)\s+(?!\{))*"
    r"(?P<kind>fn|struct|enum|trait|type|mod|use|impl|static|macro_rules!|const|union|extern)(?!\w)\s*(?:r#)?(?P<name>\w+)?"
)


def squash(text: str) -> str:
    """Join source onto one line, leaving string literals as written."""
    literals: list[str] = []

    def stash(match: re.Match) -> str:
        if match[0].startswith(("//", "/*")):
            return " "
        literals.append(match[0])
        return f"\0{len(literals) - 1}\0"

    text = " ".join(OPAQUE.sub(stash, text).split())
    text = re.sub(r"([(\[<]) | ([)\]>](?!=))", lambda m: m[1] or m[2], text)
    text = re.sub(r",([)\]>]| })", r"\1", text)
    return re.sub(r"\0(\d+)\0", lambda m: literals[int(m[1])], text)


def app_names(text: str) -> str:
    """Drop crate-private module paths, which apps cannot name, from type paths."""
    return re.sub(r"(?<![\w:])(?:crate|super)::(?:[a-z_]\w*::)*(?=[A-Z])", "", text)


def split_commas(text: str) -> list[str]:
    parts, depth, start = [], 0, 0
    for i, char in enumerate(text):
        if char in "([{<":
            depth += 1
        elif char in ")]}" or char == ">" and text[i - 1] not in "-=":
            depth -= 1
        elif char == "," and depth == 0:
            parts.append(text[start:i])
            start = i + 1
    return [part.strip() for part in [*parts, text[start:]] if part.strip()]


@dataclass
class Item:
    kind: str
    name: str
    public: bool
    head: str
    body: str
    docs: str
    cfgs: tuple[str, ...]
    attrs: str
    module: Module

    @cached_property
    def members(self) -> list[Item]:
        return list(scan(self.body, self.module))


@dataclass
class Module:
    path: tuple[str, ...]
    file: Path
    cfgs: tuple[str, ...] = ()
    items: dict[str, Item] = field(default_factory=dict)
    impls: list[Item] = field(default_factory=list)
    uses: dict[str, tuple[tuple[str, ...], bool, tuple[str, ...]]] = field(default_factory=dict)
    globs: list[tuple[str, ...]] = field(default_factory=list)


def scan(source: str, module: Module):
    """Yield the items at the top level of a module, impl or trait body."""
    masked = OPAQUE.sub(lambda m: re.sub(r"[^\n]", " ", m[0]), source)

    def close(start: int) -> int:
        depth = 0
        for i in range(start, len(masked)):
            depth += (masked[i] in "([{") - (masked[i] in ")]}")
            if depth == 0:
                return i
        raise ValueError(f"{module.file}: unbalanced item")

    pos = 0
    while masked[pos:].strip():
        start = pos
        while attribute := ATTRIBUTES.match(masked, pos):
            pos = close(attribute.end() - 1) + 1
        match = ITEM.match(masked, pos)
        if not match:
            # A macro call. Skip to its end.
            call = re.compile(r"\s*[\w:]+!\s*\w*\s*").match(masked, pos)
            if not call:
                raise ValueError(f"{module.file}: cannot read {source[pos:pos + 80].strip()!r}")
            pos = close(call.end()) + 1
            pos += len(re.match(r"\s*;?", masked[pos:])[0])
            continue
        kind = match["kind"]
        i, body = match.end("kind"), ""
        until_semicolon = kind in {"use", "type", "static", "const"}
        while masked[i] != ";":
            if masked[i] in "([{":
                end = close(i)
                if masked[i] == "{" and not until_semicolon:
                    body = source[i + 1 : end]
                    break
                i = end
            i += 1
        head_end = i
        pos = end + 1 if body or masked[i] == "{" else i + 1
        before = source[start : match.start("kind")]
        attrs = squash(" ".join(re.findall(r"(?ms)^\s*(#\[.*?\])\s*$", before)))
        yield Item(
            kind,
            match["name"] or "",
            (match["vis"] or "").strip() == "pub",
            squash(source[match.start("kind") : head_end]),
            body,
            "\n".join(re.findall(r"(?m)^\s*/// ?(.*)$", before)),
            tuple(re.findall(r"#\[cfg\((.*?)\)\](?= #\[|$)", attrs)),
            attrs,
            module,
        )


def expand_macros(source: str) -> str:
    """Expand the two local macros that widgets use to declare builders."""
    for macro in re.finditer(r"(?m)^macro_rules! (\w+) \{\s*\(\$(\w+):ident\) => ", source):
        end = find_matching(source, macro.end())
        body = source[macro.end() + 1 : end]
        source += "".join(
            body.replace(f"${macro[2]}", name)
            for name in re.findall(rf"(?m)^{macro[1]}!\((\w+)\);", source)
        )
    call = re.search(r"(?m)^    forward_tooltip_config! \{", source)
    if call:
        end = find_matching(source, call.end() - 1)
        methods = re.sub(
            r"(?m)^(\s*)(\w+)\((\w+): (.*)\);$",
            r"\1pub fn \2(mut self, \3: \4) -> Self { self.config = self.config.\2(\3); self }",
            source[call.end() : end],
        )
        source = source[: call.start()] + methods + source[end + 1 :]
    return source


def use_paths(tree: str, prefix: tuple[str, ...] = ()):
    head, brace, rest = tree.partition("{")
    parts = tuple(p for p in head.strip().split("::") if p)
    if brace:
        for branch in split_commas(rest.rsplit("}", 1)[0]):
            yield from use_paths(branch, prefix + parts)
        return
    last, _, alias = parts[-1].partition(" as ")
    path = prefix + parts[:-1] + (() if last == "self" else (last,))
    yield alias or path[-1], path


class Crate:
    def __init__(self, root: Path):
        self.root = root
        self.modules: dict[tuple[str, ...], Module] = {}
        self.load(Module((), root / "src/lib.rs"), root / "src")
        self.impls: dict[int, list[Item]] = {}
        self.elements: dict[int, Item] = {}
        for module in self.modules.values():
            for block in module.impls:
                self.attach(module, block)

    def load(self, module: Module, directory: Path, source: str | None = None):
        self.modules[module.path] = module
        if source is None:
            source = expand_macros(module.file.read_text(encoding="utf-8"))
        for item in scan(source, module):
            if any(re.search(r"\btest\b(?!\))|^test$", cfg) and "not(" not in cfg for cfg in item.cfgs):
                continue
            if item.kind == "mod":
                module.items.setdefault(item.name, item)
                child = Module(module.path + (item.name,), module.file, module.cfgs + item.cfgs)
                if item.body:
                    self.load(child, directory / item.name, item.body)
                    continue
                custom = re.search(r'#\[path = "([^"]+)"\]', item.attrs)
                files = (
                    [module.file.parent / custom[1]]
                    if custom
                    else [directory / f"{item.name}.rs", directory / item.name / "mod.rs"]
                )
                child.file = next((path for path in files if path.is_file()), None)
                if not child.file:
                    raise ValueError(f"{module.file}: no file for mod {item.name}")
                self.load(child, child.file.parent if custom else directory / item.name)
            elif item.kind == "use":
                for name, path in use_paths(item.head.removeprefix("use ")):
                    if name == "*":
                        module.globs.append(path[:-1])
                    elif name not in module.uses:
                        module.uses[name] = (path, item.public, item.cfgs)
            elif item.kind == "impl":
                module.impls.append(item)
            elif item.name:
                module.items.setdefault(item.name, item)

    def attach(self, module: Module, block: Item):
        _, head = split_generics(block.head.removeprefix("impl").strip())
        head = head.split(" where ")[0]
        converted = re.fullmatch(r"From<([\w:]+)(?:<.*>)?> for (?:\w+::)*Element", head)
        if converted:
            if target := self.resolve(module, converted[1]):
                self.elements[id(target[0])] = block
        elif " for " not in head or head.startswith("Default for "):
            name = re.match(r"[\w:]+", head.removeprefix("Default for "))[0]
            if target := self.resolve(module, name):
                self.impls.setdefault(id(target[0]), []).append(block)

    def resolve(self, module: Module, name: str, seen=frozenset()):
        """Find the item a path names, plus the cfgs on the way to it."""
        first, *rest = name.split("::")
        key = (module.path, name)
        if key in seen:
            return None
        seen = seen | {key}
        if first in {"crate", "self", "super"}:
            base = {"crate": (), "self": module.path, "super": module.path[:-1]}[first]
            return self.resolve(self.modules[base], "::".join(rest), seen) if rest else None
        if rest:
            child = self.modules.get(module.path + (first,))
            if not child and first in module.uses:
                path = "::".join((*module.uses[first][0], *rest))
                return self.resolve(module, path, seen)
            return self.resolve(child, "::".join(rest), seen) if child else None
        if first in module.items:
            item = module.items[first]
            return item, module.cfgs + item.cfgs
        if first in module.uses:
            path, _, cfgs = module.uses[first]
            found = self.resolve(module, "::".join(path), seen)
            return found and (found[0], found[1] + cfgs)
        for path in module.globs:
            if found := self.resolve(module, "::".join((*path, first)), seen):
                return found
        return None


def close_angle(text: str) -> int:
    depth = 0
    for i, char in enumerate(text):
        depth += (char == "<") - (char == ">" and text[i - 1] not in "-=")
        if depth == 0:
            return i
    raise ValueError(f"unbalanced generics in {text!r}")


def split_generics(text: str) -> tuple[str, str]:
    """Split leading `<...>` parameters from the rest of a declaration."""
    if not text.startswith("<"):
        return "", text
    end = close_angle(text)
    return text[1:end], text[end + 1 :].strip()


def generic_bounds(generics: str, where: str) -> dict[str, str]:
    """Map each generic parameter to its bounds, inline or in a where clause."""
    bounds: dict[str, str] = {}
    for bound in [*split_commas(generics), *split_commas(where)]:
        name, _, limit = (part.strip() for part in bound.partition(":"))
        if re.fullmatch(r"\w+", name):
            bounds[name] = " + ".join(filter(None, (bounds.get(name), limit)))
    return bounds


def gates(cfgs) -> dict:
    """Report plain feature requirements, and the full condition when there is more to it."""
    terms = dict.fromkeys(
        term
        for cfg in cfgs
        for term in (split_commas(cfg[4:-1]) if cfg.startswith("all(") else [cfg])
    )
    names = {m[1] for term in terms if (m := re.fullmatch(r'feature = "([\w-]+)"', term))}
    result = {}
    if names:
        result["features"] = sorted(names)
    if len(names) < len(terms):
        result["cfg"] = ", ".join(terms) if len(terms) == 1 else f"all({', '.join(terms)})"
    return result


@dataclass
class Method:
    name: str
    signature: str
    receiver: str
    params: list[tuple[str, str]]
    returns: str
    item: Item

    @classmethod
    def parse(cls, item: Item):
        head = app_names(item.head)
        generics, after = split_generics(head[len("fn ") + len(item.name) :])
        end = find_matching(after, 0)
        params, tail = split_commas(after[1:end]), after[end + 1 :].strip()
        tail, _, where = tail.partition("where ")
        declared = {name.partition(":")[0].strip() for name in split_commas(generics)}
        # A method's where clause can also constrain the type's own parameters.
        bounds = {
            name: limit
            for name, limit in generic_bounds(generics, where).items()
            if name in declared and limit
        }

        def inline(text: str) -> str:
            # Bounds may name each other, but Rust rejects cycles between them here.
            for _ in bounds:
                text = re.sub(
                    r"(?<![\w:'])(\w+)\b(?! =)",
                    lambda m: f"impl {bounds[m[1]]}" if m[1] in bounds else m[1],
                    text,
                )
            return text

        receiver = ""
        if params and re.fullmatch(r"(&(?:'\w+ )?)?(mut )?self(: .*)?", params[0]):
            receiver = params.pop(0)
        pairs = [tuple(part.strip() for part in p.split(":", 1)) for p in params]
        return cls(
            item.name,
            head,
            receiver,
            [(name.removeprefix("mut "), inline(kind)) for name, kind in pairs],
            tail.removeprefix("->").strip(),
            item,
        )


PRIMITIVES = {"bool": "false", "String": "String::new()", "f32": "0.0", "f64": "0.0"} | {
    f"{sign}{size}": "0" for sign in "ui" for size in ("8", "16", "32", "64", "size")
}


class Api:
    def __init__(self, crate: Crate):
        self.crate = crate
        self.root_module = crate.modules[()]
        self.initial: dict[tuple[int, str], dict[str, str]] = {}

        # Prefer the crate root. The rest of the public API lives in modules such as style.
        self.exports = [self.root_module] + sorted(
            (
                module
                for path, module in crate.modules.items()
                if path and path != ("prelude",) and self.is_public_module(path)
            ),
            key=lambda module: (len(module.path), module.path),
        )
        self.found: dict[str, tuple | None] = {}

    def is_public_module(self, path: tuple[str, ...]) -> bool:
        return all(
            (item := self.crate.modules[path[:i]].items.get(path[i])) and item.public
            for i in range(len(path))
        )

    def public(self, name: str):
        """Find an exported item, the cfgs on the way to it and its import path."""
        if name not in self.found:
            self.found[name] = next(filter(None, (self.export(m, name) for m in self.exports)), None)
        return self.found[name]

    def export(self, module: Module, name: str):
        use = module.uses.get(name)
        if not (use and use[1] or name in module.items and module.items[name].public):
            return None
        found = self.crate.resolve(module, name)
        if not found or not found[0].public:
            return None
        return *found, "::".join(("tui_lipan", *module.path, name))

    def methods(self, item: Item):
        for block in self.crate.impls.get(id(item), ()):
            if " for " in block.head:
                continue
            for member in block.members:
                if member.kind == "fn" and member.public and "doc(hidden)" not in member.attrs:
                    cfgs = (*block.module.cfgs, *block.cfgs, *member.cfgs)
                    head = self.expand_aliases(block.module, member.head)
                    yield Method.parse(replace(member, cfgs=cfgs, head=head))

    def expand_aliases(self, module: Module, text: str, public: bool = False) -> str:
        """Replace type aliases that apps cannot import, or all of them, by their definition."""

        def expand(match: re.Match) -> str:
            found = self.crate.resolve(module, match[1])
            if not found or found[0].kind != "type":
                return match[0]
            exported = self.public(found[0].name)
            if exported and exported[0] is found[0] and not public:
                return match[0]
            head, _, definition = found[0].head.partition(" = ")
            names, _ = split_generics(head.removeprefix(f"type {found[0].name}"))
            given = split_commas(match[2][1:-1]) if match[2] else []
            for name, value in zip(split_commas(names), given):
                definition = re.sub(rf"\b{name}\b", value, definition)
            return self.expand_aliases(found[0].module, definition, public)

        return re.sub(r"(?<![\w:])((?:\w+::)*[A-Z]\w*)(<\w+>)?", expand, text)

    # Defaults ------------------------------------------------------------

    def initial_fields(self, item: Item, function: str = "new", depth: int = 0) -> dict[str, str]:
        """Read the field values a constructor or Default impl starts with."""
        key = (id(item), function)
        if key not in self.initial:
            self.initial[key] = self.read_initial_fields(item, function, depth)
        return self.initial[key]

    def read_initial_fields(self, item: Item, function: str, depth: int) -> dict[str, str]:
        if depth > 6 or item.kind != "struct":
            return {}
        bodies = {}
        for block in self.crate.impls.get(id(item), ()):
            for member in block.members:
                if member.kind == "fn":
                    bodies.setdefault(member.name, member)
        chosen = bodies.get(function)
        if chosen is None:
            if function != "default":
                return self.initial_fields(item, "default", depth + 1)
            if "Default" in " ".join(re.findall(r"derive\((.*?)\)", item.attrs)):
                return {
                    name: self.type_default(kind)
                    for _, name, kind, _, _ in struct_fields(item, private=True)
                }
            return {}
        body = squash(chosen.body)
        literal = re.search(rf"(?:^|[^\w:>] ?|return )(?:Self|{item.name}) \{{", body)
        if literal:
            start = body.index("{", literal.start())
            values = self.literal_fields(body[start:])
            base = values.pop("..", "")
            delegate = re.fullmatch(r"\.\.(?:Self|Default)::(\w+)\(.*\)", base)
            if delegate:
                values = self.initial_fields(item, delegate[1], depth + 1) | values
            return values
        delegate = re.fullmatch(r"(?:Self|Default)::(\w+)\((.*)\)", body)
        if delegate:
            return self.initial_fields(item, delegate[1], depth + 1)
        if function != "new":
            return {}
        if values := self.initial_fields(item, "default", depth + 1):
            return values
        # `Divider::new` picks a constructor. Report what all of them agree on.
        variants = [
            self.initial_fields(item, choice, depth + 1)
            for choice in set(re.findall(r"\bSelf::(\w+)\(\)", body))
        ]
        return dict(set.intersection(*(set(v.items()) for v in variants))) if variants else {}

    @staticmethod
    def literal_fields(literal: str) -> dict[str, str]:
        """Parse `{ field: value, .. }`, keeping a shorthand argument as its name."""
        fields = parse_initializer(literal[1 : find_matching(literal, 0)])
        return {k: k if v.endswith("(shorthand local/argument)") else v for k, v in fields}

    def type_default(self, kind: str) -> str | None:
        if kind in PRIMITIVES:
            return PRIMITIVES[kind]
        if kind.startswith("Option<"):
            return "None"
        if kind.startswith("Vec<"):
            return "Vec::new()"
        return f"{re.match(r'[\w:]+', kind)[0]}::default()" if re.match(r"[A-Z]", kind) else None

    @staticmethod
    def is_constant(value: str) -> bool:
        """Reject initializers that read an argument or local variable."""
        code = OPAQUE.sub("", value)
        code = re.sub(r"\|[^|]*\|.*", "", code)
        names = re.findall(r"(?<![\w.:])([a-z_]\w*)\b(?!\s*(?:::|!|\(|:))", code)
        return set(names) <= {"true", "false"}

    def initial_value(self, item: Item, path: list[str]) -> str | None:
        value = self.initial_fields(item).get(path[0])
        kinds = {name: kind for _, name, kind, _, _ in struct_fields(item, private=True)}
        return self.value_at(item, value, path[1:], kinds.get(path[0], ""))

    def value_at(self, item: Item, value: str | None, path: list[str], kind: str) -> str | None:
        """Follow a field path into a nested struct literal or its constructor."""
        if value is None:
            return None
        if not path:
            return self.public_value(item, value) if self.is_constant(value) else None
        literal = re.match(r"([\w:]+) \{", value)
        call = re.fullmatch(r"([\w:]+)::(?:default|new)\(\)", value)
        name = literal[1] if literal else call[1] if call else ""
        found = self.crate.resolve(item.module, kind if name == "Default" else name) if name else None
        if not found:
            return None
        if literal:
            fields = self.literal_fields(value[literal.end() - 1 :])
            if path[0] in fields:
                nested = {n: k for _, n, k, _, _ in struct_fields(found[0], private=True)}
                return self.value_at(item, fields[path[0]], path[1:], nested.get(path[0], ""))
            if not fields.get("..", "").endswith("::default()"):
                return None
        return self.initial_value(found[0], path)

    def field_type(self, item: Item, path: list[str]) -> Item | None:
        for name in path:
            kinds = {n: kind for _, n, kind, _, _ in struct_fields(item, private=True)}
            found = self.crate.resolve(item.module, re.match(r"[\w:]*", kinds.get(name, ""))[0] or "-")
            if not found:
                return None
            item = found[0]
        return item

    def public_value(self, item: Item, value: str) -> str | None:
        """Spell a default with names an app can use, or leave it unknown."""
        if value.startswith("Box::new(") and value.endswith(")"):
            value = value[len("Box::new(") : -1]
        code = OPAQUE.sub("", value)
        private = ("Rc::new(", "Arc::new(", "Cell::", "RefCell::", "Default::", "<_>::")
        # A bare lowercase call is a private helper.
        if value.startswith(private) or "Self::" in code or re.search(r"(?<![\w.:!])[a-z_]\w*\(", code):
            return None
        for path in set(re.findall(r"(?<![\w:])((?:[a-z_]\w*::)*[A-Z]\w*)", code)):
            name = path.rsplit("::", 1)[-1]
            found, exported = self.crate.resolve(item.module, path), self.public(name)
            if found and exported and exported[0] is found[0]:
                spelled = name
            elif found and found[0].kind == "const":
                spelled = self.public_value(found[0], found[0].head.split(" = ", 1)[1])
            elif found or "::" in path and not re.match(r"(?:std|[fiu]\d+|[iu]size)::", path):
                return None
            else:
                continue
            if spelled is None:
                return None
            value = re.sub(rf"(?<![\w:]){path}\b", lambda _: spelled, value)
        return value

    def builder_default(self, item: Item, method: Method) -> str | None:
        if len(method.params) != 1:
            return None
        parameter, body = method.params[0][0], squash(method.item.body)
        forward = re.fullmatch(
            rf"self((?:\.\w+)+) = self\1\.(\w+)\({parameter}(?:\.into\(\))?\); self", body
        )
        if forward:
            inner = self.field_type(item, forward[1][1:].split("."))
            for target in self.methods(inner) if inner else ():
                # A wrapper may start with other values than its inner type does.
                if target.name == forward[2] and self.starts_fresh(item, forward[1][1:]):
                    return self.builder_default(inner, target)
            return None
        writes = []
        for write in re.finditer(r"\bself((?:\.\w+)+) = ([^;]*);", body):
            writes.append((write[1][1:].split("."), write[2]))
        # Skip setters that compute the stored value, so that `full_width(bool)`
        # does not report the `Length` it chooses between.
        wrapped = rf"(?:(?:Some|(?:Rc|Arc|Box)::new|StyleSlot::\w+)\()*{parameter}"
        stored = re.compile(wrapped + r"(?:\.into\(\))?\)*")
        converted = re.compile(wrapped + r"(?:\)*|\.(?!then|is_).*)")
        exact = [
            path for path, value in writes if path[-1] == method.name and converted.fullmatch(value)
        ] or [path for path, value in writes if stored.fullmatch(value)]
        if len(exact) != 1:
            return None
        return self.initial_value(item, exact[0])

    def starts_fresh(self, item: Item, name: str) -> bool:
        value = self.initial_fields(item).get(name) or ""
        return bool(re.fullmatch(r"[\w:]+::(default|new)\(\)", value))

    # Output --------------------------------------------------------------

    def describe_method(self, method: Method) -> dict:
        entry = {
            "name": method.name,
            "signature": f"pub {method.signature}",
            "description": summary(method.item.docs),
        }
        if "deprecated" in method.item.attrs:
            entry["deprecated"] = True
        return entry | gates(method.item.cfgs)

    def describe_builder(self, item: Item, method: Method) -> tuple[bool, dict]:
        entry = self.describe_method(method)
        del entry["signature"]
        entry["parameters"] = [{"name": name, "type": kind} for name, kind in method.params]
        default = self.builder_default(item, method)
        if default is not None:
            entry["default"] = default
        kinds = " ".join(kind for _, kind in method.params)
        payload = None
        if handler := re.search(r"\bCallback<", kinds):
            generic = kinds[handler.end() - 1 :]
            payload = {"payload": generic[1 : close_angle(generic)]}
        elif "KeyHandler" in kinds:
            payload = {"payload": "KeyEvent", "returns": "bool"}
        else:
            kinds = app_names(self.expand_aliases(self.root_module, kinds, public=True))
            # `FnOnce` arguments run during the call, as when nesting diagram fragments.
            if function := re.search(r"\b(?:Fn(?:Mut)?|fn)\(", kinds):
                end = find_matching(kinds, function.end() - 1)
                payload = {"payload": kinds[function.end() : end] or "()"}
                if returns := re.match(r" -> ([^+]+)", kinds[end + 1 :]):
                    payload["returns"] = balanced(returns[1].strip())
        return bool(payload), entry | (payload or {})

    def split_methods(self, item: Item):
        groups = {"constructors": [], "properties": [], "callbacks": [], "methods": []}
        for method in self.methods(item):
            chains = re.fullmatch(r"Self|" + item.name + r"(<.*>)?", method.returns)
            if not method.receiver:
                makes = re.search(rf"\b(Self|{item.name})\b", method.returns)
                groups["constructors" if makes else "methods"].append(self.describe_method(method))
            elif chains and not method.receiver.startswith("&"):
                callback, entry = self.describe_builder(item, method)
                groups["callbacks" if callback else "properties"].append(entry)
            else:
                groups["methods"].append(self.describe_method(method))
        return groups

    def widget(self, name: str) -> dict:
        found = self.export(self.root_module, name)
        if not found:
            raise SystemExit(f"error: indexed widget {name} is not exported from the crate root")
        item, cfgs, _ = found
        own_gates = gates(cfgs)
        groups = self.split_methods(item)
        for entries in groups.values():
            for entry in entries:
                strip_inherited(entry, own_gates)
        generics, element = "", self.crate.elements.get(id(item))
        if "<" in item.head:
            # Converting into an element asks for the most, such as `T: 'static`.
            generics, rest = split_generics(element.head.removeprefix("impl"))
            bounds = generic_bounds(generics, rest.partition(" where ")[2])
            generics = ", ".join(f"{k}: {v}" if v else k for k, v in bounds.items())
        return {
            "source": item.module.file.relative_to(self.crate.root).as_posix(),
            "element": element is not None,
            **({"type": f"{name}<{generics}>"} if generics else {}),
            **own_gates,
            **groups,
        }

    def type_names(self, value, own: str) -> list[str]:
        """List the crate types an API entry mentions."""
        if isinstance(value, dict):
            found = [
                name
                for key, part in value.items()
                if key not in {"description", "name", "source", "kind", "default", "examples", "import"}
                for name in self.type_names(part, own)
            ]
        elif isinstance(value, list):
            found = [name for part in value for name in self.type_names(part, own)]
        elif isinstance(value, str):
            found = re.findall(r"(?<!\w)[A-Z]\w+", value)
        else:
            return []
        return [
            name
            for name in dict.fromkeys(found)
            if name != own and (target := self.public(name)) and target[0].kind != "fn"
        ]

    def companion(self, name: str) -> dict:
        item, cfgs, path = self.public(name)
        entry = {
            "import": path,
            "kind": {"type": "alias"}.get(item.kind, item.kind),
            "source": item.module.file.relative_to(self.crate.root).as_posix(),
            "description": summary(item.docs),
            **gates(cfgs),
        }
        own_gates = gates(cfgs)

        def show(kind: str) -> str:
            return app_names(self.expand_aliases(item.module, kind))

        if item.kind == "struct":
            entry["fields"] = [
                {"name": field_name, "type": show(kind), "description": summary(docs)} | gates(field_cfgs)
                for public, field_name, kind, docs, field_cfgs in struct_fields(item)
                if public
            ]
        elif item.kind == "enum":
            entry["variants"] = enum_variants(item)
            for variant in entry["variants"]:
                if "data" in variant:
                    variant["data"] = show(variant["data"])
        elif item.kind == "type":
            entry["definition"] = app_names(item.head.split("=", 1)[1].strip())
        if item.kind in {"struct", "enum"}:
            groups = self.split_methods(item)
            entry["constructors"] = groups["constructors"]
            # General types such as Style and Element have guides of their own.
            if item.module.path[:1] == ("widgets",):
                entry["builders"] = [
                    {
                        key: value
                        for key, value in builder.items()
                        if key in {"name", "parameters", "description", "deprecated", "features", "cfg"}
                    }
                    for builder in groups["properties"] + groups["callbacks"]
                ]
        for entries in entry.values():
            for part in entries if isinstance(entries, list) else ():
                if isinstance(part, dict):
                    strip_inherited(part, own_gates)
        return {key: value for key, value in entry.items() if value != []}


def strip_inherited(entry: dict, inherited: dict) -> None:
    """Keep only the gates a member adds to those of its type."""
    if "features" in entry:
        entry["features"] = [f for f in entry["features"] if f not in inherited.get("features", ())]
        if not entry["features"]:
            del entry["features"]
    if entry.get("cfg") == inherited.get("cfg"):
        entry.pop("cfg", None)


def balanced(text: str) -> str:
    """Cut a type at the bracket that closes something opened before it."""
    depth = 0
    for i, char in enumerate(text):
        if char in "(<[":
            depth += 1
        elif char in ")]" or char == ">" and text[i - 1] not in "-=":
            depth -= 1
            if depth < 0:
                return text[:i].rstrip()
    return text


def summary(docs: str) -> str:
    """Take the first paragraph and drop rustdoc link targets."""
    text = " ".join(docs.strip().split("\n\n")[0].split())
    text = re.sub(r"\[([^\]]+)\]\((?!https?:)[^)]*\)", r"\1", text)
    return re.sub(r"\[(`[^`\]]+`)\](?:\[[^\]]*\])?", r"\1", text)


def members(item: Item):
    """Split a struct or enum body into documented members."""
    source = item.body
    masked = OPAQUE.sub(lambda m: re.sub(r"[^\n]", " ", m[0]), source)
    start = depth = 0
    for i, char in enumerate(masked + ","):
        if char in "([{<":
            depth += 1
        elif char in ")]}" or char == ">" and masked[i - 1] not in "-=":
            depth -= 1
        elif char == "," and depth == 0:
            part, code = source[start:i], squash(source[start:i])
            start = i + 1
            cfgs, hidden = [], False
            while code.startswith("#["):
                end = find_matching(code, 1)
                hidden |= code[: end + 1] == "#[doc(hidden)]"
                if code.startswith("#[cfg("):
                    cfgs.append(code[6 : end - 1])
                code = code[end + 1 :].strip()
            if code and not hidden:
                docs = "\n".join(re.findall(r"(?m)^\s*/// ?(.*)$", part))
                yield code, docs, cfgs


def struct_fields(item: Item, private: bool = False):
    for code, docs, cfgs in members(item):
        match = re.fullmatch(r"(pub(?:\([^)]*\))? )?(\w+): (.*)", code)
        if match and (private or match[1] == "pub "):
            yield match[1] == "pub ", match[2], match[3], docs, cfgs


def enum_variants(item: Item) -> list[dict]:
    result = []
    for code, docs, cfgs in members(item):
        match = re.match(r"(\w+)(.*)", code)
        entry = {"name": match[1], "description": summary(docs)} | gates(cfgs)
        if match[2].strip() and not match[2].strip().startswith("="):
            entry["data"] = match[2].strip()
        result.append(entry)
    return result


def guides(root: Path) -> dict[str, tuple[str, str]]:
    text = (root / "tests/widget-coverage.md").read_text(encoding="utf-8")
    return {widget: (path, anchor) for widget, path, anchor in GUIDE_ROW.findall(text)}


def examples(root: Path) -> list[tuple[str, str, list[str], str]]:
    manifest = tomllib.loads((root / "Cargo.toml").read_text(encoding="utf-8"))
    required = {e["name"]: e.get("required-features", []) for e in manifest["example"]}
    found = []
    folder = root / "examples"
    for path in sorted([*folder.glob("*.rs"), *folder.glob("*/main.rs")]):
        name = path.stem if path.parent == folder else path.parent.name
        text = path.read_text(encoding="utf-8")
        text = OPAQUE.sub("", text)
        found.append((name, path.relative_to(root).as_posix(), required.get(name, []), text))
    return found


def examples_for(widget: str, sources) -> list[dict]:
    """Prefer examples named after the widget, then those using it most."""
    stem = re.sub(r"(?<=[a-z])(?=[A-Z])", "_", widget).lower()
    ranked = []
    for name, path, features, text in sources:
        uses = len(re.findall(rf"\b{widget}\s*(?:::|\{{|\()", text))
        if uses:
            rank = 0 if stem in name else 2 if re.search("repro|stress", name) else 1
            ranked.append((rank, -uses, name, path, features))
    return [
        {"name": name, "path": path} | ({"features": features} if features else {})
        for _, _, name, path, features in sorted(ranked)[:4]
    ]


def rsx_metadata(root: Path, element_source: str) -> dict:
    """Extract `rsx!` constructor keys, constraints and child rules from macro/trait source."""
    rsx_src = OPAQUE.sub(
        lambda m: "" if m[0].startswith(("//", "/*")) else m[0],
        (root / "crates/tui-lipan-macro/src/rsx_expand.rs").read_text(encoding="utf-8"),
    )

    def parse_const(name: str, pattern: str) -> list:
        match = re.search(rf"\bconst\s+{re.escape(name)}\s*:[^=]*=\s*&\[(.*?)\];", rsx_src, re.S)
        if not match:
            raise ValueError(f"missing `const {name}` in rsx_expand.rs")
        return re.findall(pattern, match.group(1))

    constructor_keys = dict(
        sorted(parse_const("CONSTRUCTOR_KEYS", r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)'))
    )
    default_constructed = sorted(parse_const("DEFAULT_CONSTRUCTED_WIDGETS", r'"([^"]+)"'))
    element_constraints = sorted(parse_const("ELEMENT_CONSTRAINTS", r'"([^"]+)"'))
    key_owned_types = sorted(parse_const("KEY_OWNED_TYPES", r'"([^"]+)"'))

    owned_map: dict[str, list[str]] = {}
    for widget, prop in parse_const(
        "WIDGET_OWNED_CONSTRAINTS", r'\(\s*"([^"]+)"\s*,\s*"([^"]+)"\s*\)'
    ):
        owned_map.setdefault(widget, []).append(prop)
    widget_owned_constraints = {k: sorted(v) for k, v in sorted(owned_map.items())}

    no_key_match = re.search(
        r'matches!\(\s*ty\s*,\s*([^)]+)\)\s*\{[^}]*key:` is not supported', rsx_src, re.S
    )
    if not no_key_match:
        raise ValueError("missing unsupported `key:` check in rsx_expand.rs")
    no_key_types = sorted(re.findall(r'"([^"]+)"', no_key_match.group(1)))

    terminal_map: dict[str, list[str]] = {}
    for prop, widgets in re.findall(
        r'name_str\s*==\s*"([^"]+)"\s*&&\s*matches!\(\s*ty\.as_str\(\)\s*,\s*([^)]+)\)',
        rsx_src,
        re.S,
    ):
        for widget in re.findall(r'"([^"]+)"', widgets):
            terminal_map.setdefault(widget, []).append(prop)
    terminal_builders = {k: sorted(v) for k, v in sorted(terminal_map.items())}

    ui_src = (root / "src/core/ui_children.rs").read_text(encoding="utf-8")
    ui_prod = OPAQUE.sub(
        lambda m: "" if m[0].startswith(("//", "/*")) else m[0],
        ui_src.split("#[cfg(test)]", 1)[0],
    )
    children: dict[str, dict] = {}
    for block in re.findall(r"convertible_children!\s*\{(.*?)\}", ui_prod, re.S):
        for parent, child in re.findall(r"([A-Z]\w*)\s*=>\s*\w+\(([A-Z]\w*)\)", block):
            children[parent] = {"child": child, "multiple": True}
        for parent in re.findall(r"(?m)^\s*([A-Z]\w*)\s*=>\s*\w+\s*,", block):
            children[parent] = {"child": "Element", "multiple": False}
    for child, extra, parent in re.findall(
        r"\bUiChildren<\s*([A-Z]\w*)(\s*,[^>]*)?>\s+for\s+([A-Z]\w*)", ui_prod
    ):
        children[parent] = {
            "child": "Element" if child == "C" else child,
            "multiple": bool(extra),
        }

    return {
        "constructor_keys": constructor_keys,
        "default_constructed": default_constructed,
        "element_constraints": element_constraints,
        "element_source": element_source,
        "widget_owned_constraints": widget_owned_constraints,
        "key_owned_types": key_owned_types,
        "no_key_types": no_key_types,
        "terminal_builders": terminal_builders,
        "children": dict(sorted(children.items())),
    }


def build(root: Path) -> dict:
    crate = Crate(root)
    api = Api(crate)
    index = INDEX_ROW.findall((root / "docs/widgets/index.md").read_text(encoding="utf-8"))
    linked, sources = guides(root), examples(root)
    widgets, types, pending = {}, {}, []
    for name in index:
        entry = api.widget(name)
        entry["guide"] = "#".join(linked[name])
        entry["examples"] = examples_for(name, sources)
        entry["types"] = [t for t in api.type_names(entry, name) if t not in index]
        pending += entry["types"]
        widgets[name] = entry
    while pending:
        name = pending.pop()
        if name not in types:
            types[name] = api.companion(name)
            # Follow widget types to the ones they take, such as TableRow to TableCell.
            if types[name]["source"].startswith("src/widgets/"):
                pending += [t for t in api.type_names(types[name], name) if t not in index]
    trait = api.public("IntoElement")[0]
    element_source = trait.module.file.relative_to(crate.root).as_posix()
    shared = [
        api.describe_method(Method.parse(member))
        for member in trait.members
        if member.kind == "fn"
    ]
    return {
        "widgets": widgets,
        "types": dict(sorted(types.items())),
        "element_methods": shared,
        "rsx": rsx_metadata(root, element_source),
    }


def render(data: dict) -> str:
    """Write one API member per line so that source changes give small diffs."""

    def block(value, indent: int) -> str:
        pad = " " * indent
        flat = json.dumps(value, ensure_ascii=False)
        nested = isinstance(value, dict) and any(isinstance(v, (dict, list)) and v for v in value.values())
        if indent < 3 and isinstance(value, dict) or indent == 3 and nested:
            rows = [f"{pad} {json.dumps(k)}: {block(v, indent + 1)}" for k, v in value.items()]
            return "{\n" + ",\n".join(rows) + f"\n{pad}}}"
        if isinstance(value, list) and value and isinstance(value[0], dict):
            rows = [f"{pad} {json.dumps(v, ensure_ascii=False)}" for v in value]
            return "[\n" + ",\n".join(rows) + f"\n{pad}]"
        return flat

    return block(data, 0) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true", help="update the embedded API data")
    mode.add_argument("--check", action="store_true", help="fail if the API data is stale")
    args = parser.parse_args()
    expected = render(build(ROOT))
    if args.write:
        OUTPUT.parent.mkdir(parents=True, exist_ok=True)
        OUTPUT.write_text(expected, encoding="utf-8")
        return 0
    if not OUTPUT.exists() or OUTPUT.read_text(encoding="utf-8") != expected:
        print(f"error: {OUTPUT.relative_to(ROOT)} is stale. Run {FIX_COMMAND}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
