# Developer tools

Design proposal for the [roadmap](../../ROADMAP.md). The
[inspector](../perf.md#inspect-a-widget-and-its-input) is built: it names the
widget at a cell and follows an input to the frame it causes. What is left is
finding and trying widgets outside an app.

## Widget explorer

Extend the [CLI playground](../quick-start.md#try-the-cli) with searchable
examples. Let users change properties, terminal size and theme, then copy
the Rust builder code for the current preview. Compile the displayed code
in tests and compare its output with the preview.

## First test

Find a widget by name, change one property and the theme, and copy the code.
The copied code should compile and draw the same cells as the preview.
