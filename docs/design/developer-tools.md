# Developer tools

Design proposal for the [roadmap](../../ROADMAP.md). The goal is to answer
two questions from a running app. Which widget handled this input? Where did
the time go before the next frame appeared?

## Widget explorer

Extend the [CLI playground](../quick-start.md#try-the-cli) with searchable
examples. Let users change properties, terminal size and theme, then copy
the Rust builder code for the current preview. Compile the displayed code
in tests and compare its output with the preview.

## Inspector

Start with the existing [DevTools timings](../perf.md#view-timings-and-tracing).
Selecting a cell should reveal its owning widget, bounds, clip, focus path
and the handler that received the event. Use the same geometry as input
routing. Keep renderer internals private.

Connect each input to component updates, layout and paint. Distinguish time
waiting for a command from time spent drawing. Collect detailed traces only
while inspection is enabled and omit sensitive values.

## First test

Inspect a clipped table under a modal. The inspector should identify the
modal as the input target. Dismiss it, resize the terminal and check that
the inspector follows the newly visible cell. Measure the same interaction
with inspection disabled to check the cost of the instrumentation.
