# Tab Widgets

## Tabs

Horizontal tab bar with clickable tabs.

State-style setters use [StyleSlot semantics](../styling.md#state-style-slots):
`hover_style`, `focus_style`, `tab_hover_style`, and `active_style` replace theme
roles; use matching `extend_*_style` / `inherit_*_style` methods to extend or
inherit scoped theme roles.

| Prop | Type | Description |
|------|------|-------------|
| `tabs` | `Arc<[Tab]>` / `tabs_arc` | Tab items (`tabs(...)` collects into `Arc`; prefer `tabs_arc` when sharing) |
| `tab(Tab)` | method | Add a single tab |
| `selected` | `impl Into<Option<usize>>` | Selected tab index (`None` highlights no tab) |
| `selected_id` | `impl Into<Option<ItemId>>` | Controlled ID or explicit empty selection |
| `on_select_id` | `Callback<TabIdEvent>` | Selection request with unique ID and current index |
| `divider` | `char` | Separator between tabs |
| `caps` | `Option<(char, char)>` | End-cap glyphs drawn around the active and hovered tabs, plus any tab opted in with `Tab::capped(true)`. Each cap replaces one padding cell (the tab keeps its measured width), painted in the tab's own background over the strip background, so the tab reads as a rounded/pointed pill. `None` (default) keeps flat padding. Pass `CapStyle::Round.chars()` / `CapStyle::Arrow.chars()` / `CapStyle::Half.chars()` for the named sets; `CapStyle::Padded.chars()` is `None`. A tab falls back to flat padding when it overflow-truncates, when its background matches the strip's, or when either cap is not single-width. |
| `border` | `bool` | Show border |
| `border_style` | `BorderStyle` | Border style |
| `padding` | `impl Into<Padding>` | Padding |
| `style` | `Style` | Bar idle style |
| `focus_style` | `Style` | Bar focus style |
| `extend_focus_style` / `inherit_focus_style` / `focus_style_slot` | `Style` / `()` / `StyleSlot` | Extend, inherit, or directly set the focus style slot |
| `hover_style` | `Style` | Bar hover style |
| `extend_hover_style` / `inherit_hover_style` / `hover_style_slot` | `Style` / `()` / `StyleSlot` | Extend, inherit, or directly set the hover style slot |
| `tab_hover_style` | `Style` | Individual tab hover style |
| `extend_tab_hover_style` / `inherit_tab_hover_style` / `tab_hover_style_slot` | `Style` / `()` / `StyleSlot` | Extend, inherit, or directly set the tab hover style slot |
| `active_style` | `Style` | Active tab style |
| `extend_active_style` / `inherit_active_style` / `active_style_slot` | `Style` / `()` / `StyleSlot` | Extend, inherit, or directly set the active-tab style slot |
| `disabled` | `bool` | Disable all tabs |
| `disabled_style` | `Style` | Style when disabled |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `on_select` | `Callback<TabsEvent>` | Selected tab changed |
| `on_click` | `Callback<MouseEvent>` | Raw tab-bar click |
| `on_context_menu` | `Callback<(Option<usize>, MouseEvent)>` | Right-button press without switching tabs; unused strip space, border and padding report `None` |
| `on_context_menu_id` | `Callback<(Option<TabIdEvent>, MouseEvent)>` | Hit tab with a unique ID and current index, or `None` on unused space and chrome. Skips tabs without unique IDs |
| `on_key` | `KeyHandler` | Key handler |

```rust
// Fragment. See examples/tabs_hub.rs.
Tabs::new()
    .tabs(vec![
        Tab::new("Editor"),
        Tab::new("Terminal"),
        Tab::new("Log"),
    ])
    .selected(self.active_tab)
    .border(true)
    .active_style(Style::new().fg(Color::Cyan).bold())
    .on_select(ctx.link().callback(|e: TabsEvent| Msg::TabChanged(e.index)))
```

### Selection and identity on both strips

Use `Tab::id(impl Into<ItemId>)` or `DraggableTab::id(impl Into<ItemId>)` for a
collection-local string or integer ID. Adding IDs alone preserves index selection.
To follow a document across reorder, pass `selected_id(ItemId::from("editor"))`.
Use `selected_id(None)` to clear. ID control wins in either builder order.
Conflicting controls and duplicate IDs produce framework diagnostics.

A missing or ambiguous selected ID leaves the strip focused with no current tab.
Restoring a unique match restores selection without sending an event. In ID mode,
give each document a unique ID. Unidentified or ambiguous documents are disabled.
An ID callback fires for a unique ID and can coexist with the original index callback.
On transfer the destination receives the incoming ID at its insertion index.
Use IDs unique across the drag group to avoid collisions.

Both item builders accept `disabled(bool)`, defaulting to false. A disabled document
can remain selected. It gets disabled styling and no new pointer, close, reorder
or keyboard activation. With `focusable(true)`, Left, Right, Home and End skip
disabled items and actions. With no selection, Right starts at the first eligible
document and Left at the last. A fixed document remains selectable.

```rust
use tui_lipan::{ItemId, Tab, Tabs};

let tabs = Tabs::new()
    .tab(Tab::new("Editor").id("editor"))
    .tab(Tab::new("Upload").id("upload").disabled(true))
    .selected_id(ItemId::from("editor"))
    .focusable(true);
```

**Tab construction**

```rust
Tab::new("Label")
    .style(Style::new().fg(Color::White));

// A tab the widget cannot know is emphasized — an unsaved marker, an error state — carrying its own
// background. `capped(true)` shapes it like the active and hovered tabs instead of leaving it a flat
// colored block. The other cap conditions still apply: untruncated, a background distinct from the
// strip, and caps that fit the padding cells they replace.
Tab::new("Draft")
    .style(Style::new().fg(Color::Black).bg(Color::Yellow))
    .capped(true);

// Per-tab post-processing effect (runs over this tab's rendered rect)
Tab::new("Building")
    .effect(VisualEffect::shimmer(Color::White, 0.12).background_only())
```

**`TabsEvent` fields:** `index: usize`

---

### Opt into a tab pointer

`Tab::pointer_shape(PointerShape::Pointer)` requests a pointing hand over that tab's visible label
and padding. It does not affect dividers or unused strip space. Registering `on_select` or
`on_click` alone keeps the normal pointer. Use `Element::pointer_shape(...)` when you intend an
override for an entire element instead.

## DraggableTabBar

Editor-style tab bar with drag reordering, per-tab close buttons, file icons, and cross-bar transfer.

Enable `focusable(true)` to use **Ctrl+W** or **Delete** to request a close and
**Shift+Left/Right** to move the selected document by one place. A move requires
`draggable(true)` and stays within the current run of reorderable documents.
Use **Alt+1** through **Alt+9** to invoke actions in strip order. Disabled actions
keep their number. Actions appear as buttons to assistive technology and never
become selected, even in an all-action strip. A custom `on_key` can handle these
shortcuts first. Try `cargo run --example tabs_hub`.

Closeable tabs (`DraggableTab::closeable(true)`) can be closed by clicking their
close button or by middle-clicking anywhere on the tab (even when
`show_close_buttons(false)` or `close_on_hover_only(true)` hides the symbol).
When a tab is closed with the mouse, the tab that moves into the
closed tab's position temporarily inherits its width. This keeps the next tab
and close button under the pointer for rapid repeated closing. Natural or shrink-to-fit
widths are restored as soon as the pointer leaves the tab bar. Action tabs such
as a trailing `+` never inherit this lock.

`close_on_hover_only(true)` paints the close symbol only under the pointer, and
the cells it would occupy are not wasted while it is hidden: the label spends
them, and gives them back when the pointer arrives. The tab's total width is the
same either way, so neighbouring tabs never shift and the close hit zone stays
where it is - only the label's last cells change, gaining an ellipsis on hover if
the title needs one. A bar that sets this is hover-tracked on that alone, so the
symbol still appears when nothing else about the bar reacts to the pointer.

| Prop | Type | Description |
|------|------|-------------|
| `tabs` | `Vec<DraggableTab>` | Tab items |
| `tab(DraggableTab)` | method | Add a single tab |
| `selected` | `impl Into<Option<usize>>` | Selected tab index (`None` highlights no tab) |
| `selected_id` | `impl Into<Option<ItemId>>` | Controlled ID or explicit empty selection |
| `on_select_id` | `Callback<TabIdEvent>` | Selection request with unique ID and current index |
| `on_action` | `Callback<DraggableTabActionEvent>` | Action activated |
| `on_action_id` / `on_close_id` | `Callback<TabIdEvent>` | Action or close request with ID and index |
| `on_reorder_id` | `Callback<DraggableTabReorderIdEvent>` | Source ID and reorder request |
| `on_transfer_id` | `Callback<DraggableTabTransferIdEvent>` | Source ID and transfer request |
| `variant` | `DraggableTabBarVariant` | `Bordered` or `FrameLine` |
| `draggable` | `bool` | Enable drag reordering |
| `drag_preview` | `bool` | Floating snapshot of the tab near the pointer while dragging (default: `true`). Cap cells keep the destination background so a pill floats instead of a rectangle. |
| `reorder_mode` | `DragReorderMode` | `Live` (reorder at each crossed boundary) or `OnDrop` (preview the reordered tabs while dragging and emit one reorder event on release) |
| `drag_threshold` | `u16` | Terminal cells along either axis before drag starts |
| `show_close_buttons` | `bool` | Show close buttons |
| `close_symbol` | `&str` | Close button symbol |
| `close_on_hover_only` | `bool` | Show close only on hover |
| `hover_marquee` | `bool` | Enable the default marquee while a truncated tab is hovered |
| `label_presentation` | `LabelPresentation` | Set overflow, marquee, and overflow effects for tab labels |
| `tab_max_width` | `Option<u16>` | Maximum tab label width in cells |
| `overflow` | `DraggableTabBarOverflow` | `Scroll` or opt-in `ShrinkThenScroll { min_tab_width }` |
| `scroll_wheel` | `bool` | Mouse wheel to scroll tabs |
| `show_overflow_controls` | `bool` | Show `<` `>` overflow buttons |
| `overflow_style` | `Style` | Overflow button style |
| `overflow_hover_style` | `Style` | Overflow button hover style |
| `overflow_left_label` | `Fn(usize) -> Arc<str>` | Custom left overflow label from the hidden count |
| `overflow_right_label` | `Fn(usize) -> Arc<str>` | Custom right overflow label from the hidden count |
| `position_label` | `Fn(usize, &str) -> Arc<str>` | Draw each tab's label from its position and own label; follows the `OnDrop` preview |
| `empty_text` | `impl Into<Arc<str>>` | Placeholder when the bar has no tabs |
| `empty_text_style` | `Style` | Empty-placeholder style |
| `scroll_offset` | `usize` | Controlled scroll offset |
| `show_file_icons` | `bool` | Show file type icons |
| `file_icon_style` | `FileIconStyle` | Icon style (`Nerd`, `NerdColored`, `Emoji`) |
| `file_icon_palette` | `FileIconPalette` | Custom icon colors |
| `file_icon_override` | `HashMap<Arc<str>, FileIconOverride>` | Per-extension overrides |
| `bar_id` | `&str` | Bar identifier for drag groups |
| `drag_group` | `&str` | Group name for cross-bar transfer |
| `drop_area` | `impl Into<Key>` | Key of an ancestor container that also accepts transfers over its body |
| `style` | `Style` | Bar idle style |
| `focus_style` | `Style` | Bar focus style (also `extend_*` / `inherit_*` / `focus_style_slot`) |
| `hover_style` | `Style` | Bar hover style (also `extend_*` / `inherit_*` / `hover_style_slot`) |
| `tab_hover_style` | `Style` | Hover style for inactive tabs (active tab keeps `active_style`; also `extend_*` / `inherit_*` / `tab_hover_style_slot`) |
| `active_style` | `Style` | Active tab style (takes priority over hover; also `extend_*` / `inherit_*` / `active_style_slot`) |
| `close_style` | `Style` | Close button style |
| `close_hover_style` | `Style` | Close button hover style |
| `divider` | `char` | Tab separator character |
| `caps` | `Option<(char, char)>` | End-cap glyphs drawn around the active and hovered tabs, plus any tab opted in with `DraggableTab::capped(true)`. Each cap replaces one padding cell (the tab keeps its measured width and hit region), painted in the tab's own background over the strip background, so the tab reads as a rounded/pointed pill. `None` (default) keeps flat padding. Pass `CapStyle::Round.chars()` / `CapStyle::Arrow.chars()` / `CapStyle::Half.chars()` for the named sets. A tab falls back to flat padding when its background matches the strip's or when either cap is not single-width. A tab clipped by horizontal scroll keeps the cap on its visible end, and the viewport edge cuts the other end square. Label ellipsis from `tab_max_width` or `ShrinkThenScroll` does not drop caps, because those shrink the label, not the padding cells. On `FrameLine`, a shaped tab draws the accent marker outside the pill on the strip (no tab background); caps wrap the padding cells like `Bordered`. A dragged snapshot keeps the destination background on cap and FrameLine accent cells so the float reads as a pill. |
| `accent_symbol` | `char` | Left/right accent character |
| `active_accent_symbol` | `char` | Active tab accent |
| `accent_style` | `Style` | Accent style |
| `active_accent_style` | `Style` | Active tab accent style |
| `border` | `bool` | Show border |
| `border_style` | `BorderStyle` | Border style |
| `padding` | `impl Into<Padding>` | Padding |
| `disabled` | `bool` | Disable all tabs |
| `disabled_style` | `Style` | Style when disabled |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `on_select` | `Callback<TabsEvent>` | Selected tab changed |
| `on_close` | `Callback<DraggableTabCloseEvent>` | Closeable tab closed by pointer or keyboard |
| `on_context_menu` | `Callback<(Option<usize>, MouseEvent)>` | Right-button press with hit tab index and content coordinates; empty space, border/padding and overflow report `None`. Does not change the active tab |
| `on_context_menu_id` | `Callback<(Option<TabIdEvent>, MouseEvent)>` | Hit tab with a unique ID and current index, or `None` on unused space and chrome. Skips tabs without unique IDs |
| `on_reorder` | `Callback<DraggableTabReorderEvent>` | Move requested by drag or keyboard |
| `on_transfer` | `Callback<DraggableTabTransferEvent>` | Tab transferred to another bar |
| `on_drag_start` | `Callback<DraggableTabDragStartEvent>` | Tab drag crossed its threshold and began. This bar keeps the lifecycle for the whole gesture |
| `on_drag_end` | `Callback<DraggableTabDragEndEvent>` | That same bar is told when the drag ends, after any drop or cancel. `Esc` cancels |
| `on_drag_outside` | `Callback<DraggableTabDragOutsideEvent>` | That same bar is told of each move with the pointer outside the window, where an app can start a host drag to carry the tab on |
| `on_click` | `Callback<MouseEvent>` | Raw tab bar click |
| `on_key` | `KeyHandler` | Key handler |

```rust
use tui_lipan::{LabelPresentation, Marquee, MarqueeTrigger};

DraggableTabBar::new()
    .tab(DraggableTab::new("A long document title"))
    .tab_max_width(Some(14))
    .label_presentation(
        LabelPresentation::new()
            .fade_overflow(4)
            .marquee(Marquee::looping().trigger(MarqueeTrigger::Hover)),
    )
```

The label budget comes from the tab's allocated width after accounting for its
icon, badge, and close control. Each label occupies one row. `Overflow::Auto` and
`Overflow::Wrap` use ellipsis at rest. A label overflow effect runs after the
tab's effects, so a fade can blend into a background changed by those effects.
It covers the label columns. The tab strip and any ancestor clip those columns
without moving the label's effect edges.

`on_drag_start` and `on_drag_end` stay on the bar that began the drag, including
after a live transfer. The event's `bar_id` and `index` report where the tab is
then. The index moves only when `on_reorder` or `on_transfer` runs, so crossing
another tab without a reorder callback leaves the payload on the tab the
application still has. A release hits a `DropTarget` only when the bar still
holds that reorderable tab, the target is still under the pointer, and the
target still accepts the payload. If the bar is gone, or the tab is no longer
reorderable, the release cancels. `Esc` cancels the drag in the terminal and
through `TestBackend::send_key`.

### Tab Construction

```rust
DraggableTab::new("main.rs")
    .closeable(true)
    .style(Style::new())
    .active_style(Style::new().fg(Color::Black).bg(Color::Cyan).bold())
    .hover_style(Style::new().bg(Color::indexed(238)))
    .accent_style(Style::new().fg(Color::indexed(244)))
    .active_accent_style(Style::new().fg(Color::Cyan).bold())
    .path("src/main.rs")         // For file icon auto-lookup
    .icon(Span::new("󰙱 ").fg(Color::Red))  // Manual icon override
    .right_badge(Span::new("M").fg(Color::Yellow));  // Git status marker

// A tab the widget cannot know is emphasized — an unsaved marker, an error state — carrying its
// own background. `capped(true)` shapes it like the active and hovered tabs instead of leaving
// it a flat colored block. The other cap conditions still apply: a background distinct from the
// strip, and caps that fit the padding cells they replace.
DraggableTab::new("Draft")
    .style(Style::new().fg(Color::Black).bg(Color::Yellow))
    .capped(true);

// Per-tab post-processing effect (runs over this tab's rendered rect)
DraggableTab::new("Working")
    .effect(VisualEffect::shimmer(Color::White, 0.12).background_only())
```

Use `DraggableTab::semantic_description` for status conveyed by a tab's color or icon.
Keep the description steady if the icon blinks.

`DraggableTab::effect(...)`, `custom_effect(...)`, and `effects(...)` attach
`VisualEffect`s directly to an individual tab's painted cell rect (clipped to
the visible tab strip, so effects stay anchored to the tab while overflowing or
reordering). Animated effects schedule repaints automatically.
Both `Tab` and `DraggableTab` item effects pass the painted cell as the backdrop for
custom effects that request one. Wrap the strip or bar in an `EffectScope` to capture
what was underneath the whole widget.

