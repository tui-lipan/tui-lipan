# Event & Callback Reference

Every widget callback has a specific payload type. This document lists all callback signatures
and event struct fields so you never need to read source code to wire up handlers.

---

## Core Types

### `Callback<T>`

All event handlers use `Callback<T>`. Create them via `ctx.link().callback(...)`:

```rust
// Map event to message:
ctx.link().callback(|e: ListEvent| Msg::Select(e.index))

// Ignore event payload:
ctx.link().callback(|_| Msg::DoSomething)

// Direct message constructor (when Msg variant takes the same type):
ctx.link().callback(Msg::TextChanged)  // Msg::TextChanged(String)
```

### `KeyHandler`

Used for `on_key` props. Created via `ctx.link().key_handler(...)`:

```rust
ctx.link().key_handler(|key: KeyEvent| {
    match key.code {
        KeyCode::Enter => Some(Msg::Submit),
        _ => None,  // None = unhandled, key bubbles
    }
})
```

`Some` **consumes** the key: it never reaches the widget's own behavior, focus traversal, app
commands, or framework bindings. A catch-all handler therefore locks the keyboard out of the
rest of the app:

```rust
// Wrong: swallows Tab, Ctrl-Q, and every other binding.
ctx.link().key_handler(|key| Some(Msg::Key(key)))
```

To watch keys without consuming them, use `key_observer`. It delivers the same message but
always reports the key unhandled:

```rust
// Right: sees every key, steals none.
ctx.link().key_observer(|key| Some(Msg::Key(key)))
```

Reach for a consuming catch-all only where the widget genuinely owns every key, such as
terminal passthrough (`examples/terminal_copy_mode.rs`).

---

### MCP approval

