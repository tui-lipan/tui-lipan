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


def check_examples(features, examples, media):
    # Read artifacts from this exact Cargo invocation. Looking up the most
    # recent .rmeta can accidentally enable unrelated cached features.
    cmd = [
        "cargo", "check", "--message-format=json-render-diagnostics",
        "--lib", "-p", "tui-lipan",
    ]
    if media:
        cmd.extend(["-p", "lipan-media"])
    if features:
        cmd.extend(["--features", ",".join(features)])
    for name in sorted(examples):
        cmd.extend(["--example", name])
    output = subprocess.check_output(cmd, text=True)
    libs = {}
    for line in output.splitlines():
        artifact = json.loads(line)
        if artifact["reason"] != "compiler-artifact":
            continue
        name = artifact["target"]["name"]
        if name in {"tui_lipan", "lipan_media"} and "lib" in artifact["target"]["kind"]:
            libs[name] = next(Path(f) for f in artifact["filenames"] if f.endswith(".rmeta"))
    return libs


def check_code(samples, libs):
    # A single metadata-only rustc invocation per feature combination. Each
    # sample has isolated imports and can end in a builder expression.
    source = []
    locations = {}
    for index, sample in enumerate(samples):
        source.append(f"fn snippet_{index}() {{ use tui_lipan::prelude::*; let _ = {{")
        for line, text in enumerate(sample.code.splitlines(), sample.line):
            source.append(text)
            locations[len(source)] = f"{sample.path}:{line}"
        source.append("}; }")
        locations[len(source)] = f"{sample.path}:{line}"
    cmd = [
        os.environ.get("RUSTC", "rustc"), "--edition=2024", "--crate-type=lib",
        "--emit=metadata", "--error-format=short", "-A", "unused",
        "-L", f"dependency={libs['tui_lipan'].parent}",
    ]
    for name, path in libs.items():
        cmd.extend(["--extern", f"{name}={path}"])
    with tempfile.TemporaryDirectory() as output:
        result = subprocess.run(
            [*cmd, "--out-dir", output, "-"],
            text=True,
            input="\n".join(source),
            stderr=subprocess.PIPE,
        )

    def location(match):
        return locations.get(int(match[1]), match[0])

    for diagnostic in result.stderr.splitlines():
        print(re.sub(r"^<anon>:(\d+)", location, diagnostic), file=sys.stderr)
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

    ok = True
    for features, samples in sorted(groups.items()):
        complete = [s for s in samples if not s.example]
        examples = {s.example for s in samples if s.example}
        label = ",".join(features) or "default"
        print(f"{label}: {len(complete)} snippets, {len(examples)} examples", flush=True)
        libs = check_examples(features, examples, any("lipan_media::" in s.code for s in complete))
        if complete and not check_code(complete, libs):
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
