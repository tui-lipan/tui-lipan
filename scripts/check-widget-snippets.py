#!/usr/bin/env python3
"""Type-check Rust fences and the examples linked from widget guide fragments.

A plain rust fence gets tui_lipan::prelude::* and its own function scope.
Use ```rust features=markdown,image for optional APIs. For excerpts that
need application state, put // Fragment. See examples/name.rs. first.
The associated example is checked using its Cargo-required features.
"""
import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import tomllib
from collections import defaultdict
from dataclasses import dataclass
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
GUIDES = ("display", "feedback", "input", "layout", "overlays", "tabs")
FENCE = re.compile(r"```rust(?: features=([a-z0-9-]+(?:,[a-z0-9-]+)*))?")
FRAGMENT = re.compile(r"// Fragment\. See examples/([a-z0-9_]+)\.rs\.")


@dataclass(frozen=True)
class Snippet:
    path: Path
    line: int
    code: str
    features: tuple[str, ...]
    example: str | None


def snippets(path: Path):
    lines = iter(enumerate(path.read_text(encoding="utf-8").splitlines(), 1))
    found = False
    for start, fence in lines:
        if not fence.strip().startswith("```rust"):
            continue
        found = True
        match = FENCE.fullmatch(fence.strip())
        if not match:
            raise ValueError(f"{path}:{start}: unsupported fence {fence!r}")
        features = tuple(sorted(match[1].split(","))) if match[1] else ()
        body = []
        for _, line in lines:
            if line.strip() == "```":
                break
            body.append(line)
        else:
            raise ValueError(f"{path}:{start}: unclosed Rust fence")
        if not any(line.strip() and not line.strip().startswith("//") for line in body):
            raise ValueError(f"{path}:{start}: empty Rust sample")
        fragment = FRAGMENT.fullmatch(body[0].strip())
        if body[0].lstrip().startswith("// Fragment") and not fragment:
            raise ValueError(f"{path}:{start + 1}: expected // Fragment. See examples/name.rs.")
        yield Snippet(path, start + 1, "\n".join(body), features, fragment[1] if fragment else None)
    if not found:
        raise ValueError(f"{path}: no Rust fences found")


def check_examples(features, examples):
    cmd = ["cargo", "check", "-p", "tui-lipan"]
    if features:
        cmd.extend(["--features", ",".join(features)])
    for name in sorted(examples):
        cmd.extend(["--example", name])
    subprocess.run(cmd, check=True)


def check_code(samples, features, target):
    # Compile a consumer package so Cargo resolves the whole dependency graph,
    # including procedural macros, for the current toolchain and feature set.
    source = ["#![allow(unused)]"]
    locations = {}
    for index, sample in enumerate(samples):
        source.append(f"fn snippet_{index}() {{ use tui_lipan::prelude::*; let _ = {{")
        for line, text in enumerate(sample.code.splitlines(), sample.line):
            source.append(text)
            locations[len(source)] = f"{sample.path}:{line}"
        source.append("}; }")
        locations[len(source)] = f"{sample.path}:{line}"
    manifest = [
        "[workspace]",
        "[package]",
        'name = "lipan-widget-snippets"',
        'version = "0.0.0"',
        'edition = "2024"',
        "[profile.dev]",
        "debug = 0",
        "[lib]",
        'path = "widget_snippets.rs"',
        "[dependencies.tui-lipan]",
        f"path = {json.dumps(str(ROOT))}",
        f"features = {json.dumps(features)}",
    ]
    if any("lipan_media::" in sample.code for sample in samples):
        manifest += ["[dependencies.lipan-media]", f"path = {json.dumps(str(ROOT / 'crates/lipan-media'))}"]

    with tempfile.TemporaryDirectory() as output:
        package = Path(output)
        (package / "Cargo.toml").write_text("\n".join(manifest), encoding="utf-8")
        (package / "widget_snippets.rs").write_text("\n".join(source), encoding="utf-8")
        lock = ROOT / "Cargo.lock"
        if lock.is_file():
            (package / "Cargo.lock").write_bytes(lock.read_bytes())
        result = subprocess.run(
            ["cargo", "check", "--quiet", "--color=never", "--message-format=short",
             "--manifest-path", package / "Cargo.toml", "--target-dir", target],
            text=True,
            stderr=subprocess.PIPE,
        )

    def location(match):
        return locations.get(int(match[1]), match[0])

    for diagnostic in result.stderr.splitlines():
        print(re.sub(r"^(?:.*[/\\])?widget_snippets\.rs:(\d+)", location, diagnostic), file=sys.stderr)
    return result.returncode == 0


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("guides", nargs="*", type=Path, help="Defaults to the six reviewed widget guides")
    args = parser.parse_args()
    guides = args.guides or [Path(f"docs/widgets/{name}.md") for name in GUIDES]
    manifest = tomllib.loads(Path("Cargo.toml").read_text(encoding="utf-8"))
    required = {e["name"]: e.get("required-features", []) for e in manifest["example"]}
    groups = defaultdict(list)
    for path in guides:
        for sample in snippets(path):
            features = set(sample.features)
            if sample.example:
                example = Path("examples") / f"{sample.example}.rs"
                if not example.is_file():
                    raise ValueError(f"{path}:{sample.line}: missing {example}")
                features.update(required.get(sample.example, ()))
            groups[tuple(sorted(features))].append(sample)

    metadata = subprocess.check_output(
        ["cargo", "metadata", "--no-deps", "--format-version=1"], text=True
    )
    target = json.loads(metadata)["target_directory"]
    ok = True
    for features, samples in sorted(groups.items()):
        complete = [s for s in samples if not s.example]
        examples = {s.example for s in samples if s.example}
        label = ",".join(features) or "default"
        print(f"{label}: {len(complete)} snippets, {len(examples)} examples", flush=True)
        if examples:
            check_examples(features, examples)
        if complete and not check_code(complete, features, target):
            ok = False
    if not ok:
        return 1
    count = sum(len(samples) for samples in groups.values())
    fragments = sum(s.example is not None for samples in groups.values() for s in samples)
    print(f"Checked {count - fragments} complete snippets and linked examples for {fragments} fragments")
    return 0


if __name__ == "__main__":
    os.chdir(ROOT)
    try:
        sys.exit(main())
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        sys.exit(str(error))