`DraggableTab::active_style(...)` patches over the bar's `active_style` for
that tab, so global active defaults can still provide fields such as
background while the tab overrides foreground or modifiers. `hover_style(...)`
patches over `DraggableTabBar::tab_hover_style(...)` for inactive tabs. Active
tabs keep active styling and do not receive hover styling.
For the `FrameLine` variant, `accent_style(...)` and
`active_accent_style(...)` patch over the bar accent styles for this tab's
left marker.

Create pinned action tabs for tab-strip buttons such as `+`:

```rust
// Fragment. See examples/tabs_hub.rs.
DraggableTabBar::new()
    .tabs(files.iter().map(to_file_tab))
    .tab(DraggableTab::action("+").style(Style::new().fg(Color::LightGreen).bold()))
    .selected(active_file_index)
    .on_select(ctx.link().callback(|e| Msg::SelectTab(e.index)))
    .on_action(ctx.link().callback(|_| Msg::CreateTab));
```

Action tabs render in the strip but do not emit `on_select`, become active,
show close buttons, or participate as same-bar reorder targets. A trailing
action tab stays pinned while normal tabs reorder before it.

A normal tab can stay selectable and still anchor the strip:

```rust
DraggableTab::new("Home").reorderable(false)
```

`reorderable(false)` is a barrier, not merely "this tab cannot start a drag."
The tab still selects, hovers, takes active styling, and can be closed.
It cannot start a reorder or a transfer, and other tabs cannot move across it.
In `[Home, Session A, Session B]`, Session A and Session B can swap, and neither
can move ahead of Home. The same run boundary applies in `Live` and `OnDrop`.
An incoming transfer that lands on Home, or to its left, inserts in the first
slot after Home. A fixed tab in the middle splits the strip into two runs.
Closing is separate: `.reorderable(false).closeable(true)` still shows a close
button. `DraggableTab::action("+")` stays non-selectable and non-closeable
either way.

