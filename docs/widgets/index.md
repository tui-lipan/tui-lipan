# Widget Reference

Every widget entry point below is available via `use tui_lipan::prelude::*;` along with a small set of high-frequency companion types; specialised companion types import from the crate root (`tui_lipan::*`).

For video and mixed audio, the optional `lipan-media` companion exports [`VideoView` and `TimelineView`](display.md#videoview), waveform data and a native file player.

For third-party or team widget catalogs, see the offline [widget registry](../widget-registry.md) (`--registry PATH` on `lipan widgets`, `lipan describe`, `lipan lsp`, and `lipan playground`).

## Selection & Highlight Contract

Assign collection-local `ItemId` values with [Choice](input.md#options-with-stable-ids),
[ListItem](data.md#list) or [TreeNode](data.md#tree). Text and numeric IDs are
distinct. Keep reconciliation keys and automation IDs separate. Adding IDs
leaves index control unchanged. Explicit `selected_id`, `highlighted_id` and
`selected_ids` take precedence over their index equivalents in either builder
order, even for `None` or an empty set. Duplicate IDs and conflicting control
modes produce framework debug logs. Missing and ambiguous IDs show no current
item and emit no change. Restore the same ID to recover the selection when
the item returns. A selected disabled item stays visible and skips activation.

List-like and choice widgets share one vocabulary:

- **`selected(impl Into<Option<usize>>)`**: the widget's current item on `List`, `Table`, `Tree`, `Tabs`, `DraggableTabBar`, `Select`, `Radio`, `SegmentedControl`, and `ComboBox`. Pass `None` for no current item (no row, tab, or option highlighted); bare `usize` values work via `From<usize> for Option<usize>`.
- **`highlighted(impl Into<Option<usize>>)`** + **`on_highlight`**: the keyboard cursor inside an open popup or multi-choice list when separate from the committed selection (`ComboBox`, `MultiSelect`), or the highlighted result in `SearchPalette` (`Callback<Option<SearchEvent<T>>>`, reporting `None` when nothing is highlighted).
- **`on_select`**: the current item changed via keyboard, mouse, or picking an option from a popup (`List`, `Table`, `Tree`, `Tabs`, `DraggableTabBar`, `Select` -> `SelectEvent`, `Radio` -> `RadioEvent`, `SegmentedControl` -> `SegmentedEvent`). On a closed `Select` trigger, `Up`/`Down`/`Home`/`End`/`PageUp`/`PageDown` move the selection and emit `on_select` once per actual change; moving the highlight inside an open `Select` popup does not fire `on_select`.
- **`on_activate`**: commit action (Enter / click per widget rules) where present (`List`, `Table`, `Tree`).

`ListItem::active` and `*_style` "active" props represent marked rows and styling roles and remain unchanged.

Item context menus are available on List, Tree, FileTree, Table, LogView,
MultiSelect, both tab bars, DocumentView, DiffView, Graph, Flowchart, and
SequenceDiagram. Input, TextArea, Terminal, and ManagedTerminal expose mouse-only
menu requests. Use `on_context_menu_id` on List, Table or either tab bar to keep
the menu attached to the same record across reordering. See [context-menu events](../events.md#context-menu-requests) for
payloads and gesture behavior. Use MouseRegion for a whole-widget menu.


## Layout & Containers → [layout.md](layout.md) · [effects.md](effects.md) (`VisualEffect`)

| Widget | Description |
|--------|-------------|
| `VStack` | Vertical stack container |
| `HStack` | Horizontal stack container |
| `ZStack` | Overlay container (children stacked) |
| `Canvas` | Absolute-positioned child container with local `Rect` placement |
| `Frame` | Container with optional centered borders, [heading modes](../enums.md#headingmode), header/footer labels and tabs |
| `Grid` | Explicit tracks or auto-fit columns by minimum cell width |
| `Flow` | Wrapping rows with optional row limit and hidden count |
| `ScrollView` | Scrollable container with [on-demand rows and indexed key lookup](layout.md#building-rows-on-demand) or retained offscreen controls for forms |
| `Scrollbar` | Detached track for ScrollView, List, Table, TextArea or DocumentView |
| `PanView` | Single-child 2D panning viewport with rectangle reveal |
| `Center` | Centers a single child |
| `CenterPin` | Centers a child between independent top and bottom zones |
| `EffectScope` | Applies style and `VisualEffect` post-processing to a rendered subtree |
| `Animated` | Opacity / fg/bg color lerp / height / keyed position and size transition wrapper (`layout_height`, `position_transition`, `size_transition`, transition-end callbacks; see [layout.md](layout.md#animated)) |
| `Spacer` | Flexible empty space |
| `Divider` | Visual separator line |
| `MouseRegion` | Pointer click, middle-click, context-menu, move and drag wrapper with optional hover style |
| `Splitter` | Resizable panes with keyboard and pointer handles and [pane bounds for responsive layouts](layout.md#splitter) |
| `ThemeProvider` | Applies a `Theme` to a subtree (see [styling.md](../styling.md)) |
| `ContextProvider` | Provides typed context to a subtree (`ctx.use_context::<T>()`) |

### Animated

For fading between structurally different subtrees, tween opacity 1.0 → 0.0 on the outgoing content, swap the child inside `on_opacity_transition_end`, then tween 0.0 → 1.0. A single `Animated` lane is sufficient - no ZStack needed.

For layout reorders, wrap the moving subtree in `Animated::new(...)`, enable `.position_transition(true)`, and give that wrapper a stable `.key(...)`. Position transitions are visual-only FLIP movement: layout, focus, and pointer hit testing move to the final rect immediately while paint animates from the previous screen position.

## Display (Read-Only) → [display.md](display.md)

| Widget | Feature | Description |
|--------|---------|-------------|
| `Text` | - | Styled text with fixed or content-sized live labels |
| `DocumentView` | `markdown` *(optional formatter)* | Read-only documents with tables, code, optional [fenced patches](display.md#fenced-patches) (`diff-view`), image previews (`image`) and source line bars |
| `AsciiCanvas` | - | ASCII art, cell grids and timed sprite playback |
| `BigText` | `big-text` | FIGlet or pixel headings with optional narrow-width label |
| `Image` | `image` | Protocol-aware image (Kitty, iTerm2, Sixel, halfblocks) |
| `QrCode` | `qr-code` | QR symbol with optional cell budget and fallback |
| `Sparkline` | - | Inline trend chart for integer, signed or fractional samples |
| `Chart` | - | Multi-series chart with a shared domain, axis titles and legend |
| `Heatmap` | - | 2D matrix with gradient-colored cells, precision and missing-value markers |

## Diagrams → [diagrams.md](diagrams.md)

| Widget | Description |
|--------|-------------|
| `Graph` | Rooted trees with keyboard traversal and activation |
| `Flowchart` | Directed graphs with cycles, keyboard traversal and named edges |
| `SequenceDiagram` | Participant and message stepping with notes and fragments |
| `ClassDiagram` | Static UML class diagrams with compartments and relation glyphs |
| `StateDiagram` | Navigable state diagrams with current-state emphasis |
| `ErDiagram` | Static entity-relationship diagrams with crow's-foot cardinality glyphs |
| `GanttDiagram` | Validated schedules with dependencies and milestones |

## Input → [input.md](input.md)

| Widget | Description |
|--------|-------------|
| `Button` | Interactive button with icons, hints and registry command binding |
| `CustomWidget` | [Application-defined measurement, cell drawing and input](custom.md) |
| `DragSource` | Keyboard pickup and pointer drag with typed payloads |
| `DropTarget` | Compatible destinations with before/after insertion |
| `KeyCapture` | Invisible focus target for [shortcut recording](input.md#keycapture) |
| `Hyperlink` | Clickable text link with opt-in keyboard activation |
| `Input` | Single-line text field |
| `TextArea` | Multi-line editor with presets, clickable fold gutters, multiple selections, block indentation, position jumps, Vim, syntax, source line bars, images and sentinels |
| `DiffView` | Diff viewer with source navigation, optional change bars and an optional shared scroll viewport for inline blocks (feature: `diff-view`) |
| `Checkbox` | Toggle with indeterminate state |
| `Radio` | Radio button group |
| `SegmentedControl` | Single-row choice with optional preview before selection |
| `Select` | Dropdown that fits up to eight options by default |
| `ComboBox` | Searchable dropdown that resizes as you type |
| `MultiSelect` | List with multi-row selection via space toggle |
| `HexArea` | Hex/ASCII viewer and binary editor with shared deltas and bounded history |
| `Slider` | Numeric slider with step-aware precision and gradients |
| `Form` | Named group of controls with ordered validation through `FormState` |
| `Field` | Label, required marker, help, pending feedback and validation around one control |
| `NumberInput` | Numeric editor with a separate draft, stepping, validation and cancellation |
| `DatePicker` | Localized calendar with bounds and disabled days |
| `DateRangePicker` | Linked inclusive start and end calendars |
| `TimePicker` | Bounded clock with keyboard and pointer stepping |

## Data → [data.md](data.md)

| Widget | Description |
|--------|-------------|
| `Table` | Structured or [paged rows](data.md#rows-on-demand), heatmaps, inspector presets and a [controlled grid](data.md#controlled-data-grid) with sorting, cell navigation and column resizing |
| `List` | Selectable list with headers, gutters and mixed text and interactive rows |
| `Tree` | Hierarchical tree or forest with text or composed rows and expand/collapse |
| `FileTree` | Local and app-provided filesystem explorer with [incremental updates](../perf.md#incremental-filetree-updates), Git status, ignore state and a changed-only view |
| `LogView` | Bounded log streams, frozen snapshots and incremental fuzzy, substring or exact filtering |

## Feedback & Status → [feedback.md](feedback.md)

| Widget | Description |
|--------|-------------|
| `ProgressBar` | Progress indicator with zones, gradients, drag and configurable percentage precision |
| `Spinner` | Loading indicator with preset or custom frames and a static label under reduced motion |
| `StatusBar` | Left, center and right slots with optional item priorities, rounded ends and end insets |
| `PaginationBar` | Styled page controls with optional compact layout and page jump |
| `Breadcrumb` | Navigation trail with a keyboard-accessible ancestor menu |
| `Badge` | Status indicator overlaid on an element, with optional powerline caps |

## Overlays & Navigation → [overlays.md](overlays.md)

| Widget | Description |
|--------|-------------|
| `Modal` | Root or local dialog with outside-click control and optional root animation |
| `Toast` | Notifications with pointer and keyboard actions via `ctx.toast()` |
| `Popover` | Floating content panel |
| `Tooltip` | Help text or a rich card on hover/focus |
| `Accordion` | Controlled single or multi expansion by ID, or individual section flags |
| `CommandPalette` | Registry commands with configurable matching and search field |
| `SearchPalette` | Search palette with fuzzy, hybrid and external matching, optional typo tolerance, grouped entries, hidden aliases, and a results header for tabs or controls; per-item styles, disabled rows, external filtering, multiline labels, optional single-click activation and result context menus |
| `ContextMenu` | Structured actions, cascading submenus and flat indexed items |

## Tabs → [tabs.md](tabs.md)

| Widget | Description |
|--------|-------------|
| `Tabs` | Lightweight navigation with index or ID selection and disabled items |
| `DraggableTabBar` | Editor tabs with keyboard and drag reorder, close, actions, stable IDs and overflow |

## Terminal → [terminal.md](terminal.md) *(`terminal`)*

| Widget | Description |
|--------|-------------|
| `ManagedTerminal` | Widget-owned PTY with automatic or manual launch and restart |
| `Terminal` | Low-level terminal viewport with caret controls, context-menu routing and read-only previews |
| `TerminalPty` | PTY spawner and I/O bridge |
| `TerminalScreen` | VT100/VT220 screen emulator |

Images in a pane *(feature: `terminal-images`)*: [terminal-images.md](terminal-images.md) — Kitty graphics passthrough.

Modal, CommandPalette, Popover, Select, ComboBox, ContextMenu, Tooltip, Toast, and Accordion
share `VisibilityAnimation` timing and custom effects. `Animated::visibility` provides the same
lifecycle for application-defined inline content. See [overlay animations](overlays.md#animate-a-modal-or-picker).
