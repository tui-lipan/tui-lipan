# What made an unchanged label slower?

The [downstream trial](https://github.com/tui-lipan/tui-benchmarks/tree/main/framework/hosted)
saw a 7.83 to 8.52 µs increase for 50 live rows of unchanged ASCII.
The first process pair was flat and the other three cost about 9% more.
We could not reproduce a consistent 8.8% penalty. In six fresh rotations
of those builds plus a prototype, the old and new medians were 8.00
and 8.05 µs. A small subset of workloads and fresh binaries can change
timings. We cannot assign the earlier difference to a specific instruction.

## What plain text pays for

On Linux, sampling user cycles on the unchanged case put 18.8% in
`Style::patch` and 13.3% in filling style defaults at `67418661`.
A label merged its span style once to check transparency and again
to write the very same text. Reusing the first result cut the share
in `patch` to 9.3%, yet the median only fell to 7.82 µs. That prototype
also rearranged the clipping branches. We kept the original branches.

An empty widget style inherits the primary style except for the
background. A plain span can then use that style unchanged, provided
there are no pending color transforms. Alpha paints still blend with
the actual cell. This saves work even on rows with changing text.

## Repeat the hosted trial

The complete paired run used Linux, Ryzen 7 9700X, logical CPU 5 and
Rust 1.96.1. The 160 × 50 driver checks all 34 initial paints and 408
updates per executable. With all rows live, unchanged ASCII fell from
7.93 to 6.77 µs (−14.1% paired, −13.5% to −14.9% across process pairs).
Changing counters fell from 11.88 to
10.76 µs, changing mixed text from 118.30 to 30.52 µs. Joined emoji
still needed 265.61 µs. Treat small changes as inconclusive.

See [all cases](../data/qualification/rows.md) and
[2,448 batch totals](../data/qualification/rows.tsv). The comparison
uses `afb1f8fc` with lipan-render 0.1.1 and this revision with 0.1.2.
Both use the same downstream driver, default features and `terminal`.
Four pairs reverse process order each time. Each process runs nine
rotations of 512 updates per case. Rotations share one process.

In [Terminal Benchmarks](https://github.com/tui-lipan/tui-benchmarks/tree/main/framework/hosted),
run the following from the repository root with an available CPU.
Omit `--follow-up` for the original comparison.

```sh
python3 framework/hosted.py --follow-up --cpu 5 --run runs/qualification
python3 framework/hosted.py --follow-up --audit runs/qualification/rows.tsv
```

## Large documents

A constrained, auto-height document with a fixed, percentage or flexible
width measured the display width of every source line. Its layout then
ignored the result. Skipping that scan avoids work in large split diffs.
Auto widths and unconstrained measurement still need it. If the pane is
too narrow to fit content, the original source-line height still applies.

## Which part of a scrolling pane changed?

A colored log switches between `parse` and `paint` in 31 rows of a
120 × 32 pane. Finding 93 different columns took 3,809 cell comparisons
in the original end-to-end search. Every line feed scrolls the viewport.
The emulator correctly reports full damage, so forwarding its dirty
columns cannot identify the unchanged ends of these rows.

For a plain live pane the framework holds a reference to the previous
styled lines during refresh. It can leave the right side untouched when
the final spans match in style and share an ASCII suffix in the same
columns. The paint rectangle includes both cursor positions. A prompt
edit can use the emulator's damaged rows and this same width check.
Positioned cells, uncertain glyph widths, selections, decorations and
geometry changes retain the conservative path. Neither engine needs
access to the other's internals.

The test compares each partial paint with a full paint. It caught an
independent bug when the palette changed just before a write. Damage
could include only the input row, leaving old colors elsewhere. Palette
changes now invalidate the entire screen.

## Four live terminals

Median µs from child bytes through hosted presentation, including
emulation. No PTY, desktop compositor or terminal output is timed.
Each of the four panes has 5,000 lines of history. Changing logs cycle
through 257 styled lines with varying paths, counters and durations.

| Active workload | 67418661 | This revision | Paired time change |
| --- | ---: | ---: | ---: |
| One alternating ASCII log | 29.04 | 15.56 | −46.4% |
| One alternating log with ✓ | 32.61 | 18.83 | −42.3% |
| Four alternating logs with ✓ | 103.33 | 78.80 | −23.8% |
| One changing log | 36.01 | 30.37 | −15.4% |
| Four changing logs | 104.56 | 104.65 | Flat |
| One prompt | 4.44 | 3.29 | −25.9% |

Four changing logs often exceed the half-frame budget for partial paint.
Raising it to two thirds cost 20–28% in a shorter trial. We kept the old
threshold. A short isolated trial also had a noisy first pair, so the
table uses a separate run with all framework changes and longer sampling.
All four pairs in that run agree in direction except the four changing
logs (−0.5% to +1.2%).

For the [pane measurements](../data/qualification/panes.tsv), copy this
revision's [driver](../../../benches/render_frame.rs) into a checkout of
`67418661` as well. Use lipan-render 0.1.2 for both. Build each executable
with `cargo bench --features terminal --bench render_frame --no-run`.
Run the two executables four times each, reversing the order every pair.
Give each process a fresh results directory.

```sh
taskset -c 2 env CRITERION_HOME="$(mktemp -d)" "$binary" --bench --noplot \
  --warm-up-time 0.8 --measurement-time 1.5 --sample-size 25 'hosted/terminal_'
```

Take each Criterion median point estimate in nanoseconds. The table shows
medians across processes and the median of within-pair changes. Different
hosts, proportion of changed cells and pane layouts can change the result.