With the Unix `mcp` feature, `McpPolicy::approve_with` receives a borrowed
`McpRequest` with the resolved automation `id`, accessible `name`, `role`,
semantic `action` and optional replacement `text`. Return an
[`McpDecision`](automation.md#live-mcp) before the widget callback runs.

## Event Structs

Event structs the framework passes to your callbacks are `#[non_exhaustive]`: read their fields,
and add `..` to struct patterns (`|DropEvent { local_y, .. }|`). New fields can then be added
without a source-breaking release. Build a `KeyEvent` with `KeyEvent::new`. `MouseEvent` is the
exception: apps build it to drive `TestBackend` and custom backends, so it stays constructible.

### `ChoiceEvent`

`ChoiceEvent { id: Option<ItemId>, index: usize }` reports the current source
position together with the app-supplied ID. String-only options have no ID.
ID callbacks can coexist with the original index callbacks.

### `DocumentClickEvent`

`DocumentView::on_click` reports the zero-based `source_line: usize` and
`link: Option<Arc<str>>`. A resolved image preview and its label both report the
image destination. Unresolved labels remain clickable. `on_context_menu` pairs
the same event with the mouse event. `on_select` reports the selected text
through `DocumentSelectEvent::selected_text`, including image labels once.
In [reflowed prose](hosting.md#reflowing-document-prose), dragging selects
whole graphemes and autoscroll follows the displayed row.

### `ListEvent`

Emitted by: `List::on_select`, `List::on_activate`, `List::on_ctrl_activate`, `List::on_item_click`

```rust
pub struct ListEvent {
    pub index: usize,   // Selected/activated item index
    pub mods: KeyMods,  // Modifiers held during the click; empty when a key caused the event
    pub clicks: u8,     // 2 for a double-click's second click, 1 for any other; 0 for a key
}
```

### `ListHoverEvent`

Emitted by: `List::on_hover`, once as the pointer enters a row and once as it leaves. A move
between rows reports the old row leaving first. Composed rows count the row's interactive
children as part of it.

```rust
pub struct ListHoverEvent {
    pub index: usize,   // Row index, headers and spacers included
    pub hovered: bool,  // Entered (true) or left (false)
}
```

### Table events

Existing `TableEvent` callbacks receive the zero-based row `index`.
The [controlled grid](widgets/data.md#controlled-data-grid) offers these additional payloads.

| Event | Fields |
|-------|--------|
| `TableRowEvent` | `index: usize`, `id: Option<ItemId>` |
| `TableCellEvent` | `row: TableRowEvent`, `column: usize`, `column_id: ItemId`, `value: Arc<str>`, `bounds: Rect` |
| `TableHeaderEvent` | `column: usize`, `column_id: ItemId`, `sort: Option<TableSort>` |
| `TableResizeEvent` | `column: usize`, `column_id: ItemId`, `width: u16` |
| `TablePageRequest` | `rows() -> Range<usize>` |

`bounds` covers the portion visible in the table when input arrived. It can be
empty for a keyboard move pending reveal. `width` is measured in terminal cells
and respects the column's minimum and maximum.

### Context-menu requests

`on_context_menu` is an opt-in callback. The application builds and opens its own
`ContextMenu` or `Popover`. Item-aware callbacks receive `(event, MouseEvent)`;
the first value identifies the item under the pointer and the second supplies
the popup anchor in terminal content coordinates, modifiers, and button press.

| Widget | Callback payload |
|--------|------------------|
| `List`, `MultiSelect` | `(ListEvent, MouseEvent)` |
| `SearchPalette` | `(SearchEvent<T>, MouseEvent)` |
| `Tree` | `(TreeEvent, MouseEvent)` |
| `FileTree` | `(FileTreeEvent, MouseEvent)` |
| `Table` | `(TableEvent, MouseEvent)` |
| `LogView` | `(LogViewEvent, MouseEvent)` |
| `Tabs`, `DraggableTabBar` | `(Option<usize>, MouseEvent)` |
| `DocumentView` | `(DocumentClickEvent, MouseEvent)` |
| `DiffView` | `(DiffLineClickEvent, MouseEvent)` |
| `Graph` | `(GraphNodeEvent, MouseEvent)` |
| `Flowchart` | `(FlowchartItemEvent, MouseEvent)` |
| `SequenceDiagram` | `(SequenceItemEvent, MouseEvent)` |
| `Input`, `TextArea`, `Terminal`, `ManagedTerminal` | `MouseEvent` |
| `MouseRegion` | `MouseRegionEvent` |

Use `on_context_menu_id` to capture a stable target when a menu action may run
after a sort or refresh. It receives the same `MouseEvent` paired with a
`ChoiceEvent` on `List`, a `TableRowEvent` on `Table` or an `Option<TabIdEvent>`
on either tab strip. Row IDs are optional. A strip reports `None` for blank
space or chrome. On a tab without a unique ID, the positional callback still
runs if present. Otherwise the press can reach a parent menu. Both menu callbacks can
coexist. Look up the captured ID again before acting in case the item was removed.

Right-clicking preserves focus, selection, expansion, checked items, and editor
carets. The nearest accepting handler owns the full gesture, including drag and
release, even if it opens a popup or removes the clicked widget. This prevents
release from activating the popup or reaching PTY/clipboard handling. Without a
handler, existing forwarding and clipboard behavior continues. Terminal views can opt into
[application-first routing](widgets/terminal.md) when a child requests mouse reporting.

Data-row callbacks exclude non-selectable rows, headers, borders, padding,
scroll indicators, scrollbar tracks, standalone scrollbar gaps, and empty rows. These
rejected coordinates remain transparent to a lower context-menu handler in
passthrough layers and non-capturing overlays. Editor and terminal menu requests
likewise exclude their border, padding and scrollbar areas.
Tab callbacks report `None` on unused strip space or chrome without switching
the active tab. Document and diff callbacks resolve the clicked source position
through wrapping and scrolling. Diff menus also accept the source-line gutter;
separators and synthetic wrap-padding rows have no source target. Diagram callbacks
exclude empty canvas cells. A context-menu callback alone does not request a
hand cursor in Interactive pointer mode. Adding a context menu also preserves
ordinary left-click routing and does not advertise a semantic `Click` action by itself.
For example, a context-menu-only diagram inside `MouseRegion::on_click` still lets
left clicks reach that enclosing region, while right clicks target the diagram item. A
right-only menu or drag handler also leaves middle-button picking unchanged, including
through passthrough layers and overlays. A middle-click-only region likewise does not
block a right-button target in a lower passthrough layer. A right-drag-only region
also lets a lower menu receive the right press when its required modifiers are
absent. A region with its own context-menu callback still accepts that press
regardless of its drag modifier requirement.

For a menu applying to an entire panel, wrap it with
`MouseRegion::on_context_menu`. It provides local coordinates and target size
without needing a widget-specific callback.

For example, keep the popup's file path and anchor in application state:

```rust,ignore
FileTree::new("/repo").on_context_menu(ctx.link().callback(
    |(file, mouse): (FileTreeEvent, MouseEvent)| Message::OpenFileMenu {
        path: file.path,
        anchor: (mouse.x, mouse.y),
    },
))
```

### `FileTreeEntryRequest`

Emitted by: `FileTree::on_entry_request` when an expanded directory is absent from
`FileTreeEntrySource::Provided`.

```rust
pub struct FileTreeEntryRequest {
    pub path: Arc<str>, // Full directory path to list asynchronously
}
```

The callback should start application work through a `Command`. Deliver the result by rebuilding
the widget with a matching `FileTreeDirectoryListing`; the widget displays its loading row while
the path remains absent.

### `ProgressEvent`

A draggable [ProgressBar](widgets/feedback.md#progressbar) sends its normalized
value in `event.progress` through `on_change`. The field is an `f64` from
`0.0` to `1.0`, regardless of how the percentage is formatted.
Use `on_click` to read pointer coordinates and modifiers.

### `CheckboxEvent`

Emitted by: `Checkbox::on_toggle`

```rust
pub struct CheckboxEvent {
    pub state: CheckboxState,  // New state after toggle
}
```

### `SegmentedEvent`

`SegmentedControl::on_highlight` reports keyboard moves before automatic
selection. When a manual preview loses focus, it reports the fallback choice
only if one exists and the highlight changes. App-driven resets are silent.
Click, Enter and Space emit only `on_select`. Both callbacks carry
`id: Option<ItemId>`, `index: usize` and the full `label: Arc<str>`.

### `RadioEvent`

Emitted by: `Radio::on_select`

```rust
pub struct RadioEvent {
    pub id: Option<ItemId>,
    pub index: usize,       // Selected option index
    pub label: Arc<str>,    // Selected option label
}
```

### `SelectEvent`

Emitted by: `Select::on_select`

```rust
pub struct SelectEvent {
    pub id: Option<ItemId>,
    pub index: usize,       // Selected option index
    pub label: Arc<str>,    // Selected option label
}
```

### `TabsEvent`

`Tabs::on_select`, `DraggableTabBar::on_select`, `VStack::on_tab_change` and
`Frame::on_tab_change` emit this event.

```rust
pub struct TabsEvent {
    pub index: usize,  // Newly selected tab index
}
```

### Identified tabs and accordion sections

Import these non-exhaustive event types from `tui_lipan`. Each identified
callback reports the unique source ID at interaction time. The corresponding
index callback still fires if both are registered.

| Event | Fields | Callback |
|---|---|---|
| `TabIdEvent` | `id: ItemId`, `index: usize` | Both strips' `on_select_id`, draggable `on_close_id` and `on_action_id` |
| `DraggableTabReorderIdEvent` | `id: ItemId`, `reorder: DraggableTabReorderEvent` | `on_reorder_id` |
| `DraggableTabTransferIdEvent` | `id: ItemId`, `transfer: DraggableTabTransferEvent` | `on_transfer_id` |
| `AccordionExpansionEvent` | `id: ItemId`, `index: usize`, `next: AccordionExpansion` | `on_expansion` with controlled expansion. Legacy `on_toggle` receives `usize` |

### `LogViewEvent`

`on_select` and `on_activate` receive the displayed `entry: LogEntry`,
`visible_index: usize`, `source_index: usize` and `entry_id: Option<LogEntryId>`.
`on_context_menu` pairs the same event with a `MouseEvent`.
A buffer-backed ID contains `generation: usize` and `number: u64`.
See [stream updates](widgets/data.md#streaming-and-events).

### `ScrollEvent`

Emitted by: `ScrollView::on_scroll` (including reconcile-time sync when the controlled offset differs), `DocumentView::on_scroll`, `TextArea::on_scroll`

```rust
pub struct ScrollEvent {
    pub offset: usize,           // New scroll offset (row index)
    pub metrics: ScrollMetrics,   // Viewport metrics
    pub source_line: Option<usize>, // Zero-based source line at `offset` (DocumentView, TextArea)
}

pub struct ScrollMetrics {
    pub len: usize,       // Total scrollable rows
    pub visible: usize,   // Number of visible rows
    pub max_offset: usize, // Maximum scroll offset
}
```

### `ScrollViewportEvent`

Emitted by: `ScrollView::on_viewport_change` after layout/reconcile when the
visible immediate-child snapshot changes. This includes scrolling, resize,
wrapping, content changes, and child insertion/removal.

```rust
pub struct ScrollViewportEvent {
    pub offset: usize,
    pub metrics: ScrollMetrics,
    pub viewport_width: u16,
    pub children_len: usize,
    pub first_visible_index: Option<usize>,
    pub last_visible_index: Option<usize>,
    pub visible: Vec<ScrollVisibleChild>,
    pub entered: Vec<ScrollVisibleChild>,
    pub exited: Vec<ScrollExitedChild>,
    pub top_indicator: bool,
    pub bottom_indicator: bool,
    pub bottom_count: usize,
}

pub struct ScrollVisibleChild {
    pub index: usize,
    pub key: Option<Key>,
    pub content_rect: Rect,
    pub viewport_rect: Rect,
    pub visible_rect: Rect,
    pub visible_height: u16,
    pub clipped_above: u16,
    pub clipped_below: u16,
    pub visibility: ScrollChildVisibility,
}

pub struct ScrollExitedChild {
    pub child: ScrollVisibleChild, // Last visible snapshot
    pub direction: ScrollChildExitDirection,
}

pub enum ScrollChildVisibility {
    FullyVisible,
    PartiallyVisible,
}

pub enum ScrollChildExitDirection {
    Above,
    Below,
    Removed,
}
```

The API tracks immediate `ScrollView` children, not arbitrary descendants. Put
stable keys on immediate row children when you need reliable `entered` / `exited`
diffs across insertion and removal. `entered` and `exited` are identity-based:
children that stay visible but change from full to partial visibility, or vice
versa, remain in `visible` rather than appearing in either diff list.
`content_rect` is relative to the start of the scroll content. Its `y` coordinate
saturates at 32,767 because `Rect` uses signed 16-bit cell coordinates.
Scrolling and `metrics.len` use `usize` and continue past that point.
`viewport_rect` is relative to the child viewport after offset and indicator
rows. Use `event.offset.saturating_add_signed(child.viewport_rect.y as isize)`
to recover the logical start of a visible row in long lists.
`visible_rect` gives the clipped portion within that viewport.

### `PanEvent`

```rust
pub struct PanEvent {
    pub x: i32,
    pub y: i32,
    pub metrics: PanMetrics,
}

pub struct PanMetrics {
    pub content_w: u16,
    pub content_h: u16,
    pub viewport_w: u16,
    pub viewport_h: u16,
    pub max_x: i32,
    pub max_y: i32,
}
```

### `DiffScrollEvent` *(feature `diff-view`)*

Emitted by: `DiffView::on_scroll`

```rust
pub struct DiffScrollEvent {
    pub pane: DiffPane,      // Which pane emitted the event
    pub scroll: ScrollEvent, // Underlying scroll payload
    pub anchor: Option<DiffLineAnchor>, // Source line at the top; survives mode and width changes
}

pub enum DiffPane {
    Left,
    Right,
    Unified,
}
```

### `DiffLineClickEvent` *(feature `diff-view`)*

Emitted by: `DiffView::on_line_click`

```rust
pub struct DiffLineClickEvent {
    pub pane: DiffPane,
    pub anchor: DiffLineAnchor,
    pub logical_line: usize, // zero-based rendered row before soft wrapping
    pub mods: KeyMods,       // modifiers held for the click
}

pub struct DiffLineAnchor {
    pub old_line: Option<usize>, // git-style 1-based source line
    pub new_line: Option<usize>, // git-style 1-based source line
    pub hunk_index: Option<usize>, // zero-based parsed patch hunk, when present
    pub preferred_side: DiffLineSide,
}

pub struct DiffLineRange {
    pub start: DiffLineAnchor, // inclusive
    pub end: DiffLineAnchor,   // inclusive
}
```

The anchor identifies the complete aligned row, so split-pane events from the
left and right carry the same anchor and differ only in `pane`. Pass
`DiffLineRange::single(event.anchor)` to `DiffInlineBlock::after_range(...)` to
insert a full-width editor or review control immediately after that row.
`hunk_index` disambiguates repeated old/new line numbers in multi-file patch
input, while `preferred_side` keeps split replacements attached to the clicked
old/new half in unified mode.

### `DiffLineRangeEvent` *(feature `diff-view`)*

Emitted by: `DiffView::on_line_range_select`

```rust
pub struct DiffLineRangeEvent {
    pub pane: DiffPane,
    pub range: DiffLineRange,       // inclusive, source ordered
    pub start_logical_line: usize,  // zero-based
    pub end_logical_line: usize,    // zero-based
}
```

Plain left-button dragging in a diff line-number gutter emits one event on
release. During the drag, the active pane previews the inclusive range across
both gutter and content cells with `DiffView::line_range_style`. The drag must
remain in one split pane and one patch hunk. Content-area dragging remains text
selection, and a gutter click without dragging continues to emit
`DiffLineClickEvent`.

### `DiffContextSeparatorEvent` *(feature `diff-view`)*

Emitted by: `DiffView::on_context_separator_click`

```rust
pub struct DiffContextSeparatorEvent {
    pub pane: DiffPane,
    pub range: DiffContextRange,
    pub hidden_lines: usize,
    pub direction: DiffContextSeparatorDirection,
    pub expand_lines: usize,
}

impl DiffContextSeparatorEvent {
    pub fn next_expansion(&self, current: Option<&DiffContextExpansion>) -> DiffContextExpansion;
    pub fn next_expansion_by(
        &self,
        current: Option<&DiffContextExpansion>,
        step: usize,
    ) -> DiffContextExpansion;
}

pub struct DiffContextExpansion {
    pub range: DiffContextRange,
    pub lines_revealed: usize,
}

pub struct DiffContextRange {
    pub old_start: Option<usize>, // 1-based, inclusive
    pub old_end: Option<usize>,   // 1-based, inclusive
    pub new_start: Option<usize>, // 1-based, inclusive
    pub new_end: Option<usize>,   // 1-based, inclusive
}
```

### `MouseEvent`

Emitted by: `Button::on_click`, `List::on_click`, `FrameLabel::on_click`

```rust
pub struct MouseEvent {
    pub x: u16,            // Terminal content-space X
    pub y: u16,            // Terminal content-space Y
    pub kind: MouseKind,   // Down, Up, Drag, ScrollUp, ScrollDown, ...
    pub mods: KeyMods,     // Modifier keys held
}
```

In inline mode, tui-lipan removes the viewport's terminal-row offset before delivering the event.

`MouseButton` is `Left`, `Right`, `Middle`, `Back`, `Forward`, `Button10` or `Button11`. Terminals
number the last four 8 to 11. `MouseButton` and `MouseKind` can gain variants, so match them with a
wildcard arm. No widget acts on the side and extra buttons: they reach the program of a
mouse-tracking terminal, and commands with [mouse shortcuts](keybindings.md#mouse-shortcuts).

### Pointer hover and typing

A key press, text input or paste clears pointer hover and hover-only tooltips
by default. Use `App::new().dismiss_hover_on_key(false)` to keep them active.
[Keyboard focus visibility](focus.md#focus-visibility) is independent of hover.
A stationary pointer stays quiet across redraws until it moves, clicks or scrolls.
`Context::last_mouse()` still reports the physical position for shortcuts. An active
mouse gesture keeps its target, and modifier changes alone do not dismiss hover.

### `GraphNodeEvent`

Emitted by: `Graph::on_node_click`, `Graph::on_node_hover`,
`Graph::on_node_focus`, `Graph::on_node_activate`

```rust
pub struct GraphNodeEvent {
    pub path: GraphNodePath, // Child-index path from root to node
    pub label: Arc<str>,     // Node label
}

pub struct GraphNodePath(...);

impl GraphNodePath {
    pub fn root() -> Self;
    pub fn from_segments(segments: impl IntoIterator<Item = usize>) -> Self;
    pub fn segments(&self) -> &[usize];
}
```

### `StateNodeEvent`

`StateDiagram::on_state_focus` reports cursor changes. Enter and Space emit
`on_state_activate`. Both callbacks receive a `StateNodeEvent` with `id: Arc<str>`,
`label: Arc<str>` and `kind: StateKind`, including for pseudo-states.

### `SequenceItemEvent`

Emitted by: `SequenceDiagram::on_item_click`, `SequenceDiagram::on_item_hover`,
`SequenceDiagram::on_item_focus` and `SequenceDiagram::on_item_activate`

```rust
pub struct SequenceItemEvent {
    pub path: SequenceItemPath, // Which rendered diagram item was targeted
    pub label: Arc<str>,        // Display label for the targeted item
}

pub enum SequenceItemPath {
    Message(usize),     // Index into the rendered message list
    SelfMessage(usize), // Index into the same rendered message list
    Participant(usize), // Index into rendered participants
    Note(usize),        // Index into rendered notes
    Fragment(usize),    // Index into rendered fragments
    Divider(usize),     // Index into rendered dividers
}
```

Use `SequenceItemPath` when you need stable item-type dispatch in your update
logic. `Message` and `SelfMessage` share the rendered message-list index;
other variants index into their corresponding rendered item lists. Parser- or
app-owned IDs should be tracked separately when diagrams are rebuilt from
external data.

### Flowchart events

Emitted by: `Flowchart::on_node_click`, `Flowchart::on_edge_click`,
`Flowchart::on_subgraph_click` and their `*_hover` siblings.
`on_node_focus` and `on_node_activate` also receive `FlowchartNodeEvent`.

```rust
pub struct FlowchartNodeEvent {
    pub id: FlowchartNodeId,
    pub label: Arc<str>,
}

pub struct FlowchartEdgeEvent {
    pub from: FlowchartNodeId,
    pub to: FlowchartNodeId,
    pub label: Option<Arc<str>>,
}

pub struct FlowchartSubgraphEvent {
    pub id: FlowchartNodeId,
    pub label: Arc<str>,
}

pub enum FlowchartItemPath {
    Node(FlowchartNodeId),
    Edge(usize),
    Subgraph(FlowchartNodeId),
}
```

### `SplitterResizeEvent`

`Splitter::on_resize_live` and `Splitter::on_resize` receive the optional
`split_id: Option<Arc<str>>` and normalized `weights: Vec<f32>` in pane order.
An effective keyboard resize or reset sends live then final. A pointer drag
sends live changes as the handle moves and a final event on release.

### Drag And Drop Events

Emitted by: `DragSource`, `DropTarget`. Drags from other applications through the host terminal
are covered in [Drag and drop](drag-and-drop.md). When the host has handled
negotiation, the root receives [direct drops](drag-and-drop.md#direct-drops).

Keyboard activation uses the source center for the start and the destination
center for over and drop. Use `event.insertion(DragSlotAxis::Vertical)` for a
row or `Horizontal` for a column to honor the keyboard side and pointer position.
See [keyboard pickup](widgets/input.md#dragsource) for the callback order.

```rust
pub struct DragStartEvent {
    pub x: u16,            // Terminal-space X where the drag activated (threshold exceeded)
    pub y: u16,            // Terminal-space Y where the drag activated
    pub from_x: u16,       // Terminal-space X of the press that began the drag
    pub from_y: u16,       // Terminal-space Y of the press that began the drag
    pub from_local_x: u16, // Press X relative to the drag source
    pub from_local_y: u16, // Press Y relative to the drag source
}

pub struct DragOverEvent {
    pub x: u16,            // Terminal-space X
    pub y: u16,            // Terminal-space Y
    pub local_x: u16,      // X relative to the drop target left edge
    pub local_y: u16,      // Y relative to the drop target top edge
    pub local_width: u16,  // Drop target width in cells
    pub local_height: u16, // Drop target height in cells
    pub keyboard_insertion: Option<DropInsertion>, // None for pointer input
    pub payload: Arc<dyn DragPayload>,
}

pub struct DropEvent {
    pub x: u16,            // Terminal-space X
    pub y: u16,            // Terminal-space Y
    pub local_x: u16,      // X relative to the drop target left edge
    pub local_y: u16,      // Y relative to the drop target top edge
    pub local_width: u16,  // Drop target width in cells
    pub local_height: u16, // Drop target height in cells
    pub keyboard_insertion: Option<DropInsertion>, // None for pointer input
    pub payload: Arc<dyn DragPayload>,
}
```

### `HyperlinkEvent`

Emitted by: `Hyperlink::on_activate`

```rust
pub struct HyperlinkEvent {
    pub label: Arc<str>,         // Link label
    pub href: Option<Arc<str>>,  // Optional destination URL
}
```

### Managed terminal lifecycle

`ManagedTerminal::on_handle` delivers a [`ManagedTerminalHandle`](widgets/terminal.md#manual-start-and-restart)
once per mount. Store it on the UI thread to call `start()` and `restart()`.
`ManagedTerminal::on_status` reports [`ManagedTerminalStatus`](enums.md#managedterminalstatus)
for the current launch only. A manual mount stays silent until a launch begins.
There is no synthetic exit on replacement or unmount.

### `TerminalLinkEvent`

Emitted by: `Terminal::on_link_activate`, `Terminal::on_link_hover` (as `Option<TerminalLinkEvent>`),
`ManagedTerminal::on_link_activate`, `ManagedTerminal::on_link_hover`

```rust
pub struct TerminalLinkEvent {
    pub uri: Arc<str>,            // OSC 8 destination, URL, path as shown, or custom match text
    pub kind: TerminalLinkKind,   // Hyperlink, Url, Path, or Custom(u16)
    pub row: usize,               // Visible viewport row
    pub col: usize,               // Display column
}
```

Both callbacks are opt-in and default to Ctrl through `link_activation_mods(KeyMods::CTRL)`.
`on_link_hover` fires only when the hovered link changes (`Some(event)` on enter or switch, `None`
on leave). Paths activate only with `link_paths(TerminalPathFilter)` and only when the filter
accepts them; a `Path` event's `uri` keeps any `:line[:column]` suffix. Custom matchers registered
with `link_pattern` / `link_patterns` report `TerminalLinkKind::Custom(tag)`. The application owns
link policy and opening.

### `PaintedFrame`

Emitted by: `Context::observe_painted_frames`, after every paint while the returned
`PaintSubscription` is alive. See
[Observing every painted frame](testing.md#observing-every-painted-frame).

```rust
pub struct PaintedFrame {
    pub frame: Arc<CapturedFrame>, // Shared by every subscriber of the paint; Send
    pub painted_at: Instant,       // Runtime clock time of the paint
    pub sequence: u64,             // Delivered paints so far, starting at 1
}
```

### `MouseMoveEvent`

`MouseRegion::on_mouse_move` and `CustomWidget::on_mouse_move` emit this event.

```rust
pub struct MouseMoveEvent {
    pub x: u16,          // Terminal-space X
    pub y: u16,          // Terminal-space Y
    pub local_x: u16,    // Relative to target rect
    pub local_y: u16,    // Relative to target rect
    pub target_w: u16,   // Target width
    pub target_h: u16,   // Target height
    pub mods: KeyMods,   // Modifier keys held
}
```

### `MouseRegionEvent`

Emitted by: `MouseRegion::on_click`, `MouseRegion::on_mouse_down`, `MouseRegion::on_mouse_up`,
`MouseRegion::on_context_menu`, `MouseRegion::on_middle_click`

`CustomWidget` also emits this event for `on_click`, `on_mouse_down` and `on_mouse_up`.

`kind` is the raw event that triggered the callback: `Down(Left)` for `on_mouse_down`,
`Up(Left)` for `on_mouse_up` and `on_click` (a click completes on release), and
`Down(Right)` for `on_context_menu`, and `Down(Middle)` for `on_middle_click`.

```rust
pub struct MouseRegionEvent {
    pub x: u16,          // Terminal-space X
    pub y: u16,          // Terminal-space Y
    pub local_x: u16,    // Relative to target rect
    pub local_y: u16,    // Relative to target rect
    pub target_w: u16,   // Target width
    pub target_h: u16,   // Target height
    pub kind: MouseKind, // Button and press/release
    pub mods: KeyMods,   // Modifier keys held
}
```

### `MouseDragEvent`

Emitted by: `MouseRegion::on_drag_start`, `MouseRegion::on_drag`,
`MouseRegion::on_drag_end`, `MouseRegion::on_right_drag_start`,
`MouseRegion::on_right_drag`, `MouseRegion::on_right_drag_end`

```rust
pub struct MouseDragEvent {
    pub from_x: u16,       // Terminal-space drag origin X
    pub from_y: u16,       // Terminal-space drag origin Y
    pub from_local_x: u16, // Origin X relative to MouseRegion rect
    pub from_local_y: u16, // Origin Y relative to MouseRegion rect
    pub x: u16,            // Current terminal-space X
    pub y: u16,            // Current terminal-space Y
    pub local_x: u16,      // Current X relative to MouseRegion rect
    pub local_y: u16,      // Current Y relative to MouseRegion rect
    pub delta_x: i16,      // X delta since previous drag tick
    pub delta_y: i16,      // Y delta since previous drag tick
    pub target_w: u16,     // MouseRegion width
    pub target_h: u16,     // MouseRegion height
    pub mods: KeyMods,     // Modifier keys held
}
```

### `KeyEvent`

Emitted by: `Component::on_key`, `KeyHandler`

```rust
pub struct KeyEvent {
    pub code: KeyCode,                  // Char('a'), Enter, Esc, Tab, F(1), Up, CapsLock, Modifier(..), ...
    pub mods: KeyMods,                  // ctrl, alt, shift, super_key, hyper, meta
    pub kind: KeyEventKind,             // Press, Repeat, Release
    pub physical: Option<PhysicalKey>,  // where the key is, whatever the layout (KeyA, Numpad5, ...)
    pub unshifted: Option<char>,        // what it types without Shift, when that differs from `code`
    pub text: KeyText,                  // what it typed, Shift and dead keys applied; empty for shortcuts
    pub sides: ModifierSides,           // which side of each held modifier, when known
    pub locks: KeyLocks,                // caps_lock, num_lock
}
```

Build one with `KeyEvent::new(code, mods)` (a press with nothing else known) and the `with_*`
methods. `code` is what the key means in the active layout with Shift applied, so `Shift+1` on a US
layout is `Char('!')`; a keypad key has the code of what it types or does, and its `physical` key
tells it came from the keypad. Use `physical` for shortcuts that depend on where a key is (`WASD`),
not on what it types.

Focus, key handlers and shortcuts see presses and repeats of text, editing, navigation and function
keys (`KeyEvent::is_dispatched`). Releases, modifiers and lock keys on their own, and system and media
keys reach only a focused terminal pane, whose program gets them when it asked for them, and a
`Terminal::on_key` handler made with `KeyHandler::every_key_event`. A release of a key whose press
ran a shortcut stays with the shortcut. A key that typed text no key code names, such as a composed
`e` with an accent, is typed like `HostEvent::Text`. Sides and locks never change what a shortcut matches: `is_with` compares
`code` and `mods` only.

What a host fills in depends on it. A desktop window reports everything. A terminal reports kinds,
lock states and keypad keys when it speaks the Kitty keyboard protocol, and never the physical key
otherwise, nor sides except while modifier reporting is on: enable
`ctx.set_modifier_key_reporting(true)` while an overlay needs physical modifier identity, then
disable it on close. Unix inline surfaces ignore the request until their reader supports associated
text. Focus loss and reporting-mode changes clear the tracked sides. Reporting can pause while Shift
is held so the host's Shift+drag selection survives; see [Components](components.md).
`key.left_alt_arrow()` maps left Alt+h/j/k/l to arrow codes, with no other modifiers. Generic
`KeyBinding` strings such as `alt-j` match either side. When the host reports an unshifted
character, both shortcut matching and recording use it for Shift chords. On a US layout,
Alt+Shift+/ matches `alt-shift-/`. Text input still receives the shifted character.

Common pitfall: matching only `key.code` ignores modifiers. For example, `Ctrl+S` and `S`
share the same `code`, so prefer key helpers that check both code and modifier state.

```rust
ctx.link().key_handler(|key: KeyEvent| {
    if key.is(KeyCode::Enter) {
        Some(Msg::Submit)
    } else if key.is_with(KeyCode::Char('s'), KeyMods::CTRL) {
        Some(Msg::Save)
    } else {
        None
    }
})
```

### `TextAreaEvent`

Emitted by: `TextArea::on_change`

```rust
pub struct TextAreaEvent {
    pub value: Arc<str>,
    pub cursor: usize,
    pub anchor: Option<usize>,
}
```

Use `TextArea::bound(&TextEditor)` (recommended) or `TextArea::new("").bind(&TextEditor)` and
`TextAreaEvent::apply_to(&mut TextEditor)` to keep value, cursor, and selection in sync across
rerenders. `bound` is a shorthand that creates and binds in one call.
`cursor` and `anchor` are byte offsets; use `LineIndex` when a callback needs
line/column coordinates for the same text snapshot. These fields describe
the primary cursor. After applying a bound event, read `secondary_cursors()`
and `secondary_selections()` on the editor for the other ranges.

`TextArea::on_gutter_click` receives the zero-based logical line as a
`usize`, even when folding or wrapping changes the visible row. Handling
a gutter press leaves cursor placement to the app.

### `TextAreaVimMode`

Emitted by: `TextArea::on_vim_mode_change`

```rust
pub enum TextAreaVimMode {
    Insert,
    Normal,
    Visual,
    VisualLine,
}
```

Opt-in Vim-enabled TextAreas start in Normal mode. The callback fires when the
TextArea changes between Insert, Normal, Visual, and VisualLine modes. Use it for
app-owned status labels, frame headers, or focus styling; it is not an edit event
and does not replace `TextArea::on_change`. Commands such as `i`, `a`, `I`, `A`,
`o`, `O`, `c{motion}`, Visual `c`, `Esc`, and Visual operators can all trigger
mode-change callbacks. Mouse-created selections in Vim-enabled TextAreas
(double/triple click or drag) also enter `Visual` mode and can emit this callback.

### `NumberInputEvent`

`NumberInput::on_change` proposes the next `draft: InputEvent`, accepted
`value: Option<f64>`, `action: NumberInputAction` and `error: Option<ValidationError>`.
Apply every message with `NumberInputState::apply(&event)`. See
[NumberInput](widgets/input.md#numberinput) for the action rules.

### `DateRangeEvent` and `TimeOfDay`

`DateRangePicker::on_change` proposes an inclusive `start: DateEvent` and
`end: DateEvent`. `TimePicker::on_change` proposes a `TimeOfDay`. Read its
`hour()` and `minute()` or use its 24-hour display. Both pickers are controlled.

### `InputEvent`

Emitted by: `Input::on_change`, `Input::on_submit`

```rust
pub struct InputEvent {
    pub value: Arc<str>,
    pub cursor: usize,
    pub anchor: Option<usize>,
}
```

`Input::on_submit` fires on plain `Enter` (no modifiers) while focused and editable and consumes
the key; disabled and read-only inputs do not submit, and `Input::key_interceptor` runs first and
may consume `Enter`. When `on_submit` is unset, `Enter` falls through to `Input::on_key` and
parent handlers.

With `Input::new(value)`, updating your string from `ev.value` is enough — the runtime preserves
cursor and selection across rerenders. Use `Input::bound(&TextInput)` (or
`Input::new("").bind(&TextInput)`) with `InputEvent::apply_to(&mut TextInput)` when your app needs
to own cursor and selection directly.

### `SentinelEvent`

Emitted by: `TextArea::on_sentinel_event` (vector batch)

```rust
pub enum SentinelEvent {
    Deleted {
        id: SentinelId,
        sentinel: TextAreaSentinel,
    },
}
```

### `TextAreaSentinelClickEvent`

Emitted by: `TextArea::on_sentinel_click`

```rust
pub struct TextAreaSentinelClickEvent {
    pub kind: TextAreaSentinelClickKind,
    pub byte_range: (usize, usize),
    pub mouse: MouseEvent,
}

pub enum TextAreaSentinelClickKind {
    Image { index: usize, image: ImageContent },
    Custom { index: usize, id: SentinelId, sentinel: TextAreaSentinel },
}
```

The callback fires for inline image placeholders and custom sentinel labels. Custom sentinel payloads are available through `sentinel.get_payload::<T>()`.

### `TextEditEvent`

[`Input::on_edit` and `TextArea::on_edit`](text-editing.md#texteditevent)
report a replacement at byte offset `start`, including `deleted` and
`inserted` text, the edit kind, and the cursor and anchor on either side
of the change. Use [`map_range`](text-editing.md#tracking-decorations-across-edits)
to move a highlight from the old text to the edited text.

Text-widget clear actions use the same callback path as other edits. For
`TextArea`, clear emits `TextAreaEvent` via `on_change` and a `TextEditEvent`
with `TextEditKind::Replace` via `on_edit`.

### `ComboBoxCommitEvent`

Emitted by: `ComboBox::on_commit`

```rust
pub struct ComboBoxCommitEvent {
    pub id: Option<ItemId>,
    pub index: Option<usize>,   // Source index (None if custom value)
    pub value: Arc<str>,         // Committed text
    pub from_custom_value: bool, // true if free-form input
}
```

### `MultiSelectToggleEvent`

Emitted by: `MultiSelect::on_toggle`

```rust
pub struct MultiSelectToggleEvent {
    pub index: usize,     // Toggled row index
    pub selected: bool,   // New selection state
}
```

### `MultiSelectChangeEvent`

Emitted by: `MultiSelect::on_change`

```rust
pub struct MultiSelectChangeEvent {
    pub selected_ids: BTreeSet<ItemId>,
    pub selected_indices: Vec<usize>,
}
```

### `MultiSelectCommitEvent`

Emitted by: `MultiSelect::on_commit`

```rust
pub struct MultiSelectCommitEvent {
    pub selected_ids: BTreeSet<ItemId>,
    pub selected_indices: Vec<usize>,
}
```

### `HexAreaCursorEvent`

Emitted by: `HexArea::on_cursor_change`

```rust
pub struct HexAreaCursorEvent {
    pub cursor: usize,
    pub anchor: Option<usize>,
}
```

### `HexAreaChangeEvent`

Emitted by: `HexArea::on_change`

```rust
pub struct HexAreaChangeEvent {
    pub bytes: Arc<[u8]>,
    pub cursor: usize,
    pub anchor: Option<usize>,
}
```

### `HexAreaDeltaEvent`

`HexArea::on_delta` emits this non-exhaustive event for each applied nibble,
insertion, deletion, restoring cancellation, undo and redo. An undo of a
deletion reports an insertion. Return the shared buffer and selection to the
widget on the next render. Subscribing to `on_change` also requests a
contiguous copy. `on_edit` remains an observer of direct edits only.

```rust
#[non_exhaustive]
pub struct HexAreaDeltaEvent {
    pub edit: HexAreaEditEvent,
    pub buffer: HexBuffer,
    pub cursor: usize,
    pub anchor: Option<usize>,
}
```

### `HexAreaEditEvent`

Emitted by: `HexArea::on_edit`

```rust
pub struct HexAreaEditEvent {
    pub index: usize,
    pub before: Option<u8>,
    pub after: Option<u8>,
    pub kind: HexAreaEditKind,
}
```

### `DraggableTabCloseEvent`

Emitted by: `DraggableTabBar::on_close`

```rust
pub struct DraggableTabCloseEvent {
    pub index: usize,  // Closed tab index
}
```

### `DraggableTabActionEvent`

Emitted by: `DraggableTabBar::on_action`

```rust
pub struct DraggableTabActionEvent {
    pub index: usize,  // Action tab index
}
```

### `DraggableTabReorderEvent`

Emitted by: `DraggableTabBar::on_reorder`

```rust
pub struct DraggableTabReorderEvent {
    pub from: usize,  // Source tab index
    pub to: usize,    // Destination tab index
}
```

### `DraggableTabTransferEvent`

Emitted by: `DraggableTabBar::on_transfer`

```rust
pub struct DraggableTabTransferEvent {
    pub from_bar: Arc<str>,
    pub to_bar: Arc<str>,
    pub from: usize,
    pub to: usize,
}
```

### `DraggableTabDragStartEvent`

Emitted by: `DraggableTabBar::on_drag_start`

```rust
pub struct DraggableTabDragStartEvent {
    pub bar_id: Option<Arc<str>>,
    pub index: usize,
}
```

### `DraggableTabDragEndEvent`

Emitted by: `DraggableTabBar::on_drag_end`

```rust
pub struct DraggableTabDragEndEvent {
    pub bar_id: Option<Arc<str>>,
    pub index: usize,
    pub cancelled: bool,
}
```

Delivered to the bar that started the drag, including after a live transfer.
`bar_id` and `index` are the tab's location at the end, and `index` changes only
when `on_reorder` or `on_transfer` runs. `cancelled` is set for Escape, a host
drag handoff, or a release after the holding bar or tab disappeared.

### `DraggableTabDragOutsideEvent`

Emitted by: `DraggableTabBar::on_drag_outside`

```rust
pub struct DraggableTabDragOutsideEvent {
    pub bar_id: Option<Arc<str>>,
    pub index: usize,
}
```

Sent on every move while a tab drag has the pointer outside the window. To carry the tab to another
window, start a host drag here; the host taking the pointer ends the tab drag as cancelled.

### `DraggableTabDragPayload`

Delivered as the `DragPayload` inside `DragOverEvent`, `DragLeaveEvent`, and `DropEvent` on any
compatible `DropTarget` (matching `accept_group`) while dragging a tab from a `DraggableTabBar`.
`index` advances only when a reorder or transfer callback runs. A release accepts the target
under the pointer only when the bar still holds that reorderable tab and the target is still
compatible. Otherwise the release cancels.

```rust
pub struct DraggableTabDragPayload {
    pub bar_id: Option<Arc<str>>,
    pub index: usize,
}
```

---

## Widget Callback Summary

Quick lookup - which callbacks does each widget support?

### Button

| Callback | Payload | When |
|----------|---------|------|
| `on_click` | `MouseEvent` | Mouse click, or plain `Enter` / `Space` on a focused button |
| `on_key` | `KeyHandler` | Any key while focused; runs before default activation and can consume the key |

### CustomWidget

| Callback | Payload | When |
|----------|---------|------|
| `on_click` | `MouseRegionEvent` | Completed primary click |
| `on_mouse_down`, `on_mouse_up` | `MouseRegionEvent` | Primary press or release over the leaf |
| `on_mouse_move` | `MouseMoveEvent` | Pointer moves over the leaf |
| `on_key` | `KeyHandler` | Focused key dispatch |
| `on_focus`, `on_blur` | `()` | Focus enters or leaves |

### Navigation and menus

| Widget and callback | Payload | When |
|---|---|---|
| `Breadcrumb::on_select` | `usize` | Original segment index, including selections from the ancestor menu |
| `PaginationBar::on_action` | `PaginationAction` | First, previous, next or last button activation |
| `PaginationBar::on_jump` | `usize` | A submitted page changes the destination. Apply the zero-based index with `set_page` |
| `ContextMenu::on_action` | `Arc<str>` | Structured leaf activation, followed by `on_close` |
| `ContextMenu::on_select` | `usize` | Flat item activation. The owner chooses whether to close |
| `CommandPalette::on_close` | `()` | Modal dismissal or successful command execution |

### Toast

| Callback | Payload | When |
|----------|---------|------|
| `on_click` | `()` | Left click, `ToastHandle::activate(id)` or `activate_latest()` |

### Hyperlink

| Callback | Payload | When |
|----------|---------|------|
| `on_activate` | `HyperlinkEvent` | Click, Enter, or Space |
| `on_key` | `KeyHandler` | First chance at focused keys, including Enter and Space |

### Input

| Callback | Payload | When |
|----------|---------|------|
| `on_change` | `String` | Every keystroke (new full value) |
| `on_edit` | `TextEditEvent` | Structured edit events |

### KeyCapture

| Callback | Payload | When |
|----------|---------|------|
| `on_key` | `KeyHandler` | Every key while focused, before chords and other handling; declined keys continue |
| `on_mouse_binding` | `KeyBinding` | A wheel notch or a press of the middle, a side or an extra button while focused, as the shortcut it can be bound as |
| `on_focus` / `on_blur` | `()` | Focus gained / lost |

### TextArea

| Callback | Payload | When |
|----------|---------|------|
| `on_change` | `TextAreaEvent` | Every edit (value, cursor, anchor) |
| `on_edit` | `TextEditEvent` | Structured edit events |
| `on_vim_mode_change` | `TextAreaVimMode` | Insert/Normal/Visual/VisualLine transition when `vim_motions(true)` is enabled |
| `on_scroll` | `ScrollEvent` | Scroll offset changes |
| `on_scroll_to` | `usize` | Scrollbar interaction |
| `on_sentinels_change` | `Vec<TextAreaSentinel>` | Custom sentinel list after prune (e.g. token deleted) |
| `on_sentinel_event` | `Vec<SentinelEvent>` | Lifecycle events (e.g. `Deleted` with stable id + payload) |
| `on_sentinel_click` | `TextAreaSentinelClickEvent` | Inline image or custom sentinel placeholder clicked |
| `on_images_change` | `Vec<ImageContent>` | Image list updated |
| `on_image_paste` | `ImageContent` | Legacy: single image pasted |

### List

| Callback | Payload | When |
|----------|---------|------|
| `on_select_id` / `on_activate_id` | `ChoiceEvent` | Row selection or activation |
| `on_select` | `ListEvent` | Selection changes (keyboard or mouse) |
| `on_activate` | `ListEvent` | Enter key (or click if `activate_on_click` is true) |
| `on_ctrl_activate` | `ListEvent` | Ctrl+Enter or Ctrl+click; replaces ordinary activation when configured |
| `on_ctrl_activate_id` | `ChoiceEvent` | Ctrl+Enter or Ctrl+click with row identity, alongside any `on_ctrl_activate` callback |
| `on_item_click` | `ListEvent` | Row clicked with mouse |
| `on_hover` | `ListHoverEvent` | Pointer entered or left a row |
| `on_click` | `MouseEvent` | Raw mouse click on list area |
| `on_scroll_to` | `usize` | Scrollbar interaction |
| `on_key` | `KeyHandler` | Key while focused |

### Checkbox

| Callback | Payload | When |
|----------|---------|------|
| `on_toggle` | `CheckboxEvent` | State toggled (keyboard or mouse) |
| `on_click` | `MouseEvent` | Raw mouse click |
| `on_key` | `KeyHandler` | Key while focused |

### Radio

| Callback | Payload | When |
|----------|---------|------|
| `on_select` | `RadioEvent` | Selection changed (`index`, `label`) |
| `on_focus` / `on_blur` | `usize` | Active option gained / lost focus |
| `on_key` | `KeyHandler` | Key while the active option is focused |

### Select

| Callback | Payload | When |
|----------|---------|------|
| `on_select` | `SelectEvent` | Option picked via Enter or click (`index`, `label`) |
| `on_toggle` | `bool` | Dropdown opened/closed |
| `on_focus` / `on_blur` | `()` | Trigger focus gained / lost |
| `on_key` | `KeyHandler` | Key while trigger focused |

### ComboBox

| Callback | Payload | When |
|----------|---------|------|
| `on_query_change` | `Arc<str>` | Input text changed |
| `on_open_change` | `bool` | Dropdown open/close requested |
| `on_highlight` | `Option<usize>` | Highlighted row changed |
| `on_highlight_id` | `ChoiceEvent` | Active suggestion changed |
| `on_commit` | `ComboBoxCommitEvent` | Enter/activate commit |
| `on_focus` / `on_blur` | `()` | Input focus gained / lost |
| `on_key` | `KeyHandler` | Key while input focused |

### MultiSelect

| Callback | Payload | When |
|----------|---------|------|
| `on_highlight` | `usize` | Highlighted row changed |
| `on_highlight_id` | `ChoiceEvent` | Cursor moved |
| `on_toggle_id` | `(ChoiceEvent, bool)` | Row and proposed check state |
| `on_toggle` | `MultiSelectToggleEvent` | Row toggled |
| `on_change` | `MultiSelectChangeEvent` | Selected set changed |
| `on_commit` | `MultiSelectCommitEvent` | Enter pressed |
| `on_focus` / `on_blur` | `()` | Focus gained / lost |
| `on_key` | `KeyHandler` | Key while focused |

### ProgressBar

| Callback | Payload | When |
|----------|---------|------|
| `on_change` | [`ProgressEvent`](#progressevent) | A drag sets the progress value |
| `on_click` | [`MouseEvent`](#mouseevent) | Pointer click |

### Slider

| Callback | Payload | When |
|----------|---------|------|
| `on_change` | `f64` | Value changed (drag or keyboard) |
| `on_click` | `f64` | Click or Enter |
| `on_focus` / `on_blur` | `()` | Focus gained / lost |
| `on_key` | `KeyHandler` | Key while focused |

### DatePicker

| Callback | Payload | When |
|----------|---------|------|
| `on_select` | `DateEvent` | Day selected |
| `on_prev_month` | `()` | Navigate to previous month |
| `on_next_month` | `()` | Navigate to next month |
| `on_focus` / `on_blur` | `DateEvent` | Selected day gained / lost focus |
| `on_key` | `KeyHandler` | Key while the selected day is focused |

### Tabs

| Callback | Payload | When |
|----------|---------|------|
| `on_select` | `TabsEvent` | Selected tab changed |

### DraggableTabBar

| Callback | Payload | When |
|----------|---------|------|
| `on_select` | `TabsEvent` | Selected tab changed |
| `on_action` | `DraggableTabActionEvent` | Action invoked by keyboard or pointer |
| `on_close` | `DraggableTabCloseEvent` | Close requested by keyboard or pointer |
| `on_reorder` | `DraggableTabReorderEvent` | Tab moved by keyboard or drag |
| `on_transfer` | `DraggableTabTransferEvent` | Tab transferred to another bar; destination `on_select` follows |
| `on_drag_start` | `DraggableTabDragStartEvent` | Tab drag crossed its threshold and began |
| `on_drag_end` | `DraggableTabDragEndEvent` | Drag ended on the bar that started it (after any drop or cancel) |
| `on_drag_outside` | `DraggableTabDragOutsideEvent` | Tab drag moved with the pointer outside the window |
| `on_context_menu` | `(Option<usize>, MouseEvent)` | Right-button press and hit tab index without switching tabs; empty space, border/padding and overflow controls report `None` |
| `on_click` | `MouseEvent` | Raw mouse click on tab bar |

### ScrollView

| Callback | Payload | When |
|----------|---------|------|
| `on_scroll` | `ScrollEvent` | User input / scrollbar; also after reconcile when a controlled `offset` differs from the laid-out offset (sync) |
| `on_scroll_to` | `usize` | Scrollbar interaction |
| `on_viewport_change` | `ScrollViewportEvent` | Visible immediate-child snapshot changes after layout/reconcile |

### DiffView *(feature `diff-view`)*

| Callback | Payload | When |
|----------|---------|------|
| `on_scroll` | `DiffScrollEvent` | A rendered diff pane scrolls |
| `on_line_click` | `DiffLineClickEvent` | A mapped source row is clicked |
| `on_line_range_select` | `DiffLineRangeEvent` | A plain gutter drag selects an inclusive source range |
| `on_context_separator_click` | `DiffContextSeparatorEvent` | A visible collapsed-context separator line is clicked |

### Graph

| Callback | Payload | When |
|----------|---------|------|
| `on_node_click` | `GraphNodeEvent` | Node box clicked with the mouse |
| `on_node_hover` | `GraphNodeEvent` | Hover moves to a different node |
| `on_node_focus` | `GraphNodeEvent` | Keyboard navigation moves internal node focus |
| `on_node_activate` | `GraphNodeEvent` | Enter or Space activates the internally focused node |

`on_node_focus` and `on_node_activate` imply keyboard focusability for the graph;
`on_node_click` and `on_node_hover` are pointer-only and do not.

### MouseRegion

| Callback | Payload | When |
|----------|---------|------|
| `on_middle_click` | `MouseRegionEvent` | Middle-button press accepted by the region hit test; consumes drag/release before terminal forwarding or clipboard paste without changing focus |
| `on_context_menu` | `MouseRegionEvent` | Right-button press accepted by the region hit test; consumes its drag/release without changing focus |
| `on_click` | `MouseRegionEvent` | Left-button click; `kind` is the release (`Up(Left)`) |
| `on_mouse_down` | `MouseRegionEvent` | Left-button press |
| `on_mouse_up` | `MouseRegionEvent` | Left-button release over the region |
| `on_mouse_move` | `MouseMoveEvent` | Pointer movement |
| `on_drag_start` | `MouseDragEvent` | First left-button drag tick after threshold |
| `on_drag` | `MouseDragEvent` | Each left-button drag tick after drag start |
| `on_drag_end` | `MouseDragEvent` | Left-button release after drag start |
| `on_right_drag_start` | `MouseDragEvent` | First right-button drag tick after threshold |
| `on_right_drag` | `MouseDragEvent` | Each right-button drag tick after drag start |
| `on_right_drag_end` | `MouseDragEvent` | Right-button release after drag start |

Use `drag_requires_mods(...)` and `right_drag_requires_mods(...)` to require
modifiers before drag callbacks can start. The threshold above is
`DEFAULT_DRAG_THRESHOLD` — 3 columns or 1 row of pointer travel from the press;
override it per region with `drag_threshold(columns, rows)`, and use `(1, 1)` for
handles that exist only to be dragged. The threshold only decides when a drag starts:
after that every move is delivered, including one back within the threshold of the
press. A started drag belongs to the pointer rather
than to the region: if a re-render removes the region, including one retained for an
exit animation, its last `on_drag` and `on_drag_end` (or the right-button pair) keep
receiving the gesture until the release, and the drag's pointer shape stays in effect.
A drag whose region goes away before the threshold never starts. Use `bubble_mouse_down(true)` when an
ancestor should receive `on_mouse_down` for descendant presses without consuming
the descendant's click. Use `capture_requires_mods(...)` when modifier-owned
gestures must be fully consumed before a terminal/input descendant can select text
or receive a terminal mouse report.

### HexArea

| Callback | Payload | When |
|----------|---------|------|
| `on_cursor_change` | `HexAreaCursorEvent` | Cursor movement |
| `on_change` | `HexAreaChangeEvent` | Contiguous output after every change |
| `on_delta` | `HexAreaDeltaEvent` | Applied edit and shared version including undo and redo |
| `on_edit` | `HexAreaEditEvent` | Per-edit metadata |
| `on_scroll` | `ScrollEvent` | Navigation/wheel scroll |
| `on_key` | `KeyHandler` | Custom key handler |

---

## `Element::empty()`

Use in conditional branches where no widget should be rendered:

```rust
if condition {
    some_widget.into()
} else {
    Element::empty()
}
```
## TextArea editor state changes

`TextArea::on_editor_state_change` emits `TextAreaStateChangeEvent` with a
single primary reason (`Edit`, `SelectionChange`, `CursorMove`,
`VimModeChange`, or `Scroll`). The payload carries the canonical byte cursor and
anchor, the current value, an optional `TextEditEvent` when the existing edit
path produced one, and an optional Vim mode when a mode transition occurred.
It also reports the caret and selection of
[read-only text](widgets/input.md#read-only-text), which needs no `on_change`.
## Focus Events

See [focus groups](focus.md#focus-groups) for `FocusGroup::on_move(Callback<Key>)` after keyboard navigation.

Most widgets with focus-event props expose `on_focus(Callback<()>)` and
`on_blur(Callback<()>)`. Exceptions with useful payloads: `DatePicker` uses
`Callback<DateEvent>`, and `Radio` uses `Callback<usize>` (active option index).
Mounted components receive `Component::on_focus_changed` with optional `old` and `new`
`FocusEntry` values. The runtime calls the hooks in tree order after emitting the widget's
blur and focus callbacks. See [Focus events](focus.md#focus-events) for the transition rules.

### Tree events

`TreeEvent`, `TreeToggleEvent` and `TreeHoverEvent` carry `id: Option<ItemId>`,
`index: usize` and `path: TreePath`. The index counts visible nodes, excluding
gap rows. Toggle events propose `expanded: bool`.

### TreeHoverEvent

`Tree::on_hover` reports row pointer transitions, including a composed row's interactive
descendants; gaps between rows report nothing.
`index` is the visible row index, `path` is the node's index path, and `hovered` indicates entry or
exit. These fields are available from `tui_lipan::TreeHoverEvent`.

### Terminal paste content

`Terminal::on_paste` receives `TerminalPasteEvent` with `content: ClipboardContent`
and `origin: PasteOrigin`. `Clipboard` origin identifies framework clipboard
shortcuts and mouse paste; `Terminal` identifies outer-terminal paste events.
`ClipboardContent` has `Text(String)`, `Image(ImageContent)`, and `Files(Vec<PathBuf>)`
variants. The callback replaces PTY-byte delivery for that paste. Inspect
`event.content` for its payload and `event.origin` before interpreting text as a
file-drop path. See
[terminal paste content](widgets/terminal.md#receive-paste-content-before-pty-encoding).

## ForwardedMouseEvent

A framework-produced terminal mouse report delivered by `Terminal::on_mouse_forward_event`.
The type is available from the crate root (`tui_lipan::ForwardedMouseEvent`)
with the `terminal` feature.

| Field | Meaning |
|-------|---------|
| `kind` | `MouseKind`: press, release, drag with button, motion, or wheel direction |
| `mods` | Host `KeyMods`, retained independently of protocol encoding |
| `cell` | Zero-based terminal-content-relative cell position |
| `pixel` | Optional zero-based terminal-relative pixel position with sub-cell precision |
| `mouse_mode` | Child `MouseModeState`, including tracking mode and encoding |
| `repeat_count` | Number of raw reports represented, at least one |
| `bytes` | Exact encoded reports, including repetitions, ready for the child PTY |

See [structured mouse forwarding](widgets/terminal.md#structured-mouse-forwarding) for
callback selection and forwarding rules.