To show a spinner in the icon position (replaces icon and file-icon when set):

```rust
DraggableTab::new("Session 1")
    .leading(
        Spinner::new()
            .spinner_style(SpinnerStyle::Dots)
            .speed(SpinnerSpeed::Normal)
            .style(Style::new().fg(Color::Cyan))
            .into()
    )
```

`Spinner` label and layout properties are ignored in tabs because the tab owns
its label and sizing.

The same slot also accepts `Text` elements for static fallbacks:

```rust
DraggableTab::new("Session 1")
    .leading(Text::new("⋯").style(Style::new().fg(Color::Cyan)).into())
```

The spinner glyph occupies the same slot as the icon - its width is determined
by `SpinnerStyle::width()`. Tab spinners animate automatically with the app
runtime. Spinner/text content takes priority over `icon` and file icons.

For attention-grabbing tabs, compose these same pieces on the tab item so the
state travels with reorder and cross-bar transfer:

```rust
DraggableTab::new("build")
    .leading(
        Spinner::new()
            .spinner_style(SpinnerStyle::Claude)
            .speed(SpinnerSpeed::Fast)
            .style(Style::new().fg(Color::Yellow).bold())
            .into()
    )
    .right_badge(Span::new("!").fg(Color::Yellow).bold())
    .active_style(Style::new().fg(Color::Black).bg(Color::Yellow).bold())
    .active_accent_style(Style::new().fg(Color::Yellow).bold())
```

