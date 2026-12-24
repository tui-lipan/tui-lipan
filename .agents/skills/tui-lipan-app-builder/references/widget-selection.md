# Widget Selection

Check for project-local wrapper widgets, re-exports, and theme helpers before reaching for raw tui-lipan widgets. App repos often wrap common panels, lists, inputs, and dialogs.

## Default Selection Heuristics

- Use `List` for most selectable collections.
- Use `Table` for structured records and inspector-like views.
- Give mutable collections stable, unique `ItemId` values. Use `selected_id` when filtering or sorting can move a record.
- Use `Field` for a label, help and validation feedback. Keep drafts and validation tickets in app state. Use `NumberInput` for numeric drafts and `DateRangePicker` or `TimePicker` for calendar and time values.
- Use `CustomWidget` to draw a leaf with one focus target. Compose existing elements for independently interactive children.
- Use `ComboBox` for searchable single-select.
- Use `MultiSelect` for multi-pick flows.
- Use `CommandPalette` for registered commands and `SearchPalette` for app-provided entries.
- For large `FileTree` views, reuse unchanged directory listings and batch responses.
  Use provided entries and changes to keep demos independent of local files and Git.
- Use `Splitter` for IDE-style shells.
- Use `ScrollView` only when a widget does not already manage its own scrolling.
- Use `ManagedTerminal` as the entry point for terminal widgets.

## Event Payload Gotchas

- `List` callbacks receive `ListEvent`; use `.index`.
- `ComboBoxCommitEvent.index` can be `None` for custom values.
- `FileTree` events include a `PathBuf`; key app logic off paths rather than visible row indices.
- `LogViewEvent` distinguishes visible and source indices. Prefer `entry_id` when following a rolling log buffer.
- `Table::on_select_id` and `Table::on_activate_id` expose row identity. Apply sort and resize requests in the application.
- `Button::on_click` also covers focused keyboard activation.
- `Hyperlink::on_activate` does not open the URL for you.
- `Input` and `TextArea` cursor positions are byte offsets.

## Check defaults and features

Use `docs/widgets/index.md` for the widget catalog and `docs/widget-defaults.md`
for actual defaults. For example, `HStack` centers children on the cross axis
while `VStack` starts them at the leading edge. Omit setters equal to defaults.
Check `docs/quick-start.md` and the app's dependency features before using a
gated widget.
