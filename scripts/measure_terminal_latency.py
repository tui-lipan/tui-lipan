#!/usr/bin/env python3
"""Sample one Linux Rozi idle or loaded series. The caller supplies compiler load."""

import argparse
import csv
import itertools
import json
import math
import os
from pathlib import Path
import pty
import random
import select
import statistics
import subprocess
import tempfile
import termios
import time
from contextlib import ExitStack, contextmanager

from terminal_latency import EXTENDED_ROUNDS, ROUNDS

SLOTS = {"N": "native", "C": "control", "A": "alacritty", "G": "ghostty"}
FRAME_END = b"\x1b[?2026l"
ECHO = """import os, tty
tty.setraw(0)
os.write(1, b'READYxyz')
for n, count in [(1, 2080), (1, 2080), (8, 1010)]:
    for i in range(count):
        data = b''
        while len(data) < n:
            part = os.read(0, n - len(data))
            if not part:
                raise EOFError
            data += part
        if data != bytes([97 + i % 15]) * n:
            raise ValueError('input out of order')
        os.write(1, bytes([13]) + ''.join(chr(0x410+c) for c in data).encode())
os.read(0, 1)
"""


def read_until(fd, needle, frame=False):
    end = time.monotonic() + 6
    data = b""
    while needle not in data or (frame and FRAME_END not in data.split(needle, 1)[1]):
        if time.monotonic() >= end:
            raise TimeoutError(f"missing response for {needle!r}")
        if select.select([fd], [], [], 0.3)[0]:
            part = os.read(fd, 65536)
            if not part:
                raise EOFError("client closed")
            data += part


@contextmanager
def session(binary, slot):
    with tempfile.TemporaryDirectory(prefix="vt.") as root:
        env = dict(PATH="/usr/bin:/bin", HOME=root, TERM="xterm-256color",
                   SHELL="/bin/bash", LANG="C.UTF-8")
        for key in ("STATE_HOME", "CONFIG_HOME", "DATA_HOME", "CACHE_HOME", "RUNTIME_DIR"):
            env["XDG_" + key] = root
        engine = "native" if slot == "C" else SLOTS[slot]
        config = Path(root, "config.toml")
        config.write_text(f'[session]\nterminal_engine = "{engine}"\n'
                          '[updates]\ncount_usage = false\n[animations]\nenabled = false\n')
        Path(root, "echo.py").write_text(ECHO)
        base = [binary, "--runtime-dir", root, "--config", config, "sessions"]

        def cli(*args):
            subprocess.run([*base, *args], env=env, cwd=root, check=True,
                           timeout=8, stdout=subprocess.DEVNULL)

        cli("new", "lab", "--detach", "--no-resurrect", "--cwd", root)
        try:
            pid, fd = pty.fork()
            if pid == 0:
                try:
                    os.chdir(root)
                    termios.tcsetwinsize(0, (40, 120))
                    os.execve(binary, [*base, "attach", "lab"], env)
                finally:
                    os._exit(1)
            try:
                read_until(fd, FRAME_END)
                time.sleep(0.4)
                os.write(fd, b"python3 echo.py\r")
                read_until(fd, b"READYxyz")
                time.sleep(0.05)
                yield fd
                os.write(fd, b"\x01d")
            finally:
                os.close(fd)
                os.waitpid(pid, 0)
        finally:
            cli("kill", "lab")


def sample(fd, i, size, paced):
    key = bytes([97 + i % 15]) * size
    start = time.monotonic_ns()
    if os.write(fd, key) != size:
        raise IOError("short key write")
    read_until(fd, "".join(chr(0x410 + c) for c in key).encode(), frame=True)
    elapsed = (time.monotonic_ns() - start) / 1000
    if paced:
        time.sleep(0.0005)
    return elapsed


def launch_orders(rng, count):
    # Shuffle each group independently, preserving the historical 48-round schedule.
    for index in range(count):
        if index % ROUNDS["loaded"] == 0:
            orders = list(itertools.permutations("NCAG")) * 2
            rng.shuffle(orders)
        yield orders[index % len(orders)]


def rounds(binary, load, out, writer, smoke, extended=False):
    rng = random.Random(369377 if extended else 437813)
    protocol = EXTENDED_ROUNDS if extended else ROUNDS
    count = 1 if smoke else protocol[load]
    for trial, order in enumerate(launch_orders(rng, count), 1):
        with ExitStack() as stack:
            sessions = {k: stack.enter_context(session(binary, k)) for k in order}
            block_index = 0
            for mode, size, blocks in [("rapid", 1, 20), ("paced", 1, 20), ("burst", 8, 10)]:
                paced = mode == "paced"
                warmup = 80 // size
                samples = {k: [] for k in sessions}
                for fd in sessions.values():
                    for i in range(warmup):
                        sample(fd, i, size, paced)
                for b in range(blocks):
                    if block_index % 4 == 0:
                        block = list("NCAG")
                        rng.shuffle(block)
                    for j in (0, 1, 3, 2):
                        k = block[(block_index + j) % 4]
                        start = warmup + 100 * b
                        for i in range(start, start + 100):
                            samples[k].append(sample(sessions[k], i, size, paced))
                    block_index += 1
                for k, values in samples.items():
                    (out / f"{trial}-{k}-{mode}.json").write_text(json.dumps(values))
                    p99 = sorted(values)[math.ceil(len(values) * 0.99) - 1]
                    writer.writerow([load, trial, SLOTS[k], mode, len(values),
                                     statistics.median(values), p99, max(values)])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rozi", type=Path)
    parser.add_argument("load", choices=ROUNDS)
    parser.add_argument("out", type=Path, help="new directory for this series")
    parser.add_argument("--smoke", action="store_true", help="one round, invalid for qualification")
    parser.add_argument("--extended", action="store_true", help="use the 12 idle / 192 loaded protocol")
    args = parser.parse_args()
    binary = str(args.rozi.resolve(strict=True))
    args.out.mkdir(mode=0o700)
    with (args.out / "sessions.tsv").open("x", newline="") as file:
        writer = csv.writer(file, delimiter="\t", lineterminator="\n")
        writer.writerow("load round engine mode samples p50_us p99_us max_us".split())
        rounds(binary, args.load, args.out, writer, args.smoke, args.extended)


if __name__ == "__main__":
    main()
