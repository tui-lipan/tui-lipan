# Native rendering experiments

A key moves the selection by one row. How much work should that take?
The first native renderer made a hosted row update cheaper but nearly
doubled the time to encode one captured row. Later a change that looked
like a 2× speedup turned out to save time in the benchmark driver itself.
These logs follow those results from the first paint to the last byte.

For the numbers, start with the [eight frameworks and twelve renderers](comparison.md).
For application code, see [choosing an update](../perf.md#choose-the-smallest-update).
The [terminal experiments](../terminal/README.md) cover the other direction,
where the `Terminal` widget consumes a child program's output.

The [row reuse investigation](experiments/row-reuse.md) explains why
alternating labels rebuilt matching cells and how we tested the independent
[renderer](https://github.com/tui-lipan/lipan-render). Its
[qualification report](https://github.com/tui-lipan/lipan-render/tree/main/docs/results)
includes the new grid and application runs.

The [mixed-width and pane trials](experiments/mixed-width.md) follow a
Unicode label through a recycled row and a styled log through four terminal
panes. They include raw timings and instructions for repeating the comparison.
The [follow-up](experiments/qualification.md) measures downstream ASCII,
changing log lines and prompt edits, and explains how we bound pane damage.
The [pane profile](experiments/pane-damage.md) counts cell comparisons
and times planning, painting and changed-column discovery separately.

## Experiment logs

1. [From Ratatui to native cells](experiments/foundation.md) follows the
   first regressions, the distinction between changing a cell and sending
   a byte, and a smaller cell that lost under memory pressure.
2. [Painting the visible text](experiments/painting.md) asks why 10,000
   wrapped lines got 64× faster while 20 lines stayed flat. It also covers
   the overlay that vanished between two dirty rows.
3. [Encoding rows and scrolls](experiments/output.md) compares a one-cell
   change, a dense redraw and a scrolling log. Changing one extra character
   invalidates the scroll.
4. [From keypress to visible text](experiments/latency.md) separates
   input routing, terminal writes, validation cost, memory and optional
   executable layout. It explains why rapid and paced keys can give
   different winners.

## Reading the timings

| Question | Timed boundary |
| --- | --- |
| How much work does a component request? | Dispatch through hosted frame acknowledgement |
| How quickly can a grid become terminal output? | Repaint through memory-file flush |
| When can a terminal reconstruct the selection? | Key write through the PTY read completing the text |
| When did the user see it? | Requires a display measurement outside these three tests |

Compare builds within a single experiment. An isolated saving cannot be
added to a later application's speedup. The [historical measurements](../design/rendering-benchmarks.md)
retain the earlier baselines, graphics, document, desktop and cross-platform
runs. The [rendering contracts](../design/native-renderer.md) describe the
invariants that an optimization has to preserve.
