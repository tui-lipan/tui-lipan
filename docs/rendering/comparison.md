# Rendering and application benchmarks

On 15 December 2026 we ran two comparisons on a shared Linux desktop. In the
[eight apps](#eight-frameworks), tui-lipan responded fastest to rapid keys and
Vercel TUI responded fastest after pauses. In the [grid test](#twelve-renderers),
tui-lipan had the lowest median time in all 16 cases. A grid test leaves out
the event loop, layout and terminal transport that an app pays for.

The tui-lipan team wrote the adapters. These results describe those programs
on a Ryzen 7 9700X running Linux 7.3.6 with Rust 1.96.1. We used optimized
builds. See [the experiment logs](README.md) for what changed and
[the process measurements](#check-the-numbers) to check the tables.

## Same app across revisions

We kept the app source fixed. On each `j` or `k` it moves the selection with
wraparound, formats all 20 labels as one multiline `Text` and requests a new
view. All tui-lipan variants here use release builds without default features.
The same native Vercel binary ran as a reference in each block.

| Build | Rapid µs | Paced µs | Rapid CPU µs/key | Rapid bytes/key |
| --- | ---: | ---: | ---: | ---: |
| v0.55.0 with Ratatui 0.30.2 | 38.38 | 150.99 | 53.38 | 89.09 |
| Before the performance PRs | 26.27 | 128.94 | 29.88 | 86.09 |
| Integrated tui-lipan | 9.79 | 95.23 | 10.29 | 28.56 |
| Vercel TUI 0.5.0 | 10.80 | 64.20 | 8.81 | 37.09 |

The integrated build beat [v0.55.0](https://github.com/tui-lipan/tui-lipan/tree/v0.55.0)
in all eight blocks. Median paired speedups were **3.92×** for rapid input
(95% interval 3.85–3.95×) and **1.60×** for paced input (1.52–1.63×).
Output per rapid key fell 68%. This includes every intervening change.
[7044b50](https://github.com/tui-lipan/tui-lipan/commit/7044b50) already
had the native renderer. From there to the [integrated code](https://github.com/tui-lipan/tui-lipan/commit/e5e3c1845c04c7b7af4dcbdd5807e35b7446c3d3)
the rapid speedup was 2.68×.

## Eight frameworks

This separate run kept the ordinary tui-lipan app. Each framework used its
usual scheduling policy on an 80 × 24 pseudoterminal (PTY). Apps redrew one
multiline string or equivalent rows. Vercel ran its native release executable.
OpenTUI used Bun here and its native renderer in the grid test.

| Framework | Rapid µs | Paced µs | Rapid CPU µs/key | Rapid bytes/key | PSS KiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| tui-lipan | 9.87 | 84.55 | 9.28 | 28.56 | 6,572 |
| Vercel TUI 0.5.0 | 10.88 | 56.18 | 8.73 | 37.09 | 1,705 |
| iocraft 0.9.7 | 41.83 | 128.55 | 41.18 | 68.09 | 2,898 |
| Cursive 0.21.1 | 1,082 | 17,224 | 24.44 | 20.41 | 1,026 |
| OpenTUI Core 0.9.17 (Bun) | 16,248 | 282.99 | 430.74 | 69.09 | 54,528 |
| Textual 8.2.8 | 16,401 | 1,400 | 1,248 | 2,915 | 30,377 |
| Bubble Tea 2.3.0 | 17,074 | 184.25 | 76.55 | 7.78 | 6,083 |
| Ink 8.0.0 (Node) | 33,485 | 488.71 | 961.28 | 403.00 | 102,028 |

Rapid keys arrived as soon as the preceding update passed verification.
Paced keys arrived after a seeded delay of 41–77 ms. A frame cap can turn a
rapid key into a wait for the next frame, especially in Bubble Tea, OpenTUI
and Ink. Compare elapsed time with CPU time. Bubble Tea sent the fewest
bytes and Cursive had the smallest proportional share of resident memory
(PSS). Vercel used less CPU and memory than tui-lipan.

For each key the clock ran from the write to the read containing the last
byte needed to reconstruct the expected text. We checked every visible
position, including blanks and the old marker, with libvterm before sending
the next key. Earlier reads and their validation can cost time. The final
read's parsing, trailing controls and display refresh fall outside the timer.
Byte counts include the drain. The text check ignores style, cursor and modes.

Each of eight blocks started fresh processes in rotating order. Each process
received eight warmups, one idle second, 80 rapid inputs and 32 paced inputs.
Latency is the median of process medians. CPU time covers all app threads,
including work between keys. PSS was sampled after rapid input. The CPU
pairs and run order differ between experiments. Compare within each table.
See [live labels and build options](experiments/latency.md#live-labels-and-code-layout)
for a separate tuned comparison.

## Twelve renderers

Each number is **µs per update at 200 × 60**, including a complete repaint
from prepared input, change detection, ANSI encoding and flush to a rewound
memory file. Lower is faster. Even the unchanged case paints every row.
Layout, source preparation, PTY transport, parsing and display are excluded.

| Engine | Unchanged | Cell | Row | Sparse | ASCII | CJK | Syntax | RGB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| tui-lipan | 1.48 | 1.70 | 1.75 | 3.54 | 7.11 | 41.31 | 98.47 | 280.75 |
| termbox2 2.7.0 | 20.67 | 20.84 | 21.15 | 21.58 | 42.01 | 233.66 | 104.27 | 407.56 |
| OpenTUI 0.9.17 | 45.05 | 46.09 | 60.63 | 64.82 | 123.55 | 448.85 | 231.58 | 741.69 |
| libvaxis f5d0596 | 109.51 | 111.05 | 110.73 | 111.14 | 202.77 | 114.88 | 238.60 | 298.53 |
| Vaxis Go 0.18.0 | 163.30 | 164.06 | 165.41 | 164.71 | 213.67 | 134.72 | 258.76 | 427.36 |
| ncursesw 6.6 | 204.69 | 205.95 | 205.56 | 236.43 | 300.43 | — | — | — |
| Ratatui 0.30.2 | 170.36 | 170.62 | 173.11 | 174.08 | 315.30 | 429.13 | 546.14 | 1,542.39 |
| Termwiz 0.23.3 | 327.80 | 328.03 | 330.45 | 336.50 | 420.80 | 304.21 | 1,113.42 | 3,091.47 |
| Notcurses 3.0.18 | 371.65 | 372.88 | 374.41 | 377.44 | 453.23 | 374.06 | 478.39 | 569.69 |
| uncurses 0.0.9 | 113.83 | 112.50 | 120.23 | 145.55 | 524.25 | 393.50 | 483.35 | 612.33 |
| Ultraviolet 39a2990 | 138.93 | 146.38 | 144.21 | 360.00 | 538.74 | 437.52 | 816.55 | 1,720.39 |
| Tcell 3.6.0 | 116.30 | 116.64 | 125.99 | 121.02 | 907.66 | 822.58 | 1,308.26 | 2,892.24 |

The same suite also checked row, ASCII, CJK and syntax at 80 × 24 and
400 × 120. The [grid CSV](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/grids.csv) includes those eight cases.
The ncursesw adapter covered unstyled ASCII only. Dashes indicate untested
pairs. The margin ranged from a few microseconds on syntax colors to
nearly 35 µs on dense ASCII at 200 × 60. The fastest encoder can still
send more data. For one changed cell termbox2 sent 10 bytes and tui-lipan
sent 14.

- **Input.** Alternate two populated grids. Cycle lowercase letters and
  change case at the center cell, across the center row, every 333rd cell
  from zero or everywhere. CJK alternates 界 and 海. Syntax and RGB change
  text and foreground color in runs of six columns and one column respectively.
- **Interfaces.** tui-lipan uses the native string painter and changed-row
  encoder with fresh presentation state. Ratatui uses its buffer and
  Crossterm backend. libvaxis receives precomputed widths. OpenTUI includes
  a native call per run and Notcurses includes plane composition. Preparation,
  cursor policy and clearing costs differ across these interfaces.
- **Verification.** Replay each supported pair in both directions. Check
  code points, wide cells, color and common attributes with libvterm.
  Four Termwiz cases needed color syntax normalization for replay only.
  Check every timed byte count against its warmed transition. This does
  not verify graphics, arbitrary graphemes or cursor modes.
- **Sampling.** After 32 warmups per process, take the median update time.
  Report the median of 13 processes per pair. The twelve engines and the
  earlier tui-lipan build each occupied every order position once. The
  final rotation resumed from saved order. Including controls, we recorded
  2,925 trials and 876,928 updates.

## Check the numbers

The CSVs preserve process measurements from the separate `tui-benchmarks`
checkout at `f3a3bb3`, under `results/release`. The timed source tree was
`98351b2b8f9366784dc46bfc8674db6da4c1745d`. Only documentation changed
between that tree and the integrated code linked above. These files support
recalculating the tables. The adapter sources and individual key traces
remain in the benchmark checkout.

- [Applications](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/applications.csv) has one row per process. Group by
  run and app, then take the median of each column. `legacy` is v0.55.0,
  `main` is 7044b50 and `head` is the integrated build. `release` and `peers`
  give the first and second tables. In `focus` and `confirmation`,
  `nextlive` and `optlive` are earlier live-label builds without and with
  fat LTO. `headlive` and `speedlive` are their integrated equivalents.
  `ordered` adds profile-guided function ordering to `speedlive`.
- [Grids](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/grids.csv) includes all 13 process medians per row.
  `lipan` is the integrated build. `main` and three diagnostic controls
  have no rank. `full` emits the entire frame, `diff` starts with painted
  grids and `oracle` repaints with known changed coordinates. Iterating
  those coordinates can cost more than scanning a row. Bytes average
  the two verified directions.

To check the rapid speedup, run this from the repository root with Python 3.
We paired by block and resampled whole pairs 10,000 times. The interval
describes variation on this machine.

```python
import csv
import random
from statistics import median

with open("docs/rendering/data/applications.csv") as f:
    times = {(r["app"], r["block"]): float(r["rapid_median_us"])
             for r in csv.DictReader(f) if r["run"] == "release"}
ratios = [times["legacy", str(i)] / times["head", str(i)] for i in range(8)]
rng = random.Random(8926)
boot = sorted(median(rng.choices(ratios, k=8)) for _ in range(10_000))
print(median(ratios), boot[250], boot[9749])
```