If a tab needs custom blinking or pulsing, drive that from component state with
a timer command and toggle the tab's `style(...)` or `active_style(...)` during
`view()`. `DraggableTabBar` intentionally keeps the tab item as the owner of
attention state rather than adding index-based alert styling.

### Events

```text
TabsEvent { index: usize }
DraggableTabActionEvent { index: usize }
DraggableTabCloseEvent { index: usize }
DraggableTabReorderEvent { from: usize, to: usize }
DraggableTabTransferEvent { from_bar: Arc<str>, to_bar: Arc<str>, from: usize, to: usize }
```

### File Icons

```rust
use tui_lipan::FileIconPalette;

DraggableTabBar::new()
    .show_file_icons(true)
    .file_icon_style(FileIconStyle::NerdFontColored)
    .file_icon_palette(FileIconPalette::default())
```

`FileIconStyle` variants: `NerdFont`, `NerdFontColored`, `Emoji`.

File icon is auto-resolved from `DraggableTab::path(...)`. Use `file_icon_override` for per-extension customization.

### Overflow

By default, `DraggableTabBar` keeps natural tab widths and scrolls horizontally
when the tab strip overflows. To keep more tabs visible, opt into shrinking
labels before scrolling:

```rust
use tui_lipan::DraggableTabBarOverflow;

DraggableTabBar::new()
    .overflow(DraggableTabBarOverflow::ShrinkThenScroll { min_tab_width: 8 })
```

