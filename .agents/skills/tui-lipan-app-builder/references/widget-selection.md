# Widget Selection

Check for project-local wrapper widgets, re-exports, and theme helpers before reaching for raw tui-lipan widgets. App repos often wrap common panels, lists, inputs, and dialogs.

## Default Selection Heuristics

- Use `List` for most selectable collections.
- Use `Table` for structured records and inspector-like views.
- Use `ComboBox` for searchable single-select.
- Use `MultiSelect` for multi-pick flows.
- Use `SearchPalette` for command-palette style search; wrap it in `Modal` if you want overlay behavior.
- Use `Splitter` for IDE-style shells.
- Use `ScrollView` only when a widget does not already manage its own scrolling.
- Use `ManagedTerminal` as the entry point for terminal widgets.

## Event Payload Gotchas

- `List` callbacks receive `ListEvent`; use `.index`.
- `ComboBoxCommitEvent.index` can be `None` for custom values.
- `FileTree` events include a `PathBuf`; key app logic off paths rather than visible row indices.
- `LogViewEvent` distinguishes visible and source indices.
- `Button::on_click` also covers focused keyboard activation.
- `Hyperlink::on_activate` does not open the URL for you.
- `Input` and `TextArea` cursor positions are byte offsets.

## Check defaults and features

Use `docs/widgets/index.md` for the widget catalog and `docs/widget-defaults.md`
for actual defaults. For example, `HStack` centers children on the cross axis
while `VStack` starts them at the leading edge. Omit setters equal to defaults.
Check `docs/quick-start.md` and the app's dependency features before using a
gated widget.
