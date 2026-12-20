"""Recompute paired row and hosted frame timing tables with Python 3."""
import csv
from collections import defaultdict
from pathlib import Path
from statistics import median


def summarize(filename):
    pairs = defaultdict(lambda: defaultdict(dict))
    with Path(__file__).with_name(filename).open() as source:
        for record in csv.DictReader(source, delimiter="\t"):
            if "frames" in record:
                case = (record["case"], record["rows"])
                trial = (record["batch"], record["rotation"])
                micros = int(record["total_ns"]) / int(record["frames"]) / 1000
            else:
                case = (record["workload"],)
                trial = record["pair"]
                micros = float(record["time_us"])
            assert record["build"] not in pairs[case][trial]
            pairs[case][trial][record["build"]] = micros
    for case, trials in pairs.items():
        assert len(trials) == (36 if len(case) == 2 else 4)
        before = [sample["base"] for sample in trials.values()]
        after = [sample["final"] for sample in trials.values()]
        effect = median(100 * (b / a - 1) for a, b in zip(before, after))
        print(" | ".join(case), f"{median(before):.2f} {median(after):.2f} {effect:+.1f}%")


if __name__ == "__main__":
    summarize("final.tsv")
    summarize("final-frame.tsv")
