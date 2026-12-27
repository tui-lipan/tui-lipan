#!/usr/bin/env python3
"""Smoke-test fresh installs of the built Python wheel, npm tarball and binary archive
outside the repository checkout in a temporary directory."""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
import tempfile
import textwrap
from pathlib import Path

CRATE_DIR = Path(__file__).resolve().parents[1]
INSTALL_SH = CRATE_DIR / "scripts" / "install-binary.sh"


def clean_env(bin_dir: Path) -> dict[str, str]:
    env = dict(os.environ)
    env.pop("PYTHONPATH", None)
    env.pop("LIPAN_BRIDGE", None)
    env.pop("LIPAN_BRIDGE_NATIVE", None)
    env.pop("LIPAN_BRIDGE_VERSION", None)
    env["PATH"] = f"{bin_dir}{os.pathsep}{env.get('PATH', '')}"
    return env


def run(cmd: list[str], *, cwd: Path, env: dict[str, str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, cwd=cwd, env=env, check=True, text=True, capture_output=True)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, required=True, help="built lipan-bridge .tar.gz")
    parser.add_argument("--checksums", type=Path, required=True, help="SHA256SUMS.txt")
    parser.add_argument("--wheel", type=Path, required=True, help="built Python .whl")
    parser.add_argument("--tarball", type=Path, required=True, help="built npm .tgz")
    args = parser.parse_args()

    archive = args.archive.resolve()
    checksums = args.checksums.resolve()
    wheel = args.wheel.resolve()
    tarball = args.tarball.resolve()

    with tempfile.TemporaryDirectory(prefix="lipan-bridge-smoke-") as raw_tmp:
        tmp = Path(raw_tmp)
        bin_dir = tmp / "bin"

        # 1. Dry-run installer check + offline archive install with SHA-256 verification.
        dry = run(
            ["sh", str(INSTALL_SH), "--dry-run", "--dir", str(bin_dir)],
            cwd=tmp,
            env=dict(os.environ),
        )
        assert "archive_url:" in dry.stdout and "checksums_url:" in dry.stdout, dry.stdout

        installed = run(
            [
                "sh",
                str(INSTALL_SH),
                "--from-archive",
                str(archive),
                "--checksums",
                str(checksums),
                "--dir",
                str(bin_dir),
            ],
            cwd=tmp,
            env=dict(os.environ),
        )
        print(installed.stdout.strip())

        env = clean_env(bin_dir)
        version_out = run(["lipan-bridge", "--version"], cwd=tmp, env=env).stdout.strip()
        expected_version = version_out.split()[-1]

        # 2. Fresh Python venv outside checkout: install wheel and exercise installed package.
        venv_dir = tmp / "venv"
        run([sys.executable, "-m", "venv", str(venv_dir)], cwd=tmp, env=env)
        venv_python = venv_dir / "bin" / "python"
        run(
            [str(venv_python), "-m", "pip", "install", "--no-index", "--no-deps", str(wheel)],
            cwd=tmp,
            env=env,
        )
        py_smoke = tmp / "smoke.py"
        py_smoke.write_text(
            textwrap.dedent(
                f"""\
                import os
                from pathlib import Path
                import lipan
                from lipan import (
                    BridgeError, Session, column, number_input, radio, select, text_area,
                )

                assert lipan.__version__ == {expected_version!r}
                pkg_dir = Path(lipan.__file__).resolve().parent
                assert (pkg_dir / "py.typed").is_file(), "missing py.typed marker"
                assert {str(CRATE_DIR)!r} not in str(pkg_dir), f"imported from checkout: {{pkg_dir}}"

                notes = ""
                qty: float | None = 1.0
                size: str | None = None
                priority: str | None = "Low"

                def view():
                    return column(
                        text_area("notes", "Notes", notes, lambda v: set_notes(v), rows=2),
                        number_input("qty", "Qty", qty, lambda v: set_qty(v), min=1, max=5),
                        select("size", "Size", ("S", "M"), size, lambda v: set_size(v)),
                        radio("priority", "Priority", ("Low", "High"), priority, lambda v: set_prio(v)),
                    )

                def set_notes(v: str) -> None:
                    global notes
                    notes = v

                def set_qty(v: float | None) -> None:
                    global qty
                    qty = v

                def set_size(v: str) -> None:
                    global size
                    size = v

                def set_prio(v: str) -> None:
                    global priority
                    priority = v

                with Session(view, 40, 14) as app:
                    app.focus("notes")
                    app.type_text("ok")
                    app.focus("qty")
                    app.key("up")
                    app.click("size")
                    app.key("down")
                    app.key("down")
                    app.key("enter")
                    app.focus("priority")
                    app.key("down")
                    assert notes == "ok"
                    assert app.frame.control("qty").value == 2.0
                    assert app.frame.control("size").value == "M"
                    assert app.frame.control("priority").value == "High"

                os.environ["LIPAN_BRIDGE"] = str(Path.cwd() / "missing-lipan-bridge")
                try:
                    Session(view, 20, 4)
                    raise AssertionError("expected missing binary BridgeError")
                except BridgeError as error:
                    assert "not found" in str(error)
                print("python wheel smoke ok:", lipan.__version__)
                """
            ),
            encoding="utf-8",
        )
        print(run([str(venv_python), str(py_smoke)], cwd=tmp, env=env).stdout.strip())

        # 3. Fresh Node project outside checkout: install tarball and exercise ESM JS + TS (.mts).
        node_dir = tmp / "node-app"
        node_dir.mkdir()
        (node_dir / "package.json").write_text(
            '{"name":"smoke-app","private":true,"type":"module"}\n', encoding="utf-8"
        )
        run(
            ["npm", "install", "--offline", "--no-audit", "--no-fund", str(tarball)],
            cwd=node_dir,
            env=env,
        )
        assert (
            node_dir / "node_modules" / "@tui-lipan" / "bridge" / "lipan.d.mts"
        ).is_file(), "missing bundled lipan.d.mts declarations"

        js_smoke = node_dir / "smoke.mjs"
        js_smoke.write_text(
            textwrap.dedent(
                f"""\
                import assert from "node:assert/strict";
                import {{
                  BridgeError, Session, VERSION, column, numberInput, radio, select, textArea,
                }} from "@tui-lipan/bridge";

                assert.equal(VERSION, {expected_version!r});
                let notes = "";
                let qty = 1;
                let size = null;
                let priority = "Low";
                const view = () => column([
                  textArea("notes", "Notes", notes, (v) => {{ notes = v; }}, {{ rows: 2 }}),
                  numberInput("qty", "Qty", qty, (v) => {{ qty = v; }}, {{ min: 1, max: 5 }}),
                  select("size", "Size", ["S", "M"], size, (v) => {{ size = v; }}),
                  radio("priority", "Priority", ["Low", "High"], priority, (v) => {{ priority = v; }}),
                ]);

                const app = await Session.open(view, 40, 14);
                try {{
                  await app.focus("notes");
                  await app.typeText("ok");
                  await app.focus("qty");
                  await app.key("up");
                  await app.click("size");
                  await app.key("down");
                  await app.key("down");
                  await app.key("enter");
                  await app.focus("priority");
                  await app.key("down");
                  assert.equal(notes, "ok");
                  assert.equal(app.frame.control("qty").value, 2);
                  assert.equal(app.frame.control("size").value, "M");
                  assert.equal(app.frame.control("priority").value, "High");
                }} finally {{
                  await app.close();
                }}

                process.env.LIPAN_BRIDGE = "./missing-lipan-bridge";
                await assert.rejects(Session.open(view, 20, 4), (err) =>
                  err instanceof BridgeError && /not found/.test(err.message));
                console.log("node js tarball smoke ok:", VERSION);
                """
            ),
            encoding="utf-8",
        )
        print(run(["node", str(js_smoke)], cwd=node_dir, env=env).stdout.strip())

        ts_smoke = node_dir / "smoke.mts"
        ts_smoke.write_text(
            textwrap.dedent(
                f"""\
                import {{
                  type Component, type Control, render, VERSION, column, numberInput, textArea,
                }} from "@tui-lipan/bridge";

                let note = "hi";
                let count: number | null = 3;
                const view: Component = () => column([
                  textArea("note", "Note", note, (v: string) => {{ note = v; }}, {{ rows: 2 }}),
                  numberInput("count", "Count", count, (v: number | null) => {{ count = v; }}),
                ]);

                const frame = await render(view, 32, 10);
                const ctrl: Control = frame.control("count");
                if (VERSION !== {expected_version!r} || ctrl.role !== "spinbutton" || ctrl.value !== 3) {{
                  throw new Error("unexpected TS smoke frame");
                }}
                console.log("node ts tarball smoke ok:", VERSION);
                """
            ),
            encoding="utf-8",
        )
        print(run(["node", str(ts_smoke)], cwd=node_dir, env=env).stdout.strip())
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
