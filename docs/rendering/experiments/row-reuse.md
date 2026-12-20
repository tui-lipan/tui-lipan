# What did the 22 µs hosted paint measure?

A 160×50 screen changes one text row or all fifty on a keypress.
The [original renderer](https://github.com/tui-lipan/tui-lipan/tree/1ee3f1db)
took about 22 µs either way. Alternating A/B input does match recycled
storage on every steady-state frame. **Even so, it rebuilt all 8,000 cells.**

We checked both buffers in a separate diagnostic build. For every update
the two storage addresses exchanged roles. Before each ASCII row write
we compared the requested cells, including their attributes and blank
suffix, with the recycled row. After painting, damage detection compared
the result with the previously presented frame. These comparisons answer
different questions. A/B matched every recycled row while changing every
visible row in the all-row workload.

## Results before optimization

Time is the median of nine batch means in µs per update. Each timing
includes controlled-clock advancement, key dispatch, one live source
update, a requested full paint, damage comparison and acknowledgement
when a frame was produced. Unchanged content still requested a paint.
There was no PTY, output encoding or display.

| Content per live row | One live row | All 50 live | Identical recycled rows, one / all | Reused without writes, one / all |
| --- | ---: | ---: | ---: | ---: |
| Unchanged | 22.64 | 22.83 | 50 / 50 | 0 / 0 |
| A/B, full width | 22.61 | 22.63 | 50 / 50 | 0 / 0 |
| A/B/C, full width | 22.52 | 22.66 | 49 / 0 | 0 / 0 |
| Increasing eight-digit counter repeated 20 times | 22.46 | 23.54 | 49 / 0 | 0 / 0 |
| One character cycling at column 80 (zero-based) | 22.93 | 42.01 | 49 / 0 | 0 / 0 |
| Same text cycling three foreground colors | 22.92 | 23.17 | 49 / 0 | 0 / 0 |
| Mixed single and double width, three values | 131.72 | 116.52 | — | — |
| A/B, 64 columns and 96 blanks | 15.49 | 8.91 | 50 / 50 | 50 / 50 |
| A/B/C, 64 columns and 96 blanks | 15.47 | 13.42 | 49 / 0 | 49 / 0 |
| A/B, 80 columns and 80 blanks | 29.73 | 30.88 | 50 / 50 | 0 / 0 |
| A/B/C, 80 columns and 80 blanks | 29.92 | 31.04 | 49 / 0 | 0 / 0 |

Counts use updates 4–12 after both grids had a chance to establish
padding. Mixed-width text bypassed the ASCII path entirely. The same
source is bound to every live row. In the one-row case 49 other sources
keep their initial text. Strings are prepared before timing. A new app
runs 32 warmup updates before each 512-update batch. The counter never
wraps within a batch. Case order rotates by five positions each round.

## Why the fast path missed

* At full width the renderer tracked the whole foreground run.
  `reuse_ascii_row` first required the run to have the background style.
  That check protects a blank suffix. Here there was no suffix. The
  foreground differed from the base even on an exact match.
* At half width the two runs tied. `replace_ascii_row` tracked the first
  run. The reuse check required a run ending at the right edge.
* At 64 columns the blank suffix won. On the second and third updates
  each buffer rewrote the label once. From update four the renderer
  reused matching prefixes and only rewrote changed ones.
* For a single differing byte, `shared_run` rejected the entire run during
  hosted damage detection. The fallback checked cells from both ends.
  Changing both ends made the scan stop earlier. A similar cost can arise
  with many unchanged rows when only the padding has a tracked run.
  Output-only style comparisons cannot prove logical cell equality.

The measurements support using existing row metadata before adding a
cache. Keep mixed-width cases and compare all logical attributes, including
links, transparency and glyph coverage. Timing alone cannot establish
correctness.

## After extraction

The [independent renderer](https://github.com/tui-lipan/lipan-render/tree/2a73398)
uses the same row metadata. It compares full-width rows with the resolved
text style, chooses the blank suffix on a half-width tie and checks actual
bytes before reusing a row. A style-only update can retain the glyphs.
For sparse changes, equal logical attributes in a tracked run let us scan
the compact bytes. Other rows still receive the full logical comparison.
Raw cell edits invalidate the affected run. No new cache is required.

Four pairs of processes on CPU 7 each ran nine rotations. We alternated
which binary ran first. Timings are medians in µs per hosted update.
The benchmark driver and inputs were identical on 1ee3f1db and the
integrated framework at 0c50c475. Only the base checkout needed the
benchmark copied into it.

| Input | One row before | After | All rows before | After |
| --- | ---: | ---: | ---: | ---: |
| Unchanged | 23.01 | 8.20 | 22.85 | 8.14 |
| A/B | 22.94 | 8.30 | 23.17 | 8.84 |
| A/B/C | 23.00 | 8.36 | 23.24 | 12.28 |
| Increasing counter | 23.01 | 8.35 | 24.20 | 12.37 |
| Single character | 23.39 | 8.38 | 41.26 | 9.70 |
| Changing ink | 23.02 | 8.38 | 23.58 | 12.64 |
| Mixed widths | 137.36 | 137.74 | 120.47 | 120.55 |
| 64-column A/B | 15.71 | 8.06 | 9.18 | 8.74 |
| 64-column A/B/C | 15.76 | 8.17 | 13.59 | 13.80 |
| 80-column A/B | 30.69 | 8.32 | 31.44 | 8.92 |
| 80-column A/B/C | 30.67 | 8.44 | 31.43 | 15.84 |

Alternating A/B now benefits more than A/B/C. Genuine replacements also
improved. The all-row counter took 48.9% less time per update in paired
observations. Mixed-width updates changed by at most 0.2% in the paired
analysis. Increasing the cost of the general path to chase that workload
would affect every painter. The 64-column A/B/C case was 1.9% slower
on all rows and remains a useful control.

### Application-level checks

We timed the original `render_frame` suite separately, alternating four
process pairs on CPU 7 with Criterion 0.8.2, 20 samples and one second
each for warmup and measurement. Directly appending one-byte glyphs to
the captured ANSI string saved about 29% in a [separate trial](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/row-reuse/capture-trial.tsv)
against the first integration, where full ANSI capture had regressed.
The final comparison below uses the original framework as reference.
Times are µs per operation. The last column is the median within-pair
time change. The machine was shared. Small effects can change sign.

| Case | Original | Integrated | Paired |
| --- | ---: | ---: | ---: |
| Hosted, one row | 22.54 | 8.21 | −63.3% |
| Hosted, all rows | 22.53 | 8.84 | −60.9% |
| Hosted, themed row | 22.81 | 8.72 | −61.7% |
| One active ASCII pane | 31.74 | 31.89 | +1.2% |
| One active Unicode pane | 35.15 | 35.38 | +0.4% |
| All four panes active | 116.55 | 113.93 | −1.4% |
| New capture | 236.67 | 236.73 | +0.1% |
| Reused capture | 58.06 | 54.10 | −6.6% |
| ANSI row | 14.59 | 14.03 | −3.4% |
| Record two updates | 30.02 | 29.93 | −1.6% |
| ANSI full | 34.49 | 25.13 | −26.7% |

Run `python3 docs/rendering/data/row-reuse/analyze.py` to recalculate
both tables from [row batches](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/row-reuse/final.tsv)
and [frame estimates](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/row-reuse/final-frame.tsv).
Each pair compares the same case, batch and rotation. For fresh runs build
`render_rows` using the commands below for each checkout and run
`taskset -c 7 cargo bench --features terminal --bench render_frame -- --noplot --sample-size 20 --warm-up-time 1 --measurement-time 1`.
Use the independent crate at 2a73398 next to the integration checkout or
use the published dependency from the merged framework.

See also the [grid and PTY qualification](https://github.com/tui-lipan/lipan-render/tree/main/docs/results).
The grid harness uses one persistent scratch grid, so each A/B update
must overwrite the changed text. The hosted timings above predate the
0.1.1 patch for native output. The framework now selects a single underline
for the native terminal while preserving shape in the logical grid. The
grid study includes a separate comparison with that policy enabled.

## Reproduce

Run from the root of the checkout containing this report. Use a
scratch copy of 1ee3f1db for the original code. The run used Linux x86-64, a
Ryzen 7 9700X, performance governor, Rust 1.96.1, the terminal feature
and logical CPU 5. Other work ran concurrently. Compare large effects
and use paired trials for small ones. See the [timings](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/row-reuse/timing.tsv)
and [diagnostic counts](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/row-reuse/counts.tsv).

```bash
set -euo pipefail
suite="$PWD/docs/rendering/data/row-reuse"
scratch=$(mktemp -d)
git archive 1ee3f1db | tar -x -C "$scratch"
cp benches/render_rows.rs "$scratch/benches/"
cd "$scratch"
printf '\n[[bench]]\nname = "render_rows"\nharness = false\n' >> Cargo.toml
./scripts/format-rust-with-macros benches/render_rows.rs
build_rows() {
  cargo bench --features terminal --bench render_rows --no-run --message-format=json |
    jq -r 'select(.target.name=="render_rows" and .executable!=null)|.executable'
}
bin=$(build_rows)
taskset -c 5 "$bin" --verify > checks.log
taskset -c 5 "$bin" > timing.tsv

git apply "$suite/trace.patch"
./scripts/format-rust-with-macros src/render/{frame,buffer}.rs src/app/presentation.rs
bin=$(build_rows)
taskset -c 5 "$bin" --verify | python3 "$suite/count.py" > counts.tsv
git apply -R "$suite/trace.patch"
```

The [patch](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/row-reuse/trace.patch) is specific to the baseline.
The [counter](https://github.com/tui-lipan/tui-lipan/blob/main/docs/rendering/data/row-reuse/count.py) checks buffer alternation.
`ascii` counts calls, `identical` counts complete matches before writes,
`reuse` skips cell writes, `prefix` rewrites only the label and `replace`
rebuilds the whole row. `partial` counts ordinary ASCII runs. Rejections
record absent tracking, invalid run range, mismatched base, nonblank suffix
or split length. `shared` and `scan` distinguish a nonempty shared ASCII run
from the ordinary cell comparison during exchange. Verification checks
the returned text, occupied width, styled foreground and number of damaged
rows independently from the diagnostic counters.
