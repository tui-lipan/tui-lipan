# Native rendering

The component tree, layout and focus rules stay the same. A widget paints into a grid of cells
without opening a terminal or talking to a GPU. A host may add detail to the same content.
Each enhancement needs a cell fallback that works in text capture.

## Contracts

- A resolved color is a `TerminalColor`. Resolve alpha, backdrop and transparent paint against the
  destination before storing a color. An unpainted surface cell, a default background and an
  explicit color matching that background have different meanings.
- Keep a grapheme and its column count together. A continuation points back to its lead.
  An embedded terminal can supply its own width. Writes, effects and copies must leave complete
  glyphs inside a row. Damage covers the old and new glyphs in full.
- Logical equality includes coverage, colors, attributes, underline shape and hyperlinks.
  An encoder may omit changes that its destination cannot show.
- Invalidation selects what to paint. Compare the result against retained cells to find logical
  damage. Track cursor, surface geometry and images separately. An output scroll changes the
  expected terminal contents only for the transaction that sent it.
- Publish damage until the host reports success for its generation. On a lost frame repaint in
  full. A terminal frame succeeds after a successful, undiscarded flush, including its graphics.
- Preserve the existing effect API, capture format and host interfaces. The release migration for
  custom effects is in [Custom effects](../widgets/effects.md#custom-effects).

## Verification

The reference is commit `27fdc6b`. Use the same inputs and viewport for both builds. Check the
snapshot suite, bitmap baselines, full versus partial paint assertions, lost presentation and
graphics retirement tests. Test generated output by its effect on a terminal. Check dependency
trees for native and browser builds.

For a short local comparison run
`cargo bench --bench render_frame --bench list_rows --bench text_area_reconcile --bench document_view_wrap --features markdown -- --quick`.
These samples flag workloads to investigate. They do not establish release performance.

## Local measurements

Times are microseconds on a Ryzen 7 9700X running Linux x86-64 with Rust 1.96.1.
The columns compare the Ratatui-backed framework, the initial native renderer and
the optimized renderer. For each workload a release harness ran all six build
orders on one CPU core. Each entry is the median of the six warmed medians.

| Workload | `27fdc6b` | `a2748d1` | `068620f` |
| --- | ---: | ---: | ---: |
| Hosted, change one row | 339 | 242 | 82 |
| Hosted, change every row | 345 | 259 | 48 |
| Capture a new frame | 671 | 300 | 224 |
| ANSI diff, one changed row | 29 | 58 | 17 |
| Record one changed row | 263 | 290 | 18 |
| Select from 1,000 text rows | 294 | 210 | 186 |
| Select from 1,000 composed rows | 2,970 | 2,996 | 1,797 |
| Select from 500 numbered rows with wrapping | 36,354 | 35,826 | 264 |
| Rozi, one pane | 992 | 1,002 | 522 |
| Rozi, four panes | 1,252 | 1,211 | 705 |
| Rozi, eight panes | 1,500 | 1,462 | 939 |

The first five cases use the 160×50 ASCII workload in `benches/render_frame.rs`.
Hosted timing includes dispatch through presentation acknowledgement. When
every row changes, the damage scan usually stops at the first and last cells
of each row. A single changed row requires comparing many more equal cells.
Reusing a capture took 57 µs. A separate allocator probe counted one allocation
of 224 bytes for the recording update, down from 8,002 requesting 416,512 bytes.

List timings include dispatch and capture at 80×24. Sharing number widths removes
a quadratic scan specific to numbered lists. Rozi timings include render and fresh
capture at 200×60 after loading each pane with 64 KiB of styled terminal output.
They exclude ingestion, terminal I/O and GPU work.

The document benchmark alternates two widths that fit in the cache. To measure
new wraps, use its 49-width sweeps. Criterion quick estimates for the reference
and optimized builds were 285 and 134 µs for plain text, 101 and 82 µs for Markdown,
and 1,012 and 884 µs for a table. Moving the text area caret took 58 and 6 µs.

In a separate 200×60 encoder probe, a sparse change took 75 µs with Ratatui
0.30.2 and 49 µs with native output. A foreground gradient took 1,088 and
263 µs. The probe compared diffing and drawing into buffered memory over
11 batches. It bypassed the runner and physical terminal.

A cell occupied 48 bytes in both renderers, excluding long glyphs, link targets
and graphics. These local runs do not measure startup, idle wakeups or resident
memory in a live application.
