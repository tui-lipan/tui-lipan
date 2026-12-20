# Native rendering

The component tree, layout and focus rules stay the same. A widget paints into a grid of cells
without opening a terminal or talking to a GPU. A host may add detail to the same content.
Each enhancement needs a cell fallback that works in text capture.

The [independent renderer](https://github.com/tui-lipan/lipan-render)
owns cell storage, glyph occupancy, paint operations and row comparisons.
The framework owns widget traversal and invalidation. It maps a link's
pane generation and index to an opaque scope and re-exports resolved colors,
underline styles and host hyperlinks through their existing public paths.
Keep presenter policy and acknowledgement in the host.

The native writers render all pane underlines as a single line. Both full
and partial updates use `Changes::<false>::in_area` from lipan-render 0.1.1
to skip shape-only changes. Keep the original shape in the logical grid
so hosted surfaces and captures can distinguish it.

## Contracts

- A resolved color is a `TerminalColor`. Resolve alpha, backdrop and transparent paint against the
  destination before storing a color. An unpainted surface cell, a default background and an
  explicit color matching that background have different meanings.
- Keep a grapheme and its column count together. A continuation points back to its lead.
  An embedded terminal can supply its own width. Writes, effects and copies must leave complete
  glyphs inside a row. Damage covers the old and new glyphs in full.
- Logical equality includes coverage, colors, attributes, underline shape and hyperlinks.
  An encoder may omit changes that its destination cannot show.
- Invalidation selects what to paint. Hosted surfaces compare the result against retained
  cells to find logical row damage. The native terminal already compares output while
  writing the frame. The runner shares that completed grid as its read-only snapshot and
  releases it before the next write, so patches can update the grid in place. The snapshot
  includes logical changes such as link targets even when no terminal bytes changed.
- Track cursor, surface geometry and images separately. An output scroll changes the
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

The [rendering experiments](../rendering/README.md) trace these contracts through
the [twelve-engine and eight-framework comparison](../rendering/comparison.md).

[Rendering benchmarks](rendering-benchmarks.md) compares the original and native
renderers, isolates grid output across four engines, and measures the same app on
desktop and in a terminal.
