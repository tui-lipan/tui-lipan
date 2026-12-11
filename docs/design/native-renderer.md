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
`cargo bench --bench list_rows --bench text_area_reconcile --bench document_view_wrap --features markdown -- --quick`.
These samples flag workloads to investigate. They do not establish release performance.

## Migration measurements

These are Criterion quick estimates in microseconds on the same Linux workstation.
Both builds used `unicode-segmentation` 1.14.0 and `unicode-width` 0.2.3. The runs
were separated in time and used independently resolved dependencies. The native
build was `0879204`. None of these workloads enables image protocols.

| Workload | Reference | Native |
| --- | ---: | ---: |
| Select from 1,000 text rows | 299.89 | 210.41 |
| Select from 1,000 composed rows | 3,901.70 | 5,682.50 |
| Document reflow, plain text | 289.53 | 284.71 |
| Document reflow, Markdown | 114.27 | 123.41 |
| Document reflow, table | 1,197.30 | 1,184.50 |
| Document, warm cache | 132.55 | 140.40 |
| Text area, warm cache | 15.24 | 15.88 |
| Text area, cache miss | 57.24 | 61.20 |
| Text area, width change | 54.82 | 57.49 |
| Text area, cursor move | 58.96 | 63.20 |
| Text area, multiline wrap | 369.97 | 381.44 |

The composed list needs a controlled follow-up. The benchmark includes rebuilding
1,000 row elements and capturing an 80×24 viewport. Timing those steps separately
in back-to-back builds gave median dispatch times of 5.45 and 5.08 ms, and capture
times of 149 and 97 µs, respectively. That run used 40 warmups and 300 updates.
It did not reproduce the slowdown. The document and editing benchmarks exercise
layout and reconciliation. Use the list benchmark to include cell painting.

A cell occupied 48 bytes in both builds on x86-64. The native cell includes glyph
occupancy and decoration metadata. The 48 bytes exclude long glyphs, link targets
and graphics storage. Measure application latency, allocations, idle wakeups and
resident memory before drawing conclusions about release performance.
