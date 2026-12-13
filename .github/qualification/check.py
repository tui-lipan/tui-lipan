"""One-off Windows x64 probe. Run at an isolated checkout of the exact candidate."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import time
import zipfile

HERE = Path(__file__).resolve().parent
VERSION = "1.25.261109001"
PACKAGE = "microsoft.windows.console.conpty"
URL = f"https://api.nuget.org/v3-flatcontainer/{PACKAGE}/{VERSION}/{PACKAGE}.{VERSION}.nupkg"
ARCHIVE = "3d77f535df848e44225c2a8912ac844fecb23f3057732b639f3034b587496f09"
FILES = {
    "runtimes/win-x64/native/conpty.dll":
        "e971856f89748dc3b458125e9afdd79b5e9574a7c937676116d3cbbd3b71f492",
    "build/native/runtimes/x64/OpenConsole.exe":
        "b17e48b07ef153b420f0a6e178bacd31fb4c3390e21ae746586213fc0719a775",
}
TESTS = [
    "widgets::terminal::pty::native_tests::native_pty_roundtrip",
    "widgets::terminal::pty::native_tests::reconnect::native_pty_reconnect",
]
PATCH = HERE / "conpty.patch"
SOURCES = [
    Path("src/widgets/terminal/pty/native_tests.rs"),
    Path("src/widgets/terminal/pty/native_tests/reconnect.rs"),
]

def verify(path, expected):
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    if digest != expected:
        raise RuntimeError(f"Incorrect SHA-256 for {path.name}, got {digest}")
    print(f"Verified {digest}  {path.name}", flush=True)

def unpack(archive, directory):
    verify(archive, ARCHIVE)
    with zipfile.ZipFile(archive) as package:
        for name, digest in FILES.items():
            dest = directory / Path(name).name
            dest.write_bytes(package.read(name))
            verify(dest, digest)

def compile_tests():
    build = subprocess.run(
        ["cargo", "test", "--lib", "--features", "terminal-rust,terminal-core-images",
         "--no-run", "--message-format=json-render-diagnostics"],
        check=True, stdout=subprocess.PIPE, encoding="utf-8",
    )
    executables = []
    for line in build.stdout.splitlines():
        item = json.loads(line)
        if item.get("executable") and item["target"]["name"] == "tui_lipan":
            executables.append(Path(item["executable"]))
    exe, = executables
    return exe

def run_tests(exe, tests, **env):
    result = subprocess.run(
        [str(exe), "--exact", "--test-threads=1", "--nocapture", *tests],
        env={**os.environ, **env}, timeout=180, stdout=subprocess.PIPE,
        encoding="utf-8", errors="replace",
    )
    print(result.stdout, flush=True)
    result.check_returncode()
    if f"test result: ok. {len(tests)} passed;" not in result.stdout:
        raise RuntimeError("The test runner skipped a requested probe")

def check(stage):
    print("System ConPTY with server-side graphics and both clients", flush=True)
    stock = compile_tests()
    if any((stock.parent / Path(name).name).exists() for name in FILES):
        raise RuntimeError("Companion already present beside the stock test executable")
    run_tests(stock, TESTS)
    print(f"Microsoft.Windows.Console.ConPTY {VERSION} with PowerShell graphics", flush=True)
    archive = stage / "conpty.nupkg"
    subprocess.run(["curl.exe", "--fail", "--silent", "--show-error", "--location",
                    "--retry", "3", URL, "--output", str(archive)], check=True)
    unpack(archive, stage)
    before = {path: path.read_bytes() for path in SOURCES}
    subprocess.run(["git", "apply", "--check", str(PATCH)], check=True)
    try:
        subprocess.run(["git", "apply", str(PATCH)], check=True)
        changed = subprocess.check_output(["git", "diff", "--name-only"], text=True).splitlines()
        if set(changed) != {p.as_posix() for p in SOURCES}:
            raise RuntimeError(f"Unexpected changed files {changed}")
        # The patch touches cfg(test) fixtures only. No library or feature changes.
        exe = stage / "terminal-test.exe"
        shutil.copyfile(compile_tests(), exe)
    finally:
        for path, data in before.items():
            path.write_bytes(data)
        subprocess.run(["git", "diff", "--exit-code", "--", *map(str, SOURCES)], check=True)
    run_tests(exe, [TESTS[1]], TUI_LIPAN_CONPTY_DLL=str(stage / "conpty.dll"),
              TUI_LIPAN_TEST_PROBE=(HERE / "probe.ps1").read_text(encoding="utf-8"))

if __name__ == "__main__":
    if os.name != "nt":
        raise RuntimeError("This probe requires a real Windows runner")
    subprocess.run(["git", "rev-parse", "HEAD"], check=True)
    subprocess.run(["rustc", "-Vv"], check=True)
    subprocess.run(["git", "diff", "--quiet", "HEAD", "--", *map(str, SOURCES)], check=True)
    stage = Path(tempfile.mkdtemp(dir=os.environ.get("RUNNER_TEMP"))).resolve()
    try:
        check(stage)
    finally:
        # Windows can still hold the mapped console host for a short time
        # while it tears down the last pseudo-console after the test exits.
        deadline = time.monotonic() + 30
        while True:
            try:
                shutil.rmtree(stage)
                break
            except PermissionError:
                if time.monotonic() >= deadline:
                    raise
                time.sleep(0.2)
        print("Verified console host cleanup", flush=True)
