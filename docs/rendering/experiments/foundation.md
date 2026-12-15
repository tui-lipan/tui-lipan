# From Ratatui to native cells

[Rendering experiments](../README.md) · [Historical tables](../../design/rendering-benchmarks.md)

## Follow one changed link

Suppose a label keeps its text and color but gets a new hyperlink target.
A desktop host needs the new link for hit testing. An output encoder without
link support may have nothing to write. A test reading the frame still has
to see the new link.

That example separates three decisions in the [native renderer](https://github.com/tui-lipan/tui-lipan/pull/573).
Invalidation selects work to repaint. Comparing the painted result identifies
logical damage. The presenter decides which changes need output. The terminal
runner can share the completed grid as a read-only snapshot, then release
it before the next write. A hosted consumer receives changed row ranges,
surface geometry, cursor and image state.

Color needs the same care. A transparent cell lets the surface below show
through. A default background covers it. An explicit RGB background still
belongs to the foreground surface if it happens to match the host default.
That distinction has to survive a move over a different backdrop.

## Check the first implementation against the old one

In the [first framework comparison](../../design/rendering-benchmarks.md#framework),
the same driver exercised the original `27fdc6b`, the first native version
`a2748d1` and the optimized `068620f`. Each entry is a median in µs.

| Operation | Original | First native | Optimized |
| --- | ---: | ---: | ---: |
| Hosted, change one row | 338.1 | 241.3 | 81.4 |
| Hosted, change all rows | 344.2 | 257.9 | 48.1 |
| Fresh capture | 665.8 | 299.8 | 224.1 |
| Encode one captured row to ANSI | 29.3 | 57.7 | 17.0 |
| Record a change | 261.5 | 291.2 | 17.6 |

A faster paint hid slower recording and export. Keeping separate probes
made both regressions visible. The same split matters in Rozi. In the
[pane experiment](../../design/rendering-benchmarks.md#pane-damage-graphics-and-documents),
scrolling one of sixteen panes fell from 130.6 to 19.5 µs. A fresh capture
of the whole sixteen-pane scene stayed around 1.3 ms.

## Try a smaller cell

A 40-byte prototype saved one sixth of the storage of the 48-byte cell.
Reusable capture went from 45.1 to 48.7 µs. Adding concurrent copies on the
sibling hardware thread widened the gap from 63.9 to 70.1 µs. We kept the
48-byte layout in [that round](../../design/rendering-benchmarks.md#live-rozi-updates-and-list-allocation).
A later [node storage experiment](latency.md#where-memory-went) saved space
in a different part of the tree and exposed a different tradeoff.

## Decide when a frame is complete

Generating bytes is too early to advance the presented state. A failed
flush, discarded epoch or lost host frame breaks the assumption that the
next diff starts from the painted screen. Invalidate the affected state
and recover with a full repaint. A scroll command changes the expected
screen only inside its transaction. Graphics placements need their own
lifetime checks, since repainting an image for a reference comparison
can itself change protocol state.

For a new optimization, compare partial painting with a full paint and
replay the actual stream. Include forced widths and overwriting a wide
glyph's second column. Both the old and new glyph must be covered by
damage. See [verification](../../design/native-renderer.md#verification)
and the [custom effect migration](../../widgets/effects.md#custom-effects).