Tabs shrink only after their natural widths no longer fit the bar. If all tabs
still cannot fit at `min_tab_width`, horizontal scrolling and overflow controls
work as usual. Fixed tab affordances such as icons, badges, and close buttons
are preserved even when they exceed the configured minimum.

The overflow controls render Nerd Font arrows with the hidden tab count. Apps
that cannot rely on a Nerd Font (or that want a different shape) can replace
either label:

```rust
use std::sync::Arc;

DraggableTabBar::new()
    .overflow_left_label(|hidden| Arc::from(format!(" <{hidden} ")))
    .overflow_right_label(|hidden| Arc::from(format!(" {hidden}> ")))
```

Each formatter receives the number of tabs hidden on that side. Padding is part
of the returned string, and the control's width and hit target are measured from
it, so a wider label shrinks the visible tab area by the same amount.

### Slot labels

A label that names a slot rather than the tab, such as a number, belongs to the
position a tab is drawn in. `position_label` formats every label from the tab's
zero-based position and the label it was created with:

```rust
use std::sync::Arc;
use tui_lipan::DragReorderMode;

DraggableTabBar::new()
    .tabs(["Notes", "Plan"].map(DraggableTab::new))
    .reorder_mode(DragReorderMode::OnDrop)
    .position_label(|position, label| Arc::from(format!("{}:{label}", position + 1)))
```

