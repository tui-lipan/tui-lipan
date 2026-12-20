"""Recalculate the hosted paint comparisons from the individual processes."""
import csv
from collections import defaultdict
from pathlib import Path
from statistics import median

ROOT = Path(__file__).parent


def report(filename, rotations):
    cases = defaultdict(dict)
    with (ROOT / filename).open(newline="") as stream:
        for record in csv.DictReader(stream, delimiter="\t"):
            key = record["case"], record.get("rows", "")
            step = int(record["pair"]), int(record.get("rotation", 0))
            ident = step, record["build"]
            data = cases[key]
            if ident in data:
                raise ValueError(f"duplicate {key} {ident}")
            frames = int(record.get("frames", 1))
            data[ident] = float(record["ns"]) / frames / 1000

    print(f'{"case":26} rows base µs  new µs  paired')
    for (name, scope), data in cases.items():
        steps = sorted({step for step, _ in data})
        if len(steps) != 4 * rotations or len(data) != 2 * len(steps):
            raise ValueError(f"incomplete pairs for {name} {scope}")
        base = [data[k, "base"] for k in steps]
        new = [data[k, "candidate"] for k in steps]
        change = median(100 * (b / a - 1) for a, b in zip(base, new))
        print(f"{name:26} {scope:4} {median(base):7.2f} {median(new):7.2f} {change:+6.1f}%")


if __name__ == "__main__":
    report("rows.tsv", 9)
    report("panes.tsv", 1)
