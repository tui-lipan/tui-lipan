# Encoding rows and scrolls

[Rendering experiments](../README.md) · [Grid comparison](../comparison.md#twelve-renderers)

## Reduce the bytes before tuning the writer

Moving the cursor after every wide character made a full CJK frame
expensive. The [first output experiments](../../design/rendering-benchmarks.md#terminal-output-optimizations)
grouped adjacent CJK letters and kept explicit positioning after complex
clusters, forced widths and graphics. At 200 × 60, output fell from 67,819
to 18,430 bytes. Sending just the changed color channels took a gradient
from 392,024 to 224,038 bytes. Browser output and recordings also benefited
from shared RGB formatting.

Enabling images exposed a separate cost even with no images on screen.
Skipping image processing on text-only frames took ASCII redraw from
433.9 to 68.0 µs in that run. With an existing Kitty image the time fell
from 458.8 to 226.0 µs. That probe excludes the first image upload.

## Compare runs before walking cells

Batching output in [#684](https://github.com/tui-lipan/tui-lipan/pull/684)
cut dense ASCII from 91.5 to 41.7 µs and CJK from 158.1 to 44.7 µs at
200 × 60 against `e0878f9`. A prepainted gradient stayed near 171 µs.
A one-cell change still spent time discovering everything that stayed put.

[#687](https://github.com/tui-lipan/tui-lipan/pull/687) tracked uniformly
styled ASCII runs. On a recycled buffer the painter can compare bytes
before rewriting cells. The presenter can reuse the same information to
find changes. A ten-pair prototype comparison against the preceding
three patches measured repaint through in-memory output.

| 200 × 60 | Before µs | After µs |
| --- | ---: | ---: |
| One cell | 20.11 | 1.65 |
| Dense ASCII | 41.14 | 29.41 |
| Dense ASCII with direct buffered output | 31.79 | 27.44 |

The tracking cost was one byte per cell and four per row in newly tracked
buffers. Syntax and gradient timings moved less than 1%. A 23-frame cycle
at 192 × 53 reduced dense ASCII from 32.61 to 27.33 µs. This control
matters because alternating just two states can find an entire previous
state waiting in the recycled buffer. The [comparison grids](../comparison.md#twelve-renderers)
alternate two states. A stream of unique text can reuse less.

## Verify the shift before scrolling

A log moves one row under a fixed header and above a fixed footer. Sending
the entire log wastes bandwidth. [#692](https://github.com/tui-lipan/tui-lipan/pull/692)
checks the text and style of **every retained row** before sending a
terminal scroll and repainting the exposed row. This path requires a
fullscreen Unix draw with tracked ASCII, enough changed columns and no
active image placements or per-cell protocol actions. Widget-directed
scrolling remains available separately.

Ten paired blocks measured the key write through the synchronized output
close. The control changed one additional character in the shifted area.

| Log movement | Before µs | After µs | Before bytes/key | After bytes/key |
| --- | ---: | ---: | ---: | ---: |
| 80 × 24 | 27.88 | 17.40 | 1,797 | 144 |
| 200 × 60 | 108.98 | 39.29 | 12,419 | 264 |
| 200 × 60 with an extra edit | 110.67 | 107.24 | 12,418 | 12,407 |

All 1,440 timed shifts used scrolling. All 1,440 edited shifts took the
normal diff. Across sizes and warmups, libvterm reconstructed the expected
text on 6,840 screens. Losing a frame invalidates the scroll assumption
just like [other presentation state](foundation.md#decide-when-a-frame-is-complete).

## Account for the next frame

[#695](https://github.com/tui-lipan/tui-lipan/pull/695) allows Unix fullscreen
output to retain a safe foreground across successful frames and shorten
hidden cursor moves. The rapid list update used 28.56 bytes per key, down
from 54.56. The standalone grid driver starts with fresh presentation
state, so it cannot measure that saving.

The [terminal widget parser changes](https://github.com/tui-lipan/tui-lipan/pull/686)
work on incoming control sequences. The grid timer ends before a terminal
interprets the bytes. See the [emulation logs](../../terminal/README.md)
for that side of the pipeline.
