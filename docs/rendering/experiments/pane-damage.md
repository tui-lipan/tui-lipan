# How many cells does a live terminal compare?

Keep the current width check. On a scrolling log it cut the cell search
from 3,809 comparisons to 865, saving 6.50 µs in the search alone.
Painting also got cheaper. Even charging the entire 1.51 µs planning
stage to the width check leaves a clear benefit on this workload.

| Update | Bounds | Painted cells | Changed cells | Comparisons | Plan (ns) | Paint (ns) | Search (ns) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Scroll | Planned | 896 | 93 | 865 | 1,510 | 5,289 | 1,713 |
| Scroll | Wide | 3,840 | 93 | 3,809 | 1,510 | 14,230 | 8,210 |
| Sparse | Planned | 72 | 3 | 72 | 262 | 1,267 | 146 |
| Sparse | Wide | 480 | 3 | 480 | 262 | 2,439 | 1,057 |
| Rewrite | Planned | 4 | 0 | 4 | 113 | 352 | 9 |
| Rewrite | Wide | 120 | 0 | 120 | 113 | 676 | 245 |
| Idle | Skipped | 0 | 0 | 0 | 6 | 0 | 0 |

Further narrowing offers little for sparse edits and rewrites. Even
eliminating the remaining search saves only 146 ns and 9 ns here. Scrolls
have more room, but the emulator marks the entire pane dirty. Its hints
alone cannot tell us which columns moved. Any finer bounds would have
to recover their own cost within about 1.7 µs for the search, plus any
painting they save. This experiment covers plain ASCII panes with matching
tails. It gives no reason to relax the fallback for uncertain glyph widths
or changed styles.

## What we measured

The [earlier pane trial](qualification.md#which-part-of-a-scrolling-pane-changed)
counted 3,809 comparisons to find 93 changed cells during a scroll.
Here two 120 × 32 live terminals share a 240 × 32 frame. The right pane
stays still. The left pane receives one of four updates through the native
emulator.

- **Scroll** adds a colored log line. The visible lines alternate between
  `parse` and `paint` as in the earlier trial.
- **Sparse** writes one letter on each of three distant rows, moving
  the cursor from the first row.
- **Rewrite** overwrites `$ a` with the same prompt and leaves the cursor
  where it started.
- **Idle** refreshes without writing anything.

For each update the [profile](../../../src/app/runner/render_service/terminal_damage_tests/profile.rs)
checks the retained cells against an independent full draw. Neither pane
has focus, so both draws must leave the caret hidden. The profile does
not measure visible caret movement.

The wide control expands each planned rectangle to the pane edge and
performs the same checks. This keeps the rows and number of tree walks
fixed. Both use the same plan timing.

The three timers isolate work after the live snapshot refresh.

- **Plan** runs `plan_live_damage`, including eligibility, style and
  byte-suffix checks and the caret bounds.
- **Paint** runs `paint_plan` into a scratch buffer without a retained
  frame. It includes region initialization, drawing and edge checks.
- **Search** calls `lipan_render::damage::changed_columns` on those
  painted slices against the prior frame. Version 0.1.2 scans from
  each edge through the first mismatch. A row of width W and changed
  span length L therefore takes W − max(0, L − 2) cell comparisons.
  For example, 31 rows each differ over three consecutive columns.
  Searching 32 rows of width 28 skips just 31 interior cells.

These are isolated costs. The timings omit parsing, snapshot construction,
retained-cell replacement, glyph expansion, host output and presentation.
Zero paint or search time means the stage was skipped.

## Reproduction

On Linux with a free logical CPU, build the test binary once. Substitute
the printed executable path for `$binary` and pin to an available CPU.

```sh
cargo test --release --lib --features terminal-core --no-run
for run in $(seq 1 9); do
  taskset -c 5 "$binary" profile_live_pane_damage --ignored --nocapture --test-threads=1
done
```

The [raw results](../data/pane-damage.csv) record nine fresh processes on
a Ryzen 7 9700X, Linux x86-64, performance governor, Rust 1.96.1, logical
CPU 5, framework base `333eae18`, lipan-vt 0.2.0 and lipan-render 0.1.2.
Each timing is the mean of 1,024 repetitions after 64 warmups, rounded
down to nanoseconds. The table reports medians across processes. Cases
run in fixed order with the planned paint first. Repeated inputs are hot
in cache. Treat small differences as inconclusive.
