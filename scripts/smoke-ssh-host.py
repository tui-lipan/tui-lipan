"""Exercise the OpenSSH forced command on a private Unix PTY. No sshd or network."""

import fcntl
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import sys
import tempfile
import termios
import time


def controlling_tty():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def resize(fd, cols, rows):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


def expect(fd, marker):
    deadline = time.monotonic() + 8
    output = bytearray()
    while select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
        chunk = os.read(fd, 65536)
        if not chunk:
            break
        output.extend(chunk)
        # Native frames can set styles and move the cursor between text runs.
        if marker in re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", output):
            return
    raise AssertionError(f"missing {marker!r} in {output[-512:]!r}")


def smoke(binary, home):
    env = dict(
        HOME=home,
        XDG_CONFIG_HOME=home,
        XDG_CACHE_HOME=home,
        XDG_STATE_HOME=home,
        XDG_RUNTIME_DIR=home,
        TERM="xterm-256color",
    )
    for args, reason in [
        ([], b"ssh -t"),
        (["unexpected"], b"interactive sessions only"),
    ]:
        result = subprocess.run(
            [binary, *args], env=env, cwd=home, timeout=5,
            stdin=subprocess.DEVNULL, capture_output=True,
        )
        assert result.returncode != 0 and reason in result.stderr, result
        assert not result.stdout

    master, slave = pty.openpty()
    try:
        resize(slave, 80, 24)
        saved = termios.tcgetattr(slave)
        env["SSH_TTY"] = os.ttyname(slave)
        # A client can request both a PTY and a command. Reject that combination
        # without displaying client text or entering the alternate screen.
        result = subprocess.run(
            [binary], env=env | {"SSH_ORIGINAL_COMMAND": "client-request"},
            cwd=home, stdin=slave, stdout=slave, stderr=subprocess.PIPE, timeout=5,
        )
        assert result.returncode != 0 and b"interactive sessions only" in result.stderr
        assert b"client-request" not in result.stderr
        assert not select.select([master], [], [], 0)[0]

        with subprocess.Popen(
            [binary], stdin=slave, stdout=slave, stderr=slave,
            env=env, cwd=home, preexec_fn=controlling_tty,
        ) as app:
            try:
                expect(master, b"80 x 24 cells")
                for count in (b"1", b"2"):
                    os.write(master, b"\r")
                    expect(master, count)
                resize(slave, 32, 10)
                expect(master, b"Enter +1")
                os.write(master, b"q")
                status = app.wait(timeout=5)
                assert status == 0, status
                assert termios.tcgetattr(slave) == saved, "TTY modes were not restored"
            finally:
                if app.poll() is None:
                    app.kill()
    finally:
        os.close(slave)
        os.close(master)


if __name__ == "__main__":
    path = Path(sys.argv[1] if len(sys.argv) > 1 else "target/debug/examples/ssh_host")
    with tempfile.TemporaryDirectory(dir=".") as private:
        smoke(path.resolve(), str(Path(private).resolve()))
    print("SSH host smoke passed")
