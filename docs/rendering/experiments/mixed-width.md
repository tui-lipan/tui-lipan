# Mixed text and terminal panes

A 160-column line of `a界b` repeated 40 times occupies 200 UTF-8 bytes.
It never passed the byte limit on the [ASCII shortcut](row-reuse.md).
Every paint rebuilt paragraph layout and segmented the same letters.
On 20 December 2026 a full hosted update changing all 50 such rows fell
from **116.63 to 31.92 µs**. Changing just one row took **8.02 µs**.

## Where the time went

Sampling the changing screen with `perf record -e cycles:u -c 240000`
put about 27% of cycles in grapheme classification, 21% in cell writes,
9% in ASCII writes and 8% in repairing glyphs across a write boundary.
The framework now offers fitting single spans to
[`Frame::try_write_label`](https://docs.rs/lipan-render/0.1.2/lipan_render/struct.Frame.html#method.try_write_label).
The renderer checks the complete string and the available columns before
consuming a pending row. It accepts printable ASCII and selected independent
two-column CJK letters. Combining marks and emoji sequences have a
[separate path](#emoji-and-accents). Controls, overlays and wrapping still have
the general layout path.

For each eligible row the grid retains one string and a column count.
A 160-column row holds at most 240 bytes of label text, plus allocation
capacity and bookkeeping. A matching recycled row can stay in place.
For equal byte and column counts the renderer can narrow edits to the
changed middle, rounding out to whole glyphs. It checks styles and padding
and invalidates this information on arbitrary edits. Comparing against the
previously presented grid still determines damage.

An early per-cell loop cut the mixed case to about 52 µs but increased
pure CJK time by 22%. Filling the resolved style first brought the mixed
case to about 35 µs. A later trial slowed emoji by 10–11%. Invalidating
a whole glyph once and initializing its continuations together recovered
that cost. A scalar scan also avoided slicing adjacent CJK letters.
The [four-processor report](https://github.com/tui-lipan/lipan-render/tree/7fa8d47/docs/results/mixed)
covers the separate ANSI benchmark, remaining variation and an EPYC result
that needs a retest on the same hardware.

## Hosted rows

Median µs per update, Ryzen 7 9700X, Linux, CPU 5, Rust 1.96.1.
All rows share the live source unless marked otherwise. The last column
is the median of paired percentage changes. Negative values mean less time.

| 160 × 50 workload | Before | After | Change |
| --- | ---: | ---: | ---: |
| Unchanged ASCII | 7.81 | 7.83 | +0.2% |
| Changing ASCII counters | 11.72 | 11.84 | +0.8% |
| Cycling ASCII foreground | 12.14 | 12.33 | +1.9% |
| Mixed A/B/C, one live row | 132.40 | 8.02 | −93.9% |
| Mixed A/B/C, all rows | 116.63 | 31.92 | −72.6% |
| Unchanged mixed | 132.64 | 7.38 | −94.4% |
| One CJK letter edited per mixed row | 134.77 | 15.91 | −88.2% |
| One CJK letter surrounded by ASCII | 62.98 | 21.70 | −65.7% |
| CJK only | 48.19 | 38.89 | −18.9% |
| Combining accents | 159.10 | 154.64 | −2.7% |
| Joined emoji | 260.78 | 257.05 | −1.3% |

## Emoji and accents

Since lipan-render 0.1.3 other single spans go to
[`Frame::write_label_clipped`](https://docs.rs/lipan-render/0.1.3/lipan_render/struct.Frame.html#method.write_label_clipped),
which keeps the measured glyphs of a row across paints. It clips, so the
framework only uses it for text that surely fits. Median µs per update on
23 December 2026, same CPU, four alternating process pairs. Other builds were
running on the machine.

| 160 × 50 workload | Before | After | Change |
| --- | ---: | ---: | ---: |
| Combining accents, one live row | 178.24 | 34.80 | −80.5% |
| Combining accents, all rows | 159.55 | 143.31 | −10.2% |
| `🚀 café build 1`, one live row | 42.77 | 22.67 | −47.0% |
| `🚀 café build 1`, all rows | 44.17 | 39.06 | −11.6% |
| Full rows of joined emoji, one live row | 274.33 | 276.83 | +0.9% |
| Full rows of joined emoji, all rows | 257.69 | 260.45 | +1.1% |

The check adds up the widest form of every character instead of measuring
clusters. Full rows of joined emoji exceed that sum and keep the general path.
Measuring them exactly made one live row 37% faster, but slowed all changing
rows by 44% and text too long for its row by 75–78%.

## Four terminal panes

Each 120 × 32 pane starts with 5,000 history lines. Each active pane
receives a colored log line alternating between `parse` and `paint`.
Timing runs from advancing the controlled clock through emulation, widget
refresh, painting, damage comparison and frame acknowledgement. It excludes
PTY delivery, ANSI output and display.

| Active panes and marker | Before (µs) | After (µs) | Change |
| --- | ---: | ---: | ---: |
| One, ok | 30.29 | 29.49 | −2.6% |
| One, ✓ | 33.30 | 32.74 | −1.7% |
| Four, ✓ | 105.77 | 103.15 | −2.3% |

With one active pane, comparing columns accounted for about 22–24% of
samples, blank painting for 13–14%, ASCII writes for 11–12% and style
resolution for 12–14%. Ordinary spans now share up to four resolved styles
within a paint. The keys borrow styles from the source. Positioned cells,
selection, link hover and copy feedback retain their own paths.
Retaining more padding was inconsistent under load and was dropped.
The small timing differences deserve caution. One of four pairs for a
single busy pane was slower.

The widget already consumes engine damage in `refresh_from_live_screen`.
A second observer may have missed it. The final surface can also reflect
overlays, clipping and wide-cell repairs. Passing engine damage straight
through as presentation damage would miss some of those changes. The two
engines stay independent.

## Repeat the experiment

Use the [row](../../../benches/render_rows.rs) and
[pane](../../../benches/render_frame.rs) drivers from this revision in both
builds. For the reference, check out `afb1f8fc` and copy in the current
`benches/render_rows.rs`. The reference uses lipan-render 0.1.1. The
candidate used the sources of lipan-render `56f2c84` before the 0.1.2
version bump. Run from each checkout on an otherwise idle machine.
Substitute an available CPU for 5.

```sh
cargo bench --features terminal --bench render_rows -- --verify
taskset -c 5 cargo bench --features terminal --bench render_rows
taskset -c 5 cargo bench --features terminal --bench render_frame -- \
  'hosted/terminal_' --noplot --warm-up-time 0.6 --measurement-time 1 --sample-size 20
python3 docs/rendering/data/mixed-width/aggregate.py
```

Alternate which binary runs first across four process pairs. Each row
process rotates the 34 cases nine times. Each batch warms up 32 frames
then measures 512 from clock advance and key dispatch through hosted
acknowledgement. Verification checks text, widths, style and damage
separately. Set `RENDER_ROWS_CASE=mixed,mixed_static` for a short run.

The script reads [batch totals](../data/mixed-width/rows.tsv) and
[Criterion process medians](../data/mixed-width/panes.tsv) in nanoseconds.
It pairs the same rotation in each process pair. The 36 row batches per
case share four processes per build. They are correlated observations.
