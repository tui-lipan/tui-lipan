#!/usr/bin/env python3
"""Bump the tui-lipan release version in every place that names it.

    python3 scripts/bump_version.py 0.12.2            # edit files only
    python3 scripts/bump_version.py 0.13.0 --commit   # also commit + tag
    python3 scripts/bump_version.py 0.12.2 --dry-run  # show what would change

Rewrites the `tui-lipan` and `tui-lipan-macro` package versions, the root
`tui-lipan-macro` dependency, the version and `tui-lipan` requirement of each
published companion crate under `crates/`, and the Python and Node clients of
`lipan-bridge`, then runs `check-install-snippets.py --fix` so a
series bump (0.12 -> 0.13) also updates the documented install snippets, and
finishes with `cargo check --workspace`. Before it writes anything, it asks
crates.io whether every path dependency tui-lipan publishes with is already
there, and whether each companion's name is registered. The release workflow
publishes neither a path dependency nor a new name, so a missing one would stop
the release halfway.

    python3 scripts/bump_version.py --check-published   # that check alone

It also checks that the version number says what the release does. A patch must
not break anything, and a new series (0.12 -> 0.13) needs a breaking change,
because every crate that exposes tui-lipan types has to release along with it.
A change counts as breaking when its PR says so or when cargo-semver-checks finds
it in the public API. `--allow-minor` starts a new series without one.

    python3 scripts/bump_version.py --check-compatibility   # the patch rule, for the manifest's version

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
from collections.abc import Callable
from pathlib import Path

if __package__:
    from scripts.release_notes import is_breaking
else:
    from release_notes import is_breaking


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

# A companion crate's path dependency on the framework. Published companions name a
# version, which Cargo requires.
FRAMEWORK_DEPENDENCY_RE = re.compile(
    r'^(tui-lipan\s*=\s*\{[^}\n]*\bversion\s*=\s*)"[^"]*"', re.MULTILINE
)


BRIDGE = ROOT / "crates" / "lipan-bridge"

# Files that carry lipan-bridge's version besides its manifest, and where. Its clients
# refuse to run with a binary of another version.
BRIDGE_VERSIONS = {
    BRIDGE / "python" / "pyproject.toml": PACKAGE_VERSION_RE,
    BRIDGE / "python" / "lipan" / "__init__.py": re.compile(r'^(__version__\s*=\s*)"[^"]*"', re.MULTILINE),
    BRIDGE / "node" / "package.json": re.compile(r'^(\s*"version":\s*)"[^"]*"', re.MULTILINE),
    BRIDGE / "node" / "lipan.mjs": re.compile(r'^(export const VERSION\s*=\s*)"[^"]*"', re.MULTILINE),
}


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
    """Move a companion to the new release along with its `tui-lipan` requirement.

    Companions expose framework types, so they share the framework's version.
    """
    text = replace_once(PACKAGE_VERSION_RE, text, version, "companion package version")
    return FRAMEWORK_DEPENDENCY_RE.sub(rf'\g<1>"{version}"', text)


def bump_bridge_files(version: str) -> dict[Path, str]:
    """New contents of the bridge files that repeat its version, the README's examples included."""
    files = {
        path: replace_once(pattern, path.read_text("utf-8"), version, f"version in {path.name}")
        for path, pattern in BRIDGE_VERSIONS.items()
    }
    readme = BRIDGE / "README.md"
    current = package_version(BRIDGE / "Cargo.toml")
    files[readme] = readme.read_text("utf-8").replace(current, version)
    return files


def companion_manifests() -> list[Path]:
    return [
        manifest
        for manifest in sorted((ROOT / "crates").glob("*/Cargo.toml"))
        if manifest != MACRO_MANIFEST
        and FRAMEWORK_DEPENDENCY_RE.search(manifest.read_text("utf-8"))
    ]


