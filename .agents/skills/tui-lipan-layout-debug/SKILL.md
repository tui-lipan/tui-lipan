---
name: tui-lipan-layout-debug
description: >-
  Diagnose clipped widgets, wrong rectangles, stale heights on resize and DiffView
  pane mismatches in tui-lipan. Use when changing stack sizing, measurement caches,
  ScrollView virtualization, DocumentView auto height or split-wrap synchronization.
---

# Trace a layout discrepancy

## Reproduce the first wrong frame

For a native Unix app that supports semantic snapshots, try
`lipan diagnose --sweep 40..120:10x24 --json`. Use `--scenario PATH` to
reach the state in question. Check [what the rules detect](../../../docs/diagnose.md).
Each size starts a fresh process, so also try a resize in place.

1. Set the exact viewport in `TestBackend`. Render, resize the same backend, then
   inspect the first frame and a repeat frame. A fresh mount can hide cache bugs.
2. Use `UiSnapshotOptions::diagnostic()` to include zero-area nodes, spacers and
   dividers. Compare `rect_of_key` for the affected child with its parent and the
   rendered rows. Use `tui-lipan-visual` for captures and startup timing.
3. Check each axis against `docs/widget-defaults.md`. A flexible stack or frame
   can consume space intended for siblings. Include borders, padding, gaps,
   scrollbars, alignment, explicit constraints and intentional clipping.
4. Isolate the first divergence below. Compare sizes at the same **content width**.
   A constrained rect can legitimately be smaller than intrinsic height.

## Follow one child through a stack

| Question | Where to inspect |
| --- | --- |
| What did the parent offer? | `min_size_constrained` and `min_size_within` in `src/layout/measure.rs` |
| Which main-axis sizes did flex choose? | `compute_stack_layout` in `src/layout/stack/compute.rs` |
| How tall did the stack expect to be? | `measure_stack` in `src/widgets/containers/layout.rs` |
| Which rect was allocated? | `layout_hstack` or `layout_vstack` in `src/layout/stack/mod.rs` |
| Did the child keep that rect? | `reconcile_stack` in `src/widgets/containers/reconcile.rs`, then the child reconciler |

For overlays and scrolling, distinguish the parent size used to resolve
percentages (`avail_w`, `avail_h`) from the bound at which content wraps
(`max_w`, `max_h`). Applying a percentage twice shrinks the child again.
An `HStack` defaults to `Align::Center`, so check each child's measured cross
size even if the stack itself has enough height.

## If fresh and reused trees disagree

Compare the inputs on a cache hit with those from the correct frame. Temporarily
bypass one layer to isolate it, then fix the key or invalidation and restore caching.

- **Local and shared measurement** in `min_size_within` both depend on bounds,
  available dimensions, measurement context and image epoch. The shared cache
  also needs `element_layout_hash` from `src/layout/hash.rs`. Check the widget's
  `LayoutHash` for missing geometry inputs. A missing hash disables shared reuse.
- **DocumentView** has its own `document_measure_cache_key` in
  `src/widgets/document_view/layout.rs`. Compare formatter identity, wrapping,
  gutter width and parent integration with the visual plan in
  `src/widgets/document_view/planner.rs`.
- **ScrollView** can reuse a previous layout before a child is remeasured.
  For one-frame lag inspect `scroll_content_hashes`, the exact layout cache and
  width/viewport-height dependence in `src/widgets/scroll_view/reconcile/cache.rs`.

## If split DiffView panes drift

Trace `SplitWrapDualPass` in `src/widgets/diff_view/wrap_sync.rs`. Pass 0 simulates
raw peer text and may miss formatter prefixes or indentation. Pass 1 records
actual visual heights per source line. Pass 2 pads each side using its peer's
recorded heights. The guard resets shared state on drop.

- Both `measure_stack` and `layout_hstack` must run `begin_measure` with the final
  pane widths and retain the guard through cross-axis measurement.
- `reconcile_stack` calls `begin_reconcile` and reconciles the same rects twice.
  Check `record_split_wrap_pass1_cache_hit` in `src/widgets/document_view/reconcile.rs`
  when one pane reuses its visual output.
- Split wrapping skips the element-local size and memoized hash. Shared measurement
  remains eligible with a recomputed hash. Check pass, pane widths and scrollbar
  columns in both the layout hash and document cache key.

Run `cargo test --lib --features diff-view split_wrap` for the existing cases.
If coverage is missing, reproduce the exact width transition and assert the
affected row is visible or the panes align on the first resized frame.
