"""Exercise the native runner on disposable Unix PTYs, without a desktop terminal."""

import os
import pty
import select
import shutil
import signal
import struct
import sys
import tempfile
import termios
import time
from fcntl import ioctl
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def exercise(program: str, example: str) -> None:
    with tempfile.TemporaryDirectory() as home:
        env = {
            "PATH": os.environ["PATH"],
            "HOME": home,
            "XDG_CONFIG_HOME": home,
            "XDG_STATE_HOME": home,
            "XDG_CACHE_HOME": home,
            "XDG_RUNTIME_DIR": home,
            "PYTHONPATH": str(ROOT / "python"),
            "TERM": "xterm-256color",
            "LANG": "C.UTF-8",
        }
        bridge = os.environ.get("LIPAN_BRIDGE", "lipan-bridge")
        argv = [bridge, "run", program, str(ROOT / "examples" / example)]
        pid, tty = pty.fork()
        if pid == 0:
            ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 16, 60, 0, 0))
            os.execvpe(bridge, argv, env)

        def expect(message: bytes) -> None:
            output = bytearray()
            deadline = time.monotonic() + 8
            while message not in output:
                timeout = max(0, deadline - time.monotonic())
                if not select.select([tty], [], [], timeout)[0]:
                    raise AssertionError((message, output[-1500:]))
                try:
                    chunk = os.read(tty, 65536)
                except OSError as error:
                    raise AssertionError((message, output[-1500:])) from error
                if not chunk:
                    raise AssertionError((message, output[-1500:]))
                output.extend(chunk)

        try:
            expect(b"Greeting card")
            os.write(tty, b"\tBob\r")
            expect(b"Hello, Bob!")
            os.write(tty, b"\t \t\x1b[C\t\x1b[C\t\r")
            # The terminal diff can skip the unchanged first letter.
            expect(b"I, BOB!!")
            os.write(tty, b"\t\t\t\t\t\r")
            expect(b"\x1b[?1049l")
            _, status = os.waitpid(pid, 0)
            pid = 0
            assert os.waitstatus_to_exitcode(status) == 0
            assert termios.tcgetattr(tty)[3] & termios.ICANON
        finally:
            if pid:
                os.kill(pid, signal.SIGKILL)
                os.waitpid(pid, 0)
            os.close(tty)


if __name__ == "__main__":
    exercise(sys.executable, "greeting.py")
    exercise(shutil.which("node") or "node", "greeting.mts")
