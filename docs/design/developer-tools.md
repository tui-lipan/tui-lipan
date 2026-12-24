# Developer tools

Use the [inspector](../perf.md#inspect-a-widget-and-its-input) to find the
widget at a cell and follow an input through to the frame it causes. Use
[the playground](../quick-start.md#try-the-cli) to try a widget in isolation.

## Widget explorer

Run `lipan playground` to explore 26 widgets across input, data, display,
layout, feedback, tabs and overlays. Press `f`, type `Button` and press Enter.
Edit the label, press Esc to leave the field and press `v` to change the button variant.
Press `t` to try a theme and `s` to constrain the preview size. The size label shows
how much room the preview actually has when space is tight. Press `c` to copy
the builder expression. Paste it into a Rust view with
`use tui_lipan::prelude::*;` in scope.

Try these interactions to see how the builder code changes as you edit.

- Type in `TextArea` and switch between absolute and relative line numbers.
- Open `Select` or toggle several rows in `MultiSelect`.
- Expand a branch in `Tree` or switch `FileTree` to changed files only.
  The sample workspace and Git changes live in memory.
- Edit the title of a `Modal` or `CommandPalette`. Both use
  `OverlayScope::Local` to stay inside the preview.
- Change the query and match mode in `SearchPalette`.

Press Esc to leave a focused preview widget or property input before quitting.
The copied expression leaves application state and message handling to the
caller. Press `g` to read the widget's guide or `/` to search all the bundled
guides offline.

![FileTree preview with Git changes, editable properties and the Rust code for the in-memory workspace](/widget-explorer.png)

## Keeping the code and preview in sync

The [catalog](../../crates/lipan-cli/src/playground/catalog.rs) describes the
editable controls and builds both the preview and the Rust expression.
The [playground tests](../../crates/lipan-cli/src/playground/tests.rs)
capture copies with a private clipboard provider. They compile the snippets
in a cached Cargo project, render them at the preview dimensions and compare
the resulting cells. Separate interaction tests cover search, keyboard focus,
editing and layout at narrow widths.
