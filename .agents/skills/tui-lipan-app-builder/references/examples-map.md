# Examples Map

Start with local examples, demos, tests, and existing screens in the current workspace. Use the upstream tui-lipan examples below only when the workspace does not already contain a closer match.

Check each example’s required features in the framework’s `Cargo.toml` or `docs/examples.md`.

## Start Here

- Local app entry points and feature demos that already use the same shell or widget family
- `examples/todo.rs` for a practical app with focus chrome, modal confirmation, toasts, and startup loading
- `examples/showcase.rs` for a broad widget tour
- `examples/dashboard.rs` for a multi-panel dashboard shell

## Use Case Guide

- See `examples/on_call.rs` for a live queue with filtering, sorting, diagram inspection and editing.
- See `examples/table_grid.rs` for controlled sort, pinned columns, resizing and an anchored cell editor.
- See `examples/table_pages.rs` for rows fetched on demand from a slow source.
- See `examples/choice_identity.rs` for stable IDs, disabled choices and a separate highlight.
- See `examples/keyboard_workspace.rs` for keyboard drag, resize and shortcut capture.
- See `examples/custom_widget.rs` for a measured cell painter with focus, mouse and keyboard events.
- See `examples/code_editor.rs` and `examples/hex_area.rs` for text and binary editing.

- See `examples/booking_form.rs` for field validation, numeric drafts and calendar controls.
- See `examples/forms.rs` for choices including ComboBox.
- Multi-select flows: `examples/multi_select.rs`
- Search palettes: `examples/search_palette_hub.rs`
- Logs and filtering: `examples/log_viewer.rs`
- Resizable panes: `examples/splitter.rs`
- Markdown editor and preview sync: `examples/markdown_editor_sync.rs`
- Inline mode apps: `examples/inline.rs`, `examples/inline_list_picker.rs`
- File tree plus terminal tooling: `examples/terminal_filetree_devtools.rs`
- Large IDE-style shell: `examples/lazygit.rs`
- Focus routing across panes: `examples/search_lists.rs`
- Rich messaging/chat layout: `examples/messenger.rs`
- Polished home or landing screen composition: `examples/opencode_home.rs`
- Mouse-heavy arcade/game interaction: `examples/whack_a_mole.rs`
