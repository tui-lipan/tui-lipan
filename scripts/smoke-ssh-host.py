"""Exercise the SSH host on private Unix PTYs. No sshd or network."""

import argparse
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import struct
import subprocess
import tempfile
import termios
import time


def controlling_tty():
    os.setsid()
    fcntl.ioctl(0, termios.TIOCSCTTY, 0)


def resize(fd, cols, rows):
    fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))


def expect(fd, *markers, raw=False):
    deadline = time.monotonic() + 8
    output = bytearray()
    while select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
        chunk = os.read(fd, 65536)
        if not chunk:
            break
        output.extend(chunk)
        # Native frames can set styles and move the cursor between text runs.
        visible = output
        if not raw:
            # Small gaps on a blank screen can be cursor-forward commands.
            visible = re.sub(rb"\x1b\[([1-3]?)C", lambda m: b" " * int(m[1] or 1), visible)
            visible = re.sub(rb"\x1b\[[0-?]*[ -/]*[@-~]", b"", visible)
        if all(marker in visible for marker in markers):
            return output
    raise AssertionError(f"missing {markers!r} in {output[-512:]!r}")


def environment(home):
    return dict(
        PATH=os.environ["PATH"],
        HOME=home,
        XDG_CONFIG_HOME=home,
        XDG_CACHE_HOME=home,
        XDG_STATE_HOME=home,
        XDG_RUNTIME_DIR=home,
        TERM="xterm-256color",
    )


def smoke(binary, home):
    env = environment(home)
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


@contextmanager
def connection(argv, env, cols, rows):
    master, slave = pty.openpty()
    try:
        resize(slave, cols, rows)
        saved = termios.tcgetattr(slave)
        with subprocess.Popen(
            argv, stdin=slave, stdout=slave, stderr=slave,
            env=env | {"SSH_TTY": os.ttyname(slave)},
            cwd=env["HOME"], preexec_fn=controlling_tty,
        ) as client:
            try:
                yield client, master
                if client.returncode == 0:
                    assert termios.tcgetattr(slave) == saved, "TTY modes were not restored"
            finally:
                if client.poll() is None:
                    client.kill()
    finally:
        os.close(slave)
        os.close(master)


def refuse_unsafe_login(argv, env):
    def refuse(environment):
        with connection(argv, environment, 80, 24) as (client, fd):
            assert client.wait(timeout=5) != 0
            assert b"\x1b" not in expect(fd, b"Error:", raw=True)

    sessions = Path(env["HOME"]) / ".lipan-sessions"
    refuse(env | {"SSH_ORIGINAL_COMMAND": "client-request"})
    assert not sessions.exists()
    sessions.mkdir()
    sessions.chmod(0o755)
    refuse(env)
    sessions.chmod(0o700)
    collision = sessions / "counter"
    collision.write_text("keep me")
    refuse(env)
    assert collision.read_text() == "keep me"
    collision.unlink()


def reconnect(binary, home, native):
    launcher = native or Path(__file__).with_name("resume-ssh-host").resolve()
    env = environment(home) | {"TMUX_TMPDIR": home}
    argv = [launcher, "counter", binary]
    detach = b"\x07" if native else b"\x02d"
    if native:
        refuse_unsafe_login(argv, env)
        with connection([launcher, "counter", "/bin/false"], env, 80, 24) as (client, fd):
            expect(fd, b"Application failed")
            assert client.wait(timeout=5) != 0
    else:
        # No locale is forwarded. cat echoes UTF-8 through the inner PTY.
        with connection([launcher, "echo", "/bin/cat"], env, 80, 24) as (echo, fd):
            expect(fd, b"\x1b[?1049h", raw=True)
            word = "żółć".encode()
            os.write(fd, word + b"\r")
            expect(fd, word)
            os.write(fd, b"\x04")
            assert echo.wait(timeout=5) == 0

    try:
        with connection(argv, env, 80, 24) as (first, fd):
            frame = expect(fd, b"80 x 24 cells")
            # This app disables mouse input. tmux must leave selection and
            # right clicks with the outer terminal.
            if not native:
                assert not re.search(rb"\x1b\[\?100[023]h", frame)
            os.write(fd, b"\r")
            expect(fd, b"1")
            # An abrupt disconnect leaves the app alive.
            first.kill()
            first.wait(timeout=5)

        # Starting a second named app must leave the detached one intact.
        with connection([launcher, "another", binary], env, 80, 24) as (separate, fd):
            expect(fd, b"Count  0")
            os.write(fd, b"q")
            assert separate.wait(timeout=5) == 0

        with connection(argv, env, 32, 10) as (second, fd):
            expect(fd, b"Count  1", b"Enter +1", b"32 x 10 cells")
            os.write(fd, b"\r")
            expect(fd, b"2")
            resize(fd, 80, 24)
            expect(fd, b"Esc" if native else b"Enter to count")
            # The next login takes over even while this client is still live.
            with connection(argv, env, 60, 16) as (third, other):
                status = second.wait(timeout=5)
                if native:
                    assert status == 0
                expect(other, b"Count  2", b"60 x 16 cells")
                os.write(other, detach)
                assert third.wait(timeout=5) == 0

        with connection(argv, env, 60, 16) as (last, fd):
            expect(fd, b"Count  2")
            os.write(fd, b"q")
            assert last.wait(timeout=5) == 0
        # Quitting the actual app must end the session.
        with connection(argv, env, 60, 16) as (fresh, fd):
            expect(fd, b"Count  0")
            os.write(fd, b"q")
            assert fresh.wait(timeout=5) == 0
        if native:
            assert not (Path(home) / ".lipan-sessions" / "counter").exists()
    finally:
        for name in ("counter", "another", "echo"):
            if native:
                # Close any counter left behind by a failed assertion.
                if (Path(home) / ".lipan-sessions" / name).is_socket():
                    with connection([launcher, name, binary], env, 80, 24) as (client, fd):
                        expect(fd, b"Count")
                        os.write(fd, b"q")
                        client.wait(timeout=5)
                continue
            subprocess.run(
                ["tmux", "-L", f"lipan-ssh-{name}", "kill-server"],
                env=env, cwd=home, capture_output=True, timeout=5,
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "binary", nargs="?", type=Path, default=Path("target/debug/examples/ssh_host")
    )
    parser.add_argument("--resume", action="store_true", help="also test reconnection with tmux")
    parser.add_argument("--native", type=Path, help="test the ssh_resume example")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as tmp:
        private = str(Path(tmp).resolve())
        smoke(args.binary.resolve(), private)
        if args.resume:
            reconnect(args.binary.resolve(), private, None)
        if args.native:
            reconnect(args.binary.resolve(), private, args.native.resolve())
    print("SSH host smoke passed")