def path_dependencies(manifest: Path) -> list[tuple[str, str]]:
    """(crate, local version) for every path dependency that is published with a version.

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
            if not isinstance(spec, dict) or "path" not in spec or "version" not in spec:
                continue
            name = spec.get("package", key)
            if name == "tui-lipan-macro":
                continue
            found[name] = package_version(manifest.parent / spec["path"] / "Cargo.toml")
    return sorted(found.items())


def published(name: str, version: str | None = None) -> bool:
    """Whether crates.io has this version, or any version when none is given."""
    path = f"{name}/{version}" if version else name
    request = urllib.request.Request(
        f"https://crates.io/api/v1/crates/{path}",
        headers={"User-Agent": "tui-lipan-release-check (https://github.com/tui-lipan/tui-lipan)"},
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            return not version or json.load(response).get("version", {}).get("num") == version
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return False
        raise BumpError(f"crates.io returned HTTP {error.code} for {path}") from error
    except urllib.error.URLError as error:
        raise BumpError(f"could not reach crates.io: {error.reason}") from error


def check_published() -> None:
    missing = [
        f"{name} {version}"
        for name, version in path_dependencies(ROOT_MANIFEST)
        if not published(name, version)
    ]
    if missing:
        raise BumpError(
            "publish these to crates.io before releasing, or tui-lipan cannot publish: "
            + ", ".join(missing)
        )
    unregistered = [
        manifest.parent.name
        for manifest in companion_manifests()
        if not published(manifest.parent.name)
    ]
    if unregistered:
        raise BumpError(
            "publish these once by hand and set up Trusted Publishing for them, "
            "or the release cannot publish them: " + ", ".join(unregistered)
        )


def run(*args: str, capture: bool = False) -> str:
    result = subprocess.run(
        args, cwd=ROOT, check=False, text=True, capture_output=capture
    )
    if result.returncode != 0:
        detail = f"\n{result.stderr.strip()}" if capture and result.stderr else ""
        raise BumpError(f"`{' '.join(args)}` failed{detail}")
    return result.stdout.strip() if capture else ""


def previous_release(tags: list[str], version: str) -> str:
    """The newest released version before this one."""
    older = [
        tag[1:]
        for tag in tags
        if tag.startswith("v") and VERSION_RE.match(tag[1:]) and parse_version(tag[1:]) < parse_version(version)
    ]
    if not older:
        raise BumpError(f"no release tag before {version}; fetch the tags first")
    return max(older, key=parse_version)


def released_tags() -> list[str]:
    return run("git", "tag", "--list", "v*", "--merged", "HEAD", capture=True).splitlines()


def marked_breaking(previous: str) -> list[str]:
    """Subjects of the commits since that release that say they break something."""
    log = run("git", "log", "--format=%s%x1f%b%x1e", f"v{previous}..HEAD", capture=True)
    commits = (entry.strip().partition("\x1f") for entry in log.split("\x1e") if entry.strip())
    return [subject for subject, _, body in commits if is_breaking(subject, body)]


def api_breaks(previous: str) -> bool:
    """Whether cargo-semver-checks finds a breaking change in a published library."""
    libraries = ["tui-lipan"] + [
        manifest.parent.name
        for manifest in companion_manifests()
        if (manifest.parent / "src" / "lib.rs").exists()
    ]
    packages = [argument for name in libraries for argument in ("--package", name)]
    try:
        result = subprocess.run(
            [
                "cargo", "semver-checks", *packages,
                "--baseline-version", previous, "--release-type", "patch",
            ],
            cwd=ROOT,
            check=False,
        )
    except FileNotFoundError as error:
        raise BumpError("cargo is not installed") from error
    # It exits with 100 for a finding. Anything else, such as a missing subcommand, is no answer.
    if result.returncode not in (0, 100):
        raise BumpError(
            "cargo-semver-checks could not compare the API; see its output above. "
            "To install or update it, run `cargo install cargo-semver-checks --locked`"
        )
    return result.returncode == 100


def check_compatibility(
    previous: str,
    version: str,
    marked: list[str],
    find_api_breaks: Callable[[str], bool],
    allow_minor: bool,
) -> None:
    """Refuse a patch that breaks something, and a new series that breaks nothing."""
    old, new = parse_version(previous), parse_version(version)
    # Before 1.0 Cargo takes the minor version for the breaking one.
    same_series = old[:2] == new[:2] if new[0] == 0 else old[0] == new[0]
    if marked:
        if same_series:
            raise BumpError(
                f"{version} cannot hold breaking changes; start a new series for:\n  " + "\n  ".join(marked)
            )
        return
    if not same_series and allow_minor:
        return
    if find_api_breaks(previous):
        if same_series:
            raise BumpError(f"{version} breaks the public API of {previous}, as listed above; start a new series")
        print("warning: no PR explains the API breaks listed above, so the release notes will not either")
    elif not same_series:
        raise BumpError(
            f"nothing since {previous} is breaking, so release {old[0]}.{old[1]}.{old[2] + 1}. If the behavior "
            "changed in a way apps must adapt to, pass --allow-minor"
        )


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
        help="only check that crates.io has the path dependencies and companion names",
    )
    parser.add_argument(
        "--check-compatibility",
        action="store_true",
        help="only check that the version in the manifest, if it is a patch, breaks nothing",
    )
    parser.add_argument(
        "--allow-minor",
        action="store_true",
        help="start a new series although no change is marked or found as breaking",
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
    if not (args.check_published or args.check_compatibility) and not args.version:
        parser.error("a version is required")

    try:
        if args.check_published:
            check_published()
            print("crates.io has every path dependency and companion name")
            return 0
        if args.check_compatibility:
            version = package_version(ROOT_MANIFEST)
            previous = previous_release(released_tags(), version)
            # Whether a new series is worth it was decided before it was tagged.
            check_compatibility(previous, version, marked_breaking(previous), api_breaks, allow_minor=True)
            print(f"{version} keeps the compatibility its number promises since {previous}")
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
        bridge = bump_bridge_files(args.version)

        print(f"{current_version} -> {args.version}", flush=True)
        for manifest in companions:
            print(f"{manifest.relative_to(ROOT)}: version and tui-lipan requirement", flush=True)
        check_published()
        previous = previous_release(released_tags(), args.version)
        check_compatibility(previous, args.version, marked_breaking(previous), api_breaks, args.allow_minor)
        if args.dry_run:
            return 0

        check_git_state(tag, args.commit)
        ROOT_MANIFEST.write_text(root_text, "utf-8")
        MACRO_MANIFEST.write_text(macro_text, "utf-8")
        for path, text in (companions | bridge).items():
            path.write_text(text, "utf-8")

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
