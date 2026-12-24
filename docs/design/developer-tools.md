# Developer tools

Use the [inspector](../perf.md#inspect-a-widget-and-its-input) to find the
widget at a cell and follow an input through to the frame it causes. Use
[the playground](../quick-start.md#try-the-cli) to try a widget in isolation.

## Widget explorer

Run `lipan playground` to explore 26 widgets across input, data, display,
layout, feedback, tabs and overlays — including `TextArea`, `Select`,
`MultiSelect`, `Tree`, `FileTree`, `Modal`, `CommandPalette` and
`SearchPalette`. Press `f`, type `Button` and press Enter. Edit the label,
press Esc to leave the field and press `v` to change the button variant. Press
`t` to try a theme and `s` to constrain the preview size. The size label shows
how much room the preview actually has when space is tight. Press `c` to copy
the builder expression. Paste it into a Rust view with
`use tui_lipan::prelude::*;` in scope.

The preview shows the current properties and theme. Overlay previews (`Modal`
and `CommandPalette`) render inside the bounded stage with
`OverlayScope::Local` so they never hijack the viewport or steal keyboard
focus, while `Select` stays closed until activated. `FileTree` runs strictly
in memory using `FileTreeEntrySource::provided` and
`FileTreeChangeSource::provided`, never reading the local filesystem or Git.
Press Esc to leave a focused preview widget or property input before quitting.
The copied expression leaves application state and message handling to the
caller. Press `g` to read the widget's guide or `/` to search all the bundled
guides offline.

![A Table preview in the Dracula theme with editable properties and matching Rust builder code](/widget-explorer.png)

## Keeping the code and preview in sync

The [catalog](../../crates/lipan-cli/src/playground/catalog.rs) describes the
editable controls and builds both the preview and the Rust expression.
The [playground tests](../../crates/lipan-cli/src/playground/tests.rs)
capture copies with a private clipboard provider. They compile the snippets
in a cached Cargo project, render them at the preview dimensions and compare
the resulting cells. Separate interaction tests cover search, keyboard focus,
editing and layout at narrow widths.