The formatted text is what the bar draws, measures, and hit-tests. While an
`OnDrop` drag previews a new order, each tab is formatted again at the position
the preview draws it in, so the numbers follow the tabs as they make room.

When some slots are empty, mark their tabs vacant so that others do not move
further than they need to:

```rust
DraggableTab::new("").vacant(true)
```

The `OnDrop` preview then moves the other tabs only as far as the vacant tab
nearest the drop, looking back toward the dragged tab, and that vacant tab takes
the slot the drag left. Dropping onto a vacant tab moves nothing else. With
`[empty, A, B]`, dragging B first gives `[B, A, empty]`. `Live` drags cross one
tab at a time and ignore `vacant`.

Apply the drop with the event's `order`, which follows the same rule and lists
the index each tab had before:

```rust
// Fragment. See examples/tabs_hub.rs.
let order = event.order(slots.len(), |index| slots[index].is_empty());
slots = order.iter().map(|&index| slots[index].clone()).collect();
```

When the bar has no tabs, it stays blank by default (border/background still
paint). Set a left-aligned placeholder with `empty_text` — useful for editor
sidebars that temporarily have nothing open:

```rust
DraggableTabBar::new()
    .empty_text("No open tabs")
    .empty_text_style(Style::default().dim())
```

The placeholder truncates with an ellipsis when wider than the bar and is not
interactive. Prefer an action tab (for example `+`) when the empty state should
accept clicks.

