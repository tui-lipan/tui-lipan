#!/usr/bin/env python3
"""Check matching versions and build local lipan-bridge release artifacts.

Builds standalone binary archives, Python wheel/sdist packages and the npm tarball
without publishing or requiring registry credentials. Use --dry-run to preview the
commands and artifact paths.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path

CRATE_DIR = Path(__file__).resolve().parents[1]
REPO_ROOT = CRATE_DIR.parents[1]
CARGO_TOML = CRATE_DIR / "Cargo.toml"
PYPROJECT_TOML = CRATE_DIR / "python" / "pyproject.toml"
PY_INIT = CRATE_DIR / "python" / "lipan" / "__init__.py"
PACKAGE_JSON = CRATE_DIR / "node" / "package.json"
NODE_MJS = CRATE_DIR / "node" / "lipan.mjs"

PY_VERSION_RE = re.compile(r'^__version__\s*=\s*"([^"]+)"', re.MULTILINE)
JS_VERSION_RE = re.compile(r'^export const VERSION\s*=\s*"([^"]+)";', re.MULTILINE)


def read_versions() -> dict[str, str]:
    cargo_version = tomllib.loads(CARGO_TOML.read_text(encoding="utf-8"))["package"]["version"]
    pyproject_version = tomllib.loads(PYPROJECT_TOML.read_text(encoding="utf-8"))["project"][
        "version"
    ]
    py_match = PY_VERSION_RE.search(PY_INIT.read_text(encoding="utf-8"))
    if not py_match:
        raise RuntimeError(f"missing __version__ in {PY_INIT}")
    pkg_version = json.loads(PACKAGE_JSON.read_text(encoding="utf-8"))["version"]
    js_match = JS_VERSION_RE.search(NODE_MJS.read_text(encoding="utf-8"))
    if not js_match:
        raise RuntimeError(f"missing VERSION in {NODE_MJS}")
    return {
        "Cargo.toml": cargo_version,
        "python/pyproject.toml": pyproject_version,
        "python/lipan/__init__.py": py_match.group(1),
        "node/package.json": pkg_version,
        "node/lipan.mjs": js_match.group(1),
    }


def check_versions() -> str:
    versions = read_versions()
    unique = set(versions.values())
    if len(unique) != 1:
        details = ", ".join(f"{name}={ver}" for name, ver in versions.items())
        raise SystemExit(f"version mismatch across lipan-bridge artifacts: {details}")
    return next(iter(unique))


def host_target() -> str:
    output = subprocess.check_output(["rustc", "-vV"], text=True)
    for line in output.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    raise RuntimeError("unable to determine rustc host target")


def run_cmd(cmd: list[str], *, cwd: Path, dry_run: bool) -> None:
    printable = " ".join(shlex.quote(part) for part in cmd)
    if dry_run:
        print(f"[dry-run] (cd {cwd} && {printable})")
        return
    subprocess.run(cmd, cwd=cwd, check=True)


def profile_dir_name(profile: str) -> str:
    return "debug" if profile == "dev" else profile


def build_binary_archive(
    version: str,
    target: str,
    profile: str,
    out_dir: Path,
    *,
    existing_binary: Path | None,
    cross_target: bool,
    dry_run: bool,
) -> Path:
    is_windows = "windows" in target
    exe_name = "lipan-bridge.exe" if is_windows else "lipan-bridge"
    ext = "zip" if is_windows else "tar.gz"
    archive = out_dir / f"lipan-bridge-v{version}-{target}.{ext}"

    if existing_binary is not None:
        binary_path = existing_binary.resolve()
        if dry_run:
            print(f"[dry-run] package existing binary {binary_path} -> {archive}")
            return archive
        if not binary_path.is_file():
            raise SystemExit(f"missing binary: {binary_path}")
    else:
        cmd = ["cargo", "build", "-p", "lipan-bridge", "--profile", profile]
        if cross_target:
            cmd.extend(["--target", target])
        run_cmd(cmd, cwd=REPO_ROOT, dry_run=dry_run)
        target_root = Path(os.environ.get("CARGO_TARGET_DIR", REPO_ROOT / "target"))
        parts = [target_root]
        if cross_target:
            parts.append(Path(target))
        binary_path = Path(*parts) / profile_dir_name(profile) / exe_name
        if dry_run:
            print(f"[dry-run] package {binary_path} -> {archive}")
            return archive

    out_dir.mkdir(parents=True, exist_ok=True)
    readme = CRATE_DIR / "README.md"
    if is_windows:
        with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as zf:
            zf.write(binary_path, arcname=exe_name)
            zf.write(readme, arcname="README.md")
    else:
        with tarfile.open(archive, "w:gz") as tf:
            tf.add(binary_path, arcname=exe_name)
            tf.add(readme, arcname="README.md")
    return archive


def build_python_packages(version: str, out_dir: Path, *, dry_run: bool) -> list[Path]:
    py_dir = CRATE_DIR / "python"
    wheel = out_dir / f"lipan_bridge-{version}-py3-none-any.whl"
    sdist = out_dir / f"lipan_bridge-{version}.tar.gz"
    wheel_cmd = [
        sys.executable,
        "-m",
        "pip",
        "wheel",
        "--no-build-isolation",
        "--no-deps",
        "--wheel-dir",
        str(out_dir),
        str(py_dir),
    ]
    if dry_run:
        run_cmd(wheel_cmd, cwd=py_dir, dry_run=True)
        print(f"[dry-run] build sdist via setuptools.build_meta -> {sdist}")
        return [wheel, sdist]

    out_dir.mkdir(parents=True, exist_ok=True)
    # Build in a clean copy so local setuptools egg-info never dirties the checkout.
    with tempfile.TemporaryDirectory() as tmp:
        stage = Path(tmp) / "python"
        shutil.copytree(
            py_dir,
            stage,
            ignore=shutil.ignore_patterns("__pycache__", "*.egg-info", "build", "dist"),
        )
        run_cmd(
            [
                sys.executable,
                "-m",
                "pip",
                "wheel",
                "--no-build-isolation",
                "--no-deps",
                "--wheel-dir",
                str(out_dir),
                str(stage),
            ],
            cwd=stage,
            dry_run=False,
        )
        sdist_script = (
            "from setuptools import build_meta; "
            f"print(build_meta.build_sdist({str(out_dir)!r}))"
        )
        created = (
            subprocess.check_output(
                [sys.executable, "-c", sdist_script], cwd=stage, text=True
            )
            .strip()
            .splitlines()[-1]
        )
        sdist_path = out_dir / created
        return [wheel, sdist_path]


def build_node_package(version: str, out_dir: Path, *, dry_run: bool) -> Path:
    node_dir = CRATE_DIR / "node"
    tarball = out_dir / f"tui-lipan-bridge-{version}.tgz"
    cmd = ["npm", "pack", "--pack-destination", str(out_dir)]
    if dry_run:
        run_cmd(cmd, cwd=node_dir, dry_run=True)
        return tarball
    out_dir.mkdir(parents=True, exist_ok=True)
    packed = subprocess.check_output(cmd, cwd=node_dir, text=True).strip().splitlines()[-1]
    return out_dir / packed


def write_checksums(artifacts: list[Path], out_dir: Path, *, dry_run: bool) -> Path:
    checksums = out_dir / "SHA256SUMS.txt"
    if dry_run:
        names = ", ".join(path.name for path in artifacts)
        print(f"[dry-run] write {checksums} for: {names}")
        return checksums
    # A release stages several targets in one clean directory. Include
    # earlier builds of this version when the next target is added.
    version = check_versions()
    staged = set(artifacts)
    for pattern in (
        f"lipan-bridge-v{version}-*.tar.gz",
        f"lipan-bridge-v{version}-*.zip",
        f"lipan_bridge-{version}-*.whl",
        f"lipan_bridge-{version}.tar.gz",
        f"tui-lipan-bridge-{version}.tgz",
    ):
        staged.update(out_dir.glob(pattern))
    lines = []
    for path in sorted(staged, key=lambda item: item.name):
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        lines.append(f"{digest}  {path.name}\n")
    checksums.write_text("".join(lines), encoding="utf-8")
    return checksums


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check-versions", action="store_true", help="verify matching versions")
    parser.add_argument("--binary", action="store_true", help="build standalone binary archive")
    parser.add_argument("--python", action="store_true", help="build Python wheel and sdist")
    parser.add_argument("--node", action="store_true", help="build npm tarball")
    parser.add_argument("--all", action="store_true", help="build binary, Python and Node artifacts")
    parser.add_argument("--target", help="Rust target triple (defaults to rustc host)")
    parser.add_argument(
        "--profile",
        default="release",
        choices=("dev", "release", "release-size"),
        help="Cargo profile for --binary (default: release)",
    )
    parser.add_argument(
        "--existing-binary",
        type=Path,
        help="package an already-built lipan-bridge executable instead of running cargo",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=CRATE_DIR / "dist",
        help="output directory for generated artifacts",
    )
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="print commands and artifact paths without building or writing files",
    )
    args = parser.parse_args()

    version = check_versions()
    print(f"lipan-bridge versions match: {version}")

    want_binary = args.all or args.binary
    want_python = args.all or args.python
    want_node = args.all or args.node
    if not (want_binary or want_python or want_node):
        if args.check_versions:
            return 0
        parser.error("select --check-versions, --binary, --python, --node, or --all")

    out_dir = args.out_dir.resolve()
    artifacts: list[Path] = []
    if want_binary:
        detected_host = host_target()
        target = args.target or detected_host
        artifacts.append(
            build_binary_archive(
                version,
                target,
                args.profile,
                out_dir,
                existing_binary=args.existing_binary,
                cross_target=bool(args.target and args.target != detected_host),
                dry_run=args.dry_run,
            )
        )
    if want_python:
        artifacts.extend(build_python_packages(version, out_dir, dry_run=args.dry_run))
    if want_node:
        artifacts.append(build_node_package(version, out_dir, dry_run=args.dry_run))

    checksums = write_checksums(artifacts, out_dir, dry_run=args.dry_run)
    for path in artifacts:
        print(f"artifact: {path}")
    print(f"checksums: {checksums}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
