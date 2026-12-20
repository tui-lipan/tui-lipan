"""Summarize one diagnostic run from stdin. Never write process addresses."""
from collections import Counter
import sys


def trace(lines):
    counts = None
    for line in lines:
        event, *args = line.split()
        if event == "frame":
            case, scope, step = args
            if step == "1":
                previous = None
            counts = Counter()
            pair = None
        elif counts is None:
            continue  # Initial, unmeasured present.
        elif event == "exchange":
            assert pair is None and len(args) == 2 and args[0] != args[1]
            pair = args
        elif event == "end":
            assert pair and (previous is None or pair == previous[::-1])
            previous = pair
            yield case, scope, step, counts
            counts = None
        else:
            counts[event] += 1
    assert counts is None


columns = "ascii identical reuse prefix replace partial untracked range base suffix split shared scan".split()
print("case", "rows", "step", *columns, sep="\t")
for case, scope, step, counts in trace(sys.stdin):
    assert not counts.keys() - set(columns)
    print(case, scope, step, *(counts[k] for k in columns), sep="\t")