### Cross-Bar Drag (Drag Groups)

```rust
// Fragment. See examples/tabs_hub.rs.
// Left editor bar
DraggableTabBar::new()
    .bar_id("left-editor")
    .drag_group("editors")
    .tabs(self.left_tabs.clone())
    .on_transfer(ctx.link().callback(Msg::TransferFromLeft))

// Right editor bar
DraggableTabBar::new()
    .bar_id("right-editor")
    .drag_group("editors")
    .tabs(self.right_tabs.clone())
    .on_transfer(ctx.link().callback(Msg::TransferFromRight))
```

To accept transfers over the content below a bar, opt into a keyed ancestor container:

```rust
VStack::new()
    .child(DraggableTabBar::new()
        .bar_id("editor")
        .drag_group("editors")
        .drop_area("editor-panel"))
    .child(Text::new("Editor body"))
    .key("editor-panel")
```

Body transfers append before trailing action items, and after a leading fixed tab when the bar has nothing reorderable; the bar still chooses the precise insertion index.
Register exactly one bar per ancestor container. If multiple bars register the same ancestor,
its body ignores transfers; each bar remains a direct strip target. Disabled bars reject transfers. Hovering a
bar's own body does not reorder tabs. The area follows normal clipping and overlay hit testing,
and only accepts bars with the same `drag_group`. Live transfers can continue across several
bars, including returning to the original panel, without releasing the mouse. Transfer callbacks
are taken from the current view after each move. Area registrations are tracked during reconciliation
and resolved once per rendered tree; drag updates do not discover registrations by scanning the tree.

Tabs can be dragged between bars that share the same `drag_group`. The `on_transfer` callback fires on the **source** bar and reports `from_bar`, `to_bar`, `from` index, and `to` index. After that callback queues the transfer, the destination bar's `on_select` callback fires with `to`, selecting the transferred tab through the same controlled-state path as a mouse click.

### Full Example

```rust
use tui_lipan::{
    CapStyle, DraggableTabBarOverflow, DraggableTabBarVariant,
    DraggableTabCloseEvent, DraggableTabReorderEvent,
};

fn editor_tabs(
    active: usize,
    selected: Callback<TabsEvent>,
    closed: Callback<DraggableTabCloseEvent>,
    reordered: Callback<DraggableTabReorderEvent>,
) -> Element {
    rsx! {
        DraggableTabBar {
            tabs: vec![
                DraggableTab::new("main.rs").closeable(true).path("src/main.rs"),
                DraggableTab::new("lib.rs").closeable(true).path("src/lib.rs"),
                DraggableTab::new("README.md").path("README.md"),
            ],
            bar_id: "editor",
            drag_group: "editors",
            selected: active,
            variant: DraggableTabBarVariant::FrameLine,
            tab_max_width: Some(20),
            overflow: DraggableTabBarOverflow::ShrinkThenScroll { min_tab_width: 8 },
            show_file_icons: true,
            file_icon_style: FileIconStyle::NerdFontColored,
            show_close_buttons: true,
            show_overflow_controls: true,
            caps: CapStyle::Round.chars(),
            active_style: Style::new().fg(Color::Cyan).bold(),
            on_select: selected,
            on_close: closed,
            on_reorder: reordered,
        }
    }
}
```

### Image Chip Bar Pattern

Use `DraggableTabBar` as an image attachment chip bar above `TextArea`:

```rust
// Fragment. See examples/messenger.rs.
DraggableTabBar::new()
    .tabs(images.iter().enumerate().map(|(i, _)| {
        DraggableTab::new(format!("Image {}", i + 1))
            .closeable(true)
    }))
    .selected(None)           // No selected tab (no highlight)
    .close_symbol("x")
    .draggable(false)
    .focusable(false)
    .on_close(ctx.link().callback(Msg::RemoveImage))
    .height(Length::Auto)
```
