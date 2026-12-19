#!/usr/bin/env python3
"""Bump the tui-lipan release version in every place that names it.

    python3 scripts/bump_version.py 0.12.2            # edit files only
    python3 scripts/bump_version.py 0.13.0 --commit   # also commit + tag
    python3 scripts/bump_version.py 0.12.2 --dry-run  # show what would change

Rewrites the `tui-lipan` and `tui-lipan-macro` package versions, the root
`tui-lipan-macro` dependency and any `tui-lipan` version requirement in the
companion crates under `crates/`, then runs `check-install-snippets.py --fix` so a
series bump (0.12 -> 0.13) also updates the documented install snippets, and
finishes with `cargo check --workspace`. Before it writes anything, it asks
crates.io whether every path or Git dependency tui-lipan publishes with, such as
lipan-vt, is already there: the release workflow publishes only tui-lipan-macro
and tui-lipan, so a missing one would stop the release halfway.

    python3 scripts/bump_version.py --check-published   # that check alone

With `--commit` it creates the signed-off `release: vX.Y.Z` commit and the
`vX.Y.Z` tag on `main`. Pushing is left to the maintainer; the command to run is
printed at the end.
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import json
import tomllib
import urllib.error
import urllib.request
from pathlib import Path


ROOT = Path(__file__).resolve().parents[1]
ROOT_MANIFEST = ROOT / "Cargo.toml"
MACRO_MANIFEST = ROOT / "crates" / "tui-lipan-macro" / "Cargo.toml"

# The release workflow only accepts stable `X.Y.Z` tags.
VERSION_RE = re.compile(r"^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$")

# The first `version = ` line of a manifest is the `[package]` version.
PACKAGE_VERSION_RE = re.compile(r'^(version\s*=\s*)"[^"]*"', re.MULTILINE)

MACRO_DEPENDENCY_RE = re.compile(
    r'^(tui-lipan-macro\s*=\s*\{[^}\n]*\bversion\s*=\s*)"[^"]*"', re.MULTILINE
)

# A companion crate's path dependency on the framework, when it names a version.
FRAMEWORK_DEPENDENCY_RE = re.compile(
    r'^(tui-lipan\s*=\s*\{[^}\n]*\bversion\s*=\s*)"([^"]*)"', re.MULTILINE
)


class BumpError(Exception):
    pass


def parse_version(version: str) -> tuple[int, int, int]:
    match = VERSION_RE.match(version)
    if not match:
        raise BumpError(f"{version!r} is not a stable X.Y.Z version")
    major, minor, patch = (int(part) for part in match.groups())
    return major, minor, patch


def package_version(manifest: Path) -> str:
    with manifest.open("rb") as file:
        return tomllib.load(file)["package"]["version"]


def replace_once(pattern: re.Pattern[str], text: str, version: str, what: str) -> str:
    new_text, count = pattern.subn(rf'\g<1>"{version}"', text, count=1)
    if count != 1:
        raise BumpError(f"could not find the {what}")
    return new_text


def bump_root_manifest(text: str, version: str) -> str:
    text = replace_once(PACKAGE_VERSION_RE, text, version, "tui-lipan package version")
    return replace_once(
        MACRO_DEPENDENCY_RE, text, version, "tui-lipan-macro dependency version"
    )


def bump_macro_manifest(text: str, version: str) -> str:
    return replace_once(
        PACKAGE_VERSION_RE, text, version, "tui-lipan-macro package version"
    )


def bump_companion_manifest(text: str, version: str) -> str:
    """Point `tui-lipan` requirements at the new release, keeping their precision.

    Before 1.0 a caret requirement such as "0.55" stops at the next minor
    version, so every series bump has to move it or the workspace stops
    resolving.
    """

    def requirement(match: re.Match[str]) -> str:
        parts = len(match.group(2).split("."))
        return f'{match.group(1)}"{".".join(version.split(".")[:parts])}"'

    return FRAMEWORK_DEPENDENCY_RE.sub(requirement, text)


def companion_manifests() -> list[Path]:
    return [
        manifest
        for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml"))
        if manifest != MACRO_MANIFEST
        and FRAMEWORK_DEPENDENCY_RE.search(manifest.read_text("utf-8"))
    ]


def release_dependencies(manifest: Path) -> list[tuple[str, str]]:
    """(crate, local version) for every path or Git dependency that is published with a version.

    tui-lipan-macro is left out: the release workflow publishes it first.
    """
    with manifest.open("rb") as file:
        data = tomllib.load(file)
    tables = [data.get(kind, {}) for kind in ("dependencies", "build-dependencies", "dev-dependencies")]
    for target in data.get("target", {}).values():
        tables += [target.get(kind, {}) for kind in ("dependencies", "build-dependencies", "dev-dependencies")]
    found = {}
    for table in tables:
        for key, spec in table.items():
            if not isinstance(spec, dict) or "version" not in spec:
                continue
            name = spec.get("package", key)
            if name == "tui-lipan-macro":
                continue
            if "path" in spec:
                found[name] = package_version(manifest.parent / spec["path"] / "Cargo.toml")
            elif "git" in spec:
                if not spec["version"].startswith("="):
                    raise BumpError(f"{name} needs an exact version for the crates.io release check")
                found[name] = spec["version"][1:]
    return sorted(found.items())


def published(name: str, version: str) -> bool:
    request = urllib.request.Request(
        f"https://crates.io/api/v1/crates/{name}/{version}",
        headers={"User-Agent": "tui-lipan-release-check (https://github.com/tui-lipan/tui-lipan)"},
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return json.load(response).get("version", {}).get("num") == version
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return False
        raise BumpError(f"crates.io returned HTTP {error.code} for {name} {version}") from error
    except urllib.error.URLError as error:
        raise BumpError(f"could not reach crates.io: {error.reason}") from error


def check_published() -> None:
    missing = [
        f"{name} {version}"
        for name, version in release_dependencies(ROOT_MANIFEST)
        if not published(name, version)
    ]
    if missing:
        raise BumpError(
            "publish these to crates.io before releasing, or tui-lipan cannot publish: "
            + ", ".join(missing)
        )


def run(*args: str, capture: bool = False) -> str:
    result = subprocess.run(
        args, cwd=ROOT, check=False, text=True, capture_output=capture
    )
    if result.returncode != 0:
        detail = f"\n{result.stderr.strip()}" if capture and result.stderr else ""
        raise BumpError(f"`{' '.join(args)}` failed{detail}")
    return result.stdout.strip() if capture else ""


def check_git_state(tag: str, commit: bool) -> None:
    if run("git", "status", "--porcelain", capture=True):
        raise BumpError("the working tree has uncommitted changes")
    tags = run("git", "tag", "--list", tag, capture=True)
    if tags:
        raise BumpError(f"tag {tag} already exists")
    if commit:
        branch = run("git", "branch", "--show-current", capture=True)
        if branch != "main":
            raise BumpError(f"--commit releases from main, not {branch or 'a detached HEAD'}")


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("version", nargs="?", help="the new version, e.g. 0.12.2")
    parser.add_argument(
        "--check-published",
        action="store_true",
        help="only check that tui-lipan's path and Git dependencies are on crates.io",
    )
    parser.add_argument(
        "--commit",
        action="store_true",
        help="commit as `release: vX.Y.Z` with a sign-off and create the tag",
    )
    parser.add_argument(
        "--dry-run", action="store_true", help="report the bump without writing"
    )
    args = parser.parse_args()
    if not args.check_published and not args.version:
        parser.error("a version is required")

    try:
        if args.check_published:
            check_published()
            print("every path or Git dependency of tui-lipan is on crates.io")
            return 0
        new = parse_version(args.version)
        current_version = package_version(ROOT_MANIFEST)
        macro_version = package_version(MACRO_MANIFEST)
        if macro_version != current_version:
            raise BumpError(
                f"tui-lipan is {current_version} but tui-lipan-macro is "
                f"{macro_version}; fix the manifests by hand first"
            )
        if new <= parse_version(current_version):
            raise BumpError(
                f"{args.version} is not newer than the current {current_version}"
            )

        tag = f"v{args.version}"
        root_text = bump_root_manifest(ROOT_MANIFEST.read_text("utf-8"), args.version)
        macro_text = bump_macro_manifest(MACRO_MANIFEST.read_text("utf-8"), args.version)
        companions = {
            manifest: bump_companion_manifest(manifest.read_text("utf-8"), args.version)
            for manifest in companion_manifests()
        }

        print(f"{current_version} -> {args.version}", flush=True)
        for manifest in companions:
            print(f"{manifest.relative_to(ROOT)}: tui-lipan requirement", flush=True)
        check_published()
        if args.dry_run:
            return 0

        check_git_state(tag, args.commit)
        ROOT_MANIFEST.write_text(root_text, "utf-8")
        MACRO_MANIFEST.write_text(macro_text, "utf-8")
        for manifest, text in companions.items():
            manifest.write_text(text, "utf-8")

        snippets = [sys.executable, "scripts/check-install-snippets.py"]
        run(*snippets, "--fix")
        run(*snippets)
        run("cargo", "check", "--quiet", "--workspace")

        if not args.commit:
            print(f"\nreview `git diff`, then commit `release: {tag}` and tag {tag}")
            return 0

        run("git", "commit", "--quiet", "--signoff", "--all", "-m", f"release: {tag}")
        run("git", "tag", tag)
        print(f"\ncommitted and tagged {tag}; publish with:\n")
        print(f"    git push origin main {tag}")
        return 0
    except BumpError as error:
        print(f"error: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
