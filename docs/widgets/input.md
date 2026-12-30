# Input Widgets

State-style setters in this file use [StyleSlot semantics](../styling.md#state-style-slots):
`hover_style`, `focus_style`, `selection_style`, and prefixed variants replace
theme roles by default; matching `extend_*_style` setters patch over the scoped
theme role and `inherit_*_style` setters delegate to it.

## Shared interaction contract

Focusable input widgets share one interaction surface. Learn it on `Button`; it
holds on the other focusable widgets below (enforced by
`tests/interaction_parity.rs`):

| Prop | Meaning |
|------|---------|
| `disabled` | Reject pointer/keyboard interaction and mute chrome |
| `disabled_style` | Style patched when disabled (theme-muted by default) |
| `hover_style` | Hover overlay (`extend_*` / `inherit_*` / `*_style_slot`) |
| `focus_style` | Focus overlay (same slot family) |
| `focusable` | May own focus (default `true`; `Hyperlink` defaults to `false`) |
| `tab_stop` | Participates in Tab / Shift+Tab (default `true`) |
| `on_focus` / `on_blur` | Fired when focus enters / leaves the control |
| `on_key` | Focused key handler |

**`on_key` ordering:** the caller's handler runs first. Returning `true` consumes
the key; built-in navigation/activation runs only when it did not. Composites
(`Select`, `ComboBox`, `MultiSelect`, `Hyperlink`) compose the same way.

**Part-scoped styles:** composites keep honest `<part>_<state>_style` names
(`button_hover_style`, `input_focus_style`, `day_hover_style`, …) for chrome that
targets an inner part. Whole-control props above are separate from those prefixes.

**Group focus:** for "did focus enter this composite?" without holding local
state, use `ctx.has_focus_within()` / `has_focus_within_key()`.

**Roving focus:** `DatePicker` and `Radio` are one tab stop each (selected day /
active option). Arrows move within the control; see those widget sections.

## Button

Interactive button. To run a registered command, build the button in `view`
from the same registry used by [CommandPalette](overlays.md#commandpalette).

```rust
// Fragment. See examples/command_palette.rs.
Button::command(&ctx.command_registry(), "editor.save")
    .variant(ButtonVariant::Filled)
    .shortcut_style(Style::new().bold())
```

`Button::command(&CommandRegistry, impl Into<CommandId>)` takes the current
label, availability and [shortcut hints](../keybindings.md#layered-dispatch-rust-api).
An unknown id appears disabled with the id as its label. Rebuild the button after
changing a registration. Click, Enter and Space check the live registry before
execution. Calling `on_click` yourself replaces the command handler. On any
button, `shortcut` and `shortcut_bindings` only change the displayed text.

| Prop | Type | Description |
|------|------|-------------|
| `label` | `impl Into<Arc<str>>` | **Constructor** - button text |
| `variant` | `ButtonVariant` | Visual variant |
| `style` | `Style` | Idle style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focus style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `border_style` | `BorderStyle` | Idle border |
| `hover_border_style` | `Option<BorderStyle>` | Hover border |
| `focus_border_style` | `Option<BorderStyle>` | Focus border |
| `align` | `Align` | Label alignment |
| `padding` | `impl Into<Padding>` | Inner padding |
| `cap` | `CapStyle` | Caps at both ends of a `Filled` button, in the fill it shows (`CapStyle::Round` for a pill). Padding shrinks before the label; a button with no opaque fill, or too narrow for its label beside the caps, keeps square ends |
| `cap_behind` | `Color` | Color behind the caps, usually the surface the button sits on |
| `icon` | `impl Into<Arc<str>>` | Icon text before the label |
| `icon_style` | `Style` | Icon style |
| `icon_gap` | `u16` | Space between icon and label |
| `shortcut` | `impl Into<Arc<str>>` | Keyboard shortcut label |
| `shortcut_bindings` | `KeyBindings` | Keyboard shortcut alternatives (displayed canonically) |
| `shortcut_style` | `Style` | Shortcut style |
| `shortcut_gap` | `u16` | Space between label and shortcut |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `focusable` | `bool` | Whether button accepts focus |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `disabled` | `bool` | Disable button |
| `disabled_style` | `Style` | Style when disabled |
| `on_click` | `Callback<MouseEvent>` | Mouse click, plain `Enter`, or plain `Space` activation callback |
| `on_key` | `KeyHandler` | Key handler that can intercept focused keys before activation |

Focused buttons invoke `on_click` for mouse activation and for unmodified
`Enter` / `Space`. A custom `on_key` handler runs first; return `true` there to
consume the key without also firing `on_click`.

```rust
fn save_button(save: Callback<MouseEvent>) -> Button {
    Button::new("Save")
        .style(Style::new().fg(Color::White).bg(Color::Blue))
        .shortcut_bindings("ctrl+s, super+s".parse().unwrap())
        .focus_style(Style::new().fg(Color::White).bg(Color::rgb(0, 0, 128)).bold())
        .on_click(save)
}
```

---

## DragSource

Wrapper that turns a single child into a generic drag source.

With `.focusable(true)`, Enter or Space picks up the focused source. Its child
stays visible in place, even with a pointer preview configured. Pickup calls
`on_drag_start` once with the center cell, then `on_drag_started` if it returned
a payload. Focus stays on the source. Use stable keys for both source and target.

- Right or Down goes to the next compatible destination in tree order. Left or
  Up goes back. Both wrap. Pickup starts on the enclosing target if compatible,
  otherwise the first available target.
- Home selects **before**, End selects **after**. Enter or Space drops once.
- Esc cancels before an enclosing modal handles Esc. Tab and Shift+Tab cancel
  and continue normal traversal. A pointer press or losing focus also cancels.

The selected destination uses reverse video and announces its insertion side.
Set a semantic name on each target and show a placement hint from `on_drag_over`.
Run `cargo run --example keyboard_workspace` to reorder panels and undo a move.

| Prop | Type | Description |
|------|------|-------------|
| `child` | `impl Into<Element>` | Wrapped draggable content |
| `focusable` | `bool` | Enable keyboard pickup when `on_drag_start` is set (default false) |
| `tab_stop` | `bool` | Include the focusable source in Tab traversal (default true) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained or lost |
| `on_drag_start` | `Fn(DragStartEvent) -> Option<Box<dyn DragPayload>>` | Drag-start handler that returns payload; `None` aborts drag. `x`/`y` is where the threshold was exceeded, `from_x`/`from_y` where the button went down, and `from_local_x`/`from_local_y` the same point relative to the source as it was laid out at press time (use it to pick what was grabbed) |
| `on_drag_cancel` | `Callback<DragCancelEvent>` | Fired when drag is canceled or dropped on invalid target |
| `on_drag_started` | `Callback<DragStartedEvent>` | Fired once when the drag activates (after the movement threshold); includes `payload` |
| `drag_group` | `impl Into<Arc<str>>` | Optional compatibility group |
| `clear_drag_group` | `()` | Remove group restriction |
| `preview` | `DragPreview` | `Label` text near pointer, `SourceSnapshot` (layout slot collapses per `drag_slot`; float preview copies cells and may leave the viewport, clipped at the edges), `Element` (renders `preview_element` live on every frame while dragging, clearing its screen rect first so underlying cells cannot bleed through), or `None` |
| `preview_label` | `impl Into<Arc<str>>` | Convenience for `DragPreview::Label` |
| `preview_snapshot` | `()` | Convenience for `DragPreview::SourceSnapshot` |
| `preview_element` | `impl Into<Element>` | Set a live preview element and switch preview mode to `DragPreview::Element` |
| `preview_anchor` | `DragPreviewAnchor` | How a floating `DragPreview::Element` tracks the pointer: `Free` (follows pointer minus grab offset, default), `VerticalRail` (locks X to source column), `HorizontalRail` (locks Y to source row), or `CursorOffset(dx, dy)` |
| `hide_source_while_dragging` | `bool` | Whether to hide the source child while dragging (`true` by default). `false` keeps the source painted at its normal layout size; `drag_slot` applies only while the source is hidden |
| `no_preview` | `()` | Convenience for `DragPreview::None` |
| `drag_slot` | `DragSlot` | Hole left while the source is hidden: `Collapse` (0 main-axis cells) or `Specified(Length)` using the same `Length` rules as stack children (`Auto`, `Px`, `Percent`, `Flex`). Ignored when `hide_source_while_dragging` is `false`. In `VStack`/`HStack` the stack axis applies; elsewhere use `drag_slot_axis`. |
| `drag_slot_collapse` | `()` | Same as `drag_slot(DragSlot::Collapse)` |
| `drag_slot_length` | `Length` | Same as `drag_slot(DragSlot::Specified(len))` |
| `drag_slot_axis` | `DragSlotAxis` | `Vertical` or `Horizontal`: which axis `Fixed`/`Collapse` apply to when measured outside a stack (default: vertical) |
| `dragging_style` | `Style` | Overlay while dragging: first-frame tint, reserved slot fill when using `SourceSnapshot`, and label/none preview modes |
| `extend_dragging_style` / `inherit_dragging_style` | `Style` / `()` | Extend or inherit the drag-source theme role for the dragging overlay |
| `preview_max_width` | `Option<u16>` | Optional width cap for the floating `SourceSnapshot` (`None` = full source width) |
| `preview_max_height` | `Option<u16>` | Optional height cap for the floating preview (`None` = full source height) |
| `preview_max_size` | `(Option<u16>, Option<u16>)` | Set both optional caps (`None` per axis = uncapped) |
| `threshold` | `u16` | Set the same movement threshold on both axes (default: `3` cells) |
| `drag_threshold` | `(columns: u16, rows: u16)` | Set axes separately; reaching either starts the drag. Use `(3, 1)` for three columns or one row. A zero threshold starts on the first drag event. |
| `disabled` | `bool` | Disable drag behavior (default: `false`) |

```rust
DragSource::new()
    .focusable(true)
    .child(Text::new("main.rs"))
    .on_drag_start(|ev| {
        let _ = (ev.x, ev.y);
        Some(Box::new(String::from("main.rs")) as Box<dyn DragPayload>)
    })
    .preview_label("main.rs")
    .threshold(3)
```

---

## DropTarget

Wrapper that marks a single child as a generic drop zone.

| Prop | Type | Description |
|------|------|-------------|
| `child` | `impl Into<Element>` | Wrapped drop-zone content |
| `on_drag_over` | `Callback<DragOverEvent>` | Fired when compatible payload hovers target |
| `on_drag_leave` | `Callback<DragLeaveEvent>` | Fired when active drag leaves target |
| `on_drop` | `Callback<DropEvent>` | Fired on successful drop |
| `accept_group` | `impl Into<Arc<str>>` | Restrict accepted source group |
| `clear_accept_group` | `()` | Accept all groups (`None`) |
| `can_accept` | `PayloadAcceptFn` | Optional payload predicate |
| `can_accept_with` | `Fn(&dyn DragPayload) -> bool` | Closure form of payload predicate |
| `clear_can_accept` | `()` | Remove payload predicate |
| `highlight` | `DropHighlight` | `None`, `Fill`, `Placeholder` (bordered frame), or `Overlay` (tint after children) |
| `highlight_style` | `Style` | Style for `Fill` / `Placeholder` / `Overlay` |
| `extend_highlight_style` / `inherit_highlight_style` | `Style` / `()` | Extend or inherit the active drop-target theme role for the drop highlight |
| `highlight_fill` | `Style` | `highlight(DropHighlight::Fill)` + `highlight_style` |
| `highlight_placeholder` | `Style` | `highlight(DropHighlight::Placeholder)` + `highlight_style` |
| `highlight_overlay` | `Style` | `highlight(DropHighlight::Overlay)` + `highlight_style` |
| `drop_slot` | `DropSlot` | `Child` (render child normally, default) or `SourcePreview` (replace child with the dragged card's snapshot; cursor float is suppressed) |
| `drop_slot_source_preview` | `()` | Shorthand for `drop_slot(DropSlot::SourcePreview)` |
| `disabled` | `bool` | Disable drop behavior (default: `false`) |

`on_drag_over` is emitted on **every** pointer move while a compatible drag hovers this target (not only on enter). Use `DragOverEvent::local_y` (offset from the drop target’s top edge) with a row-height estimate to place a single insertion line; `local_x`/`local_width` give the horizontal position, e.g. for nesting depth in a tree. `DropEvent` uses the same conventions. Local coordinates are measured from the target's true origin, so they stay correct when the target is scrolled partially out of a `ScrollView`.

```rust
// Fragment. See examples/drag_drop_kanban.rs.
DropTarget::new()
    .child(Text::new("Drop here"))
    .accept_group("files")
    .can_accept_with(|payload| payload.downcast_ref::<String>().is_some())
    .on_drop(ctx.link().callback(|ev| Msg::Dropped(ev.payload)))
```

Keyboard destinations are visible, enabled targets with an `on_drop` callback
in the source's overlay and focus scope. They add no tab stops. The same
`accept_group` and `can_accept` checks apply at pickup, movement and drop.
Changing the destination emits leave before over. Changing only the insertion
side emits over again. A successful drop emits drop then leave.

During a keyboard drag a screen reader hears the source and the chosen destination
by the first name in their content. Set `semantic_name` on a wrapper to choose
another one, or when its content has none.

For sortable lists, wrap each item in a target. Both `DragOverEvent` and
`DropEvent` expose `.insertion(axis)`. Use `tui_lipan::DragSlotAxis::Vertical`
for rows or `Horizontal` for columns. A pointer chooses the nearer half of
the item. The explicit keyboard choice works even on a one-cell item.
The returned [DropInsertion](../enums.md#dropinsertion) computes the slot
before removal with `.index(target)` or after removal with
`.move_index(source, target)` for a move within one list. See the complete
[workspace example](../../examples/keyboard_workspace.rs).

**Examples:** `examples/sidebar_tabs.rs`, `examples/drag_drop_kanban.rs`

---

## MouseRegion

Wrapper that adds pointer callbacks to an arbitrary child subtree. See
[nested MouseRegion routing](layout.md#mouseregion) for click capture,
press observation and hover across child controls.

| Prop | Type | Description |
|------|------|-------------|
| `child` | `impl Into<Element>` | Wrapped content |
| `on_click` | `Callback<MouseRegionEvent>` | Left-button click after press and release on the same region |
| `on_context_menu` | `Callback<MouseRegionEvent>` | Right-button press accepted by the region hit test; owns drag/release without changing focus |
| `on_mouse_down` | `Callback<MouseRegionEvent>` | Left-button press |
| `on_mouse_up` | `Callback<MouseRegionEvent>` | Left-button release over the region |
| `on_mouse_move` | `Callback<MouseMoveEvent>` | Pointer movement over the region |
| `on_drag_start` | `Callback<MouseDragEvent>` | First left-button drag tick after the click threshold is exceeded |
| `on_drag` | `Callback<MouseDragEvent>` | Every left-button drag tick after drag start |
| `on_drag_end` | `Callback<MouseDragEvent>` | Left-button release after a drag started |
| `drag_requires_mods` | `KeyMods` | Require modifiers before left-button drag callbacks can start |
| `on_right_drag_start` | `Callback<MouseDragEvent>` | First right-button drag tick after the click threshold is exceeded |
| `on_right_drag` | `Callback<MouseDragEvent>` | Every right-button drag tick after drag start |
| `on_right_drag_end` | `Callback<MouseDragEvent>` | Right-button release after a drag started |
| `right_drag_requires_mods` | `KeyMods` | Require modifiers at right-button press, allowing extras; an ineligible drag-only region lets lower right-button targets through passthrough layers/overlays. Does not gate its own context-menu callback |
| `bubble_mouse_down` | `bool` | Also emit `on_mouse_down` for descendant presses without consuming them |
| `capture_click` | `bool` | Capture clicks over interactive descendants |
| `capture_requires_mods` | `KeyMods` | Capture pointer handling over descendants while modifiers are held |
| `hover_style` | `Style` | Style underlay while hovered (also `extend_hover_style` / `inherit_hover_style` / `hover_style_slot`) |
| `hover_effect` | `VisualEffect` | Append a post-processing effect. Repeat to combine effects |
| `disabled` | `bool` | Disable pointer behavior (default: `false`) |

Hover covers the full wrapped subtree, including interactive descendants.
Click routing remains child-first unless `capture_click(true)` is set. Plain
layout and text children are non-interactive, so they do not require capture.

Drag callbacks use the same click-cancel threshold as built-in draggable widgets,
so a single click does not emit drag-start, drag, or drag-end callbacks.
`MouseDragEvent` includes the global and local drag origin, current global and
local coordinates, delta since the previous drag tick, target size, and
modifiers. Modifier requirements are subset checks: `KeyMods::ALT` means Alt must
be held, while unrelated extra modifiers are allowed.
Use `capture_requires_mods(KeyMods::ALT)` with modifier-gated wrapper gestures
around terminals or text widgets so Alt-click/Alt-drag does not start child
selection or forward a terminal mouse report.

```rust
// Fragment. See examples/paint.rs.
MouseRegion::new()
    .on_drag_start(ctx.link().callback(|ev: MouseDragEvent| Msg::Begin(ev.local_x, ev.local_y)))
    .on_drag(ctx.link().callback(|ev: MouseDragEvent| Msg::Draw(ev.local_x, ev.local_y)))
    .on_drag_end(ctx.link().callback(|_| Msg::End))
    .child(AsciiCanvas::blank(40, 12))
```

---

## KeyCapture

Run `cargo run --example keyboard_workspace` and activate **Record a shortcut**.
The modal shows the recording state and the escape key. Tab records a binding.
Esc is declined by the capture and closes the modal without changing the last
binding. Both paths return focus to the link.

Invisible focus target that hands every key to one handler. Use it where a view needs keyboard
input without a visible control: a shortcut recorder, a "press any key" prompt, or a card whose
keys are all app-defined.

| Prop | Type | Default | Description |
|------|------|---------|-------------|
| `on_key` | `KeyHandler` | none | Receives each key while focused; return `true` to consume it |
| `on_mouse_binding` | `Callback<KeyBinding>` | none | Receives each wheel notch and each press of the middle, a side or an extra button while focused, as a [mouse shortcut](../keybindings.md#mouse-shortcuts) |
| `tab_stop` | `bool` | `true` | When `false`, focusable by key or click but skipped by Tab |
| `disabled` | `bool` | `false` | A disabled target cannot take focus |
| `on_focus` | `Callback<()>` | none | Fired when the target gains focus |
| `on_blur` | `Callback<()>` | none | Fired when the target loses focus |
| `width` / `height` | `Length` | `Auto` | `Auto` measures zero, so the target takes no space |

It draws nothing. While it holds focus, keys reach `on_key` before anything else sees them:
framework and app command chords (including a key that would start one), clipboard shortcuts,
overlay dismissal, component `on_key` handlers, and focus traversal. Tab and Esc are included, so a
recorder can bind them. A consumed key also cancels any chord in progress. Keys the handler
declines, Esc included, continue through normal dispatch as if the target were not there. Place it
inside the card it serves; a capturing overlay gives it focus automatically when it is the
overlay's first tab stop.

```rust
// Fragment. See examples/keyboard_workspace.rs.
KeyCapture::new()
    .on_key(ctx.link().key_handler(|key| Some(Msg::Recorded(KeyBinding::from_key_event(key)))))
    .key("recorder")
```

`on_mouse_binding` takes the wheel from everything under the pointer, so set it only while a shortcut
is being recorded. Left and right clicks still work.

Give it a `semantic_name` to announce what it records. Scripts can focus it by
`automation_id` even though it has no area to click.

---

## Hyperlink

Clickable text link built on top of `Button` with link-style defaults.
Opt in with `.focusable(true)`. The focused link tries `on_key` first. If it
declines, Enter or Space activates the link once. Shift is accepted with either
key. Other modifiers leave the key available to shortcuts.

| Prop | Type | Description |
|------|------|-------------|
| `label` | `impl Into<Arc<str>>` | **Constructor** - visible link text |
| `href` | `Arc<str>` | Optional URL metadata emitted in callbacks |
| `style` | `Style` | Idle style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focus style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `disabled_style` | `Style` | Style when disabled |
| `visited_style` | `Style` | Style overlay when `visited: true` |
| `align` | `Align` | Label alignment |
| `padding` | `impl Into<Padding>` | Inner padding |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `focusable` | `bool` | Whether link accepts focus (default false) |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `disabled` | `bool` | Disable interaction |
| `visited` | `bool` | Mark link as visited |
| `on_activate` | `Callback<HyperlinkEvent>` | Emits on click, `Enter`, and `Space` |
| `on_key` | `KeyHandler` | Caller-first key handler (returning `true` skips activation) |

```rust
// Fragment. See examples/keyboard_workspace.rs.
Hyperlink::new("Open docs")
    .focusable(true)
    .href("https://example.com/docs")
    .visited(self.docs_opened)
    .visited_style(Style::new().fg(Color::Magenta).underline())
    .on_activate(ctx.link().callback(Msg::OpenLink))
```

`HyperlinkEvent` contains:
- `label: Arc<str>`
- `href: Option<Arc<str>>`

Open the destination explicitly from component logic:

```rust
// Fragment. See examples/keyboard_workspace.rs.
if let Some(url) = ev.href.as_deref() {
    let _ = tui_lipan::utils::open_url(url);
}
```

---

## Input

Single-line text input field.

`Input` inherits its caret shape and hardware color from the nearest active
theme's `CaretPalette`. Use `caret_shape(...)` or `caret_color(...)` when this
input needs an explicit override. `SearchPalette` query inputs follow the same
inheritance unless their `input_caret_shape(...)` or `input_caret_color(...)`
setter is used.

> **Cursor and state:** `Input::new(value)` is the normal path — store a plain `String` in component state and update it from `on_change`. The runtime preserves cursor position and selection across rerenders, and moves the cursor to the end when your app replaces the value externally. Use `Input::bound(&state)` (or `.bind(&state)`) with a `TextInput` state bundle when your app needs to own, inspect, or drive cursor and selection directly.

| Prop | Type | Description |
|------|------|-------------|
| *(constructor)* | `impl Into<Arc<str>>` | `Input::new(value)` — current text (cursor starts at end, then preserved by the runtime) |
| *(constructor)* | `&TextInput` | `Input::bound(state)` — controlled value, cursor, and anchor from state |
| `.bind(state)` | `&TextInput` | Apply controlled cursor, anchor, and value from state onto an existing `Input` |
| `cursor` | `usize` | Controlled byte cursor position |
| `anchor` | `Option<usize>` | Controlled selection anchor (for text selection) |
| `caret_shape` | `CaretShape` | Override the active theme's cursor shape (`Block`, `Bar`, or `Underline`) |
| `caret_color` | `Option<Color>` | Override the active theme's OSC 12 cursor color (terminal support required) |
| `style` | `Style` | Idle style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focused style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `selection_style` | `Style` | Text selection style |
| `extend_selection_style` / `inherit_selection_style` | `Style` / `()` | Extend or inherit the text-selection theme role instead of replacing it |
| `placeholder` | `String` | Placeholder when empty |
| `border` | `bool` | Draw border (default: `true`) |
| `border_style` | `BorderStyle` | Border appearance when `border` is `true` |
| `error` | `Option<impl Into<Arc<str>>>` | Error message below the field when at least two rows fit |
| `reserve_error_row` | `bool` | Reserve the error row even without a message when at least two rows fit |
| `mask` | `Option<char>` | Masking character (e.g., `'*'` for passwords) |
| `read_only` | `bool` | Allow selection but block keyboard input |
| `focusable` | `bool` | Whether input accepts focus; mouse selection and copy shortcuts still work when false |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `on_change` | `Callback<InputEvent>` | Emits value, cursor, and anchor on each edit |
| `on_submit` | `Callback<InputEvent>` | Emits current value, cursor, and anchor on plain `Enter` (no modifiers) while focused and editable and consumes the key; disabled/read-only inputs do not submit, and `key_interceptor` runs first and may consume `Enter` |
| `on_context_menu` | `Callback<MouseEvent>` | Right-button press in the content viewport before clipboard handling; preserves caret and selection |
| `on_edit` | `Callback<TextEditEvent>` | Emits structured edit events |
| `key_interceptor` | `KeyHandler` | Runs before text insertion |

**Standard pattern** — store a `String` in component state and use `Input::new`:

```rust
// Fragment. See examples/inputs.rs.
struct State {
    query: String,
}

fn view(&self, ctx: &Context<Self>) -> Element {
    Input::new(ctx.state.query.clone())
        .placeholder("Search...")
        .style(Style::new().fg(Color::White))
        .focus_style(Style::new().fg(Color::White).bg(Color::indexed(237)))
        .on_change(ctx.link().callback(|ev: InputEvent| Msg::QueryChanged(ev.value.to_string())))
}
```

**Controlled cursor/selection** — store a `TextInput` in component state and use `Input::bound` when your app needs to inspect or drive the cursor/selection:

```rust
// Fragment. See examples/inputs.rs.
struct State {
    query: TextInput,
}

fn create_state(&self, _props: &Self::Properties) -> Self::State {
    State { query: TextInput::new("") }
}

fn view(&self, ctx: &Context<Self>) -> Element {
    Input::bound(&ctx.state.query)
        .placeholder("Search...")
        .on_change(ctx.link().callback(Msg::QueryChanged))
}

fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::QueryChanged(ev) => {
            ev.apply_to(&mut ctx.state.query);
            Update::render()
        }
    }
}
```

> `caret_color` uses OSC 12. Set `TUI_LIPAN_OSC12=0` to disable if your terminal doesn't support it.

**Undo/Redo:** `Ctrl+Z`, `Ctrl+Shift+Z`, `Ctrl+Y` (also handles raw control codes).

**Line editing:** bind `delete_to_line_start`, `delete_to_line_end`, or `delete_word_left` to give `Input`, `TextArea`, and `SearchPalette` filters shortcuts such as `Ctrl+U`, `Ctrl+K`, and `Ctrl+W`; see [Keybindings](../keybindings.md).

---

## TextArea

Multi-line text editor. Start with `TextArea::bound(&editor).preset(TextAreaPreset::Code)`
for source editing. Wire `on_change` to apply the event to the bound editor.
The [presets](../enums.md#textareapreset) also cover prose and read-only review.
Apply overrides after the preset, including any custom gutter. With no preset,
Tab still traverses focus and Enter follows the configured newline binding.

Run `cargo run --example code_editor` to try a one-based Ctrl+G line and column
prompt, block indentation, line comments, [folding and multiple cursors](../text-editing.md#folding-and-multiple-cursors). The [editor commands](../text-editing.md#logical-lines-and-positions)
use zero-based coordinates.

> **Cursor and state:** `TextArea::new(value)` is the normal path — store a plain `String` in component state and update it from `on_change`. The runtime preserves cursor position and selection across rerenders, and moves the cursor to the end when your app replaces the value externally. Use `TextArea::bound(&state)` (or `.bind(&state)`) with a `TextEditor` state bundle when your app needs to own, inspect, or drive cursor and selection directly.

| Prop | Type | Description |
|------|------|-------------|
| *(constructor)* | `impl Into<Arc<str>>` | `TextArea::new(value)` — current text (cursor preserved by the runtime) |
| *(constructor)* | `&TextEditor` | `TextArea::bound(state)` — controlled value, cursor, and anchor from state |
| `on_gutter_click` | `Callback<usize>` | Left press in the gutter. Receives the zero-based source line and suppresses cursor placement. |
| `folded_lines` | `impl IntoIterator<Item = Range<usize>>` | Collapse zero-based logical line ranges, leaving each header visible. Defaults to no folds. |
| `preset` | `TextAreaPreset` | Apply Prose, Code or Review settings in builder order |
| `go_to_position` | `TextPosition` | Resolve line and scalar column in the current value, control the cursor and clear selection |
| `.bind(state)` | `&TextEditor` | Apply controlled cursor, anchor, and value from state onto an existing `TextArea` |
| `value` | `impl Into<Arc<str>>` | Current text value |
| `cursor` | `usize` | Controlled byte cursor position |
| `anchor` | `Option<usize>` | Controlled selection anchor |
| `caret_shape` | `CaretShape` | Override the active theme's cursor shape; Vim-enabled TextAreas use mode-aware defaults when the resolved shape is `Block` |
| `caret_color` | `Option<Color>` | Override the active theme's OSC 12 cursor color |
| `line_numbers` | `bool` | Show line number gutter |
| `line_number_mode` | `TextAreaLineNumberMode` | `Absolute` by default; `Relative` shows Vim-style distances from the cursor line while keeping the cursor line absolute |
| `gutter_inset` | `u16` | Empty cells before the gutter / line numbers |
| `line_bar` | `impl Fn(usize, &Theme) -> Option<Color> + 'static` | Mark each visible wrap of a zero-based source line with a heavy left stroke. Return `None` to skip a line. Uses a touching border, frame decoration, vertical divider or single-cell splitter handle, then an existing blank gutter cell. Reserves no width. Hover and drag keep the handle visible. |
| `wrap` | `bool` | Word wrap (default: true) |
| `scroll_offset` | `usize` | Controlled vertical scroll |
| `scroll_to_line` | `usize` | Zero-based logical/source line target; resolves through wrapped visual rows |
| `scroll_behavior` | `ScrollBehavior` | `Instant` by default; opt into smooth `scroll_to_line` movement |
| `scroll_transition` | `TransitionConfig` | Shortcut for smooth line-target movement |
| `scroll_wheel` | `bool` | Mouse wheel scrolling |
| `scroll_wheel_multiplier` | `u16` | Override the app-wide wheel line multiplier for this TextArea |
| `scrollbar` | `bool` | Vertical scrollbar |
| `scrollbar_config` | `ScrollbarConfig` | Full scrollbar configuration (variant, gap, thumb, thumb styles) |
| `h_scrollbar` | `bool` | Horizontal scrollbar (only when `wrap: false`) |
| `style` | `Style` | Idle style |
| `focus_style` | `Style` | Focused style |
| `selection_style` | `Style` | Text selection style |
| `extend_selection_style` / `inherit_selection_style` | `Style` / `()` | Extend or inherit the text-selection theme role instead of replacing it |
| `show_selection_when_unfocused` | `bool` | Keep the active anchor/cursor selection visible after focus leaves the `TextArea` (`true` by default; pass `false` to opt out) |
| `unfocused_selection_style` / `extend_unfocused_selection_style` / `inherit_unfocused_selection_style` / `unfocused_selection_style_slot` | `Style` / `Style` / `()` / `StyleSlot` | Replace, extend, inherit, or directly set the visible selection style while unfocused; inherited/default slots resolve against the text-selection theme role |
| `placeholder` | `impl Into<Arc<str>>` | Placeholder when empty |
| `border` | `bool` | Draw border (default: `false`) |
| `border_style` | `BorderStyle` | Border appearance when `border` is `true` |
| `placeholder_style` | `Style` | Placeholder style |
| `focus_placeholder_style` | `Style` | Placeholder when focused |
| `read_only` | `bool` | Move, select and copy, but never change the text. See [read-only text](#read-only-text) |
| `triple_click_mode` | `TripleClickSelectionMode` | Triple-click selects a line or paragraph |
| `newline_binding` | `TextAreaNewlineBinding` | Enter key behavior |
| `clear_bindings` | `KeyBindings` | Per-widget clear shortcuts; clear is an internal undoable replace edit |
| `vim_motions` | `bool` | Enable TextArea-only Vim-style Insert/Normal/Visual/VisualLine motion mode (default: `false`) |
| `vim_keymap` | `TextAreaVimKeymap` | Widget-local Vim key remaps to canonical Vim command characters |
| `vim_config` | `TextAreaVimConfig` | Vim-only rendering options: search bar, search match/current-match styles, current-line highlighting, and current line-number/gutter styling |
| `on_change` | `Callback<TextAreaEvent>` | Emits value, cursor, anchor on each edit |
| `on_context_menu` | `Callback<MouseEvent>` | Right-button press in the content viewport before clipboard handling; preserves caret and selection |
| `on_edit` | `Callback<TextEditEvent>` | Structured edit events |
| `on_vim_mode_change` | `Callback<TextAreaVimMode>` | Emits `Insert`/`Normal`/`Visual`/`VisualLine` transitions when `vim_motions(true)` is enabled |
| `sentinels` | `Vec<TextAreaSentinel>` | Custom inline PUA tokens (`SENTINEL_BASE` + index in value) |
| `on_sentinels_change` | `Callback<Vec<TextAreaSentinel>>` | Fires when the list is pruned (e.g. user deleted a token) |
| `on_sentinel_event` | `Callback<Vec<SentinelEvent>>` | Lifecycle events with stable ids (e.g. `Deleted`) |
| `on_sentinel_click` | `Callback<TextAreaSentinelClickEvent>` | Fires when an inline image or custom sentinel placeholder is clicked |
| `decoration` / `decorations` | `TextAreaDecoration` / `impl IntoIterator<Item = TextAreaDecoration>` | Byte-range overlays for ranges, whole lines, and underline markers |
| `virtual_text` / `virtual_texts` | `TextAreaVirtualText` / `impl IntoIterator<Item = TextAreaVirtualText>` | Non-editable inline inlay hints and EOL diagnostics |
| `gutter` | `TextAreaGutter` | Compose line numbers, signs, and custom gutter columns |
| `key_interceptor` | `KeyHandler` | Runs before text editing, and before navigation keys in read-only text |
| `on_scroll` | `Callback<ScrollEvent>` | Scroll event with metrics |
| `on_scroll_to` | `Callback<usize>` | Target scroll offset |
| `color_strategy` | `impl TextAreaColorStrategy` | Syntax highlighting strategy, including `LipanSyntax` or `SyntectStrategy` |
| `language` | `impl Into<Arc<str>>` | Language hint for the strategy |
| `theme` | `impl Into<Arc<str>>` | Syntax theme name for strategies such as Syntect |
| `images` | `Vec<ImageContent>` | Attached images |
| `on_images_change` | `Callback<Vec<ImageContent>>` | Images list updated |
| `image_mode` | `TextAreaImageMode` | `Inline` or `Attachment` |
| `image_placeholder` | `String` | Placeholder text for inline images |
| `image_placeholder_style` | `Style` | Inline image placeholder style |
| `image_placeholder_hover_style` | `Style` | Style patched over hovered inline image placeholders |
| `on_image_paste` | `Callback<ImageContent>` | Legacy: image pasted via Ctrl+V |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `focusable` | `bool` | Accept keyboard focus; mouse selection and copy shortcuts still work when false |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `indent_selection` | `bool` | Enable line indentation for Tab with a selection and outdent for Shift+Tab when space or tab insertion is enabled |
| `auto_indent` | `bool` | Carry the current indentation into a new line |
| `line_comment` | `impl Into<Arc<str>>` | Set a marker such as `//` for Ctrl+/. Empty or whitespace-containing markers disable the shortcut |
| `tab_width` | `u8` | Insert spaces to the next column multiple when Tab is pressed; `0` disables |
| `insert_tab` | `bool` | Insert a literal tab character instead of moving focus |
| `tab_display_width` | `u8` | Display width of literal tab characters (default: `8`) |

Use `ctx.text_area_scrollbars(key)` to read the resolved scrollbar visibility
for a keyed `TextArea` from the previous frame. Unkeyed `TextArea` widgets are
not tracked, and the first frame returns `ScrollbarVisibility::default()`.

`scroll_to_line(line)` is a declarative one-shot target for a zero-based logical
line. With wrapping enabled, it scrolls to that line's first visual row and
clamps out-of-range targets to the available content. Smooth behavior applies
only to this explicit target; use `ScrollBehavior::smooth_adaptive()` when you
want duration to scale with the resolved row distance. Controlled `scroll_offset`
and cursor auto-scroll stay immediate, and user scrolling/editing cancels an
active target animation.

`clear_bindings(bindings)` adds per-widget single-key shortcuts for clearing all
text. The clear runs inside the `TextArea` editor instead of requiring the app
to replace the controlled value, preserving the widget's undo history; undo
restores the previous text, cursor, and selection. `key_interceptor` runs before
clear, and a matching clear binding wins over keymap clipboard bindings for
that key. Clear emits the normal `on_change` and `on_edit` callbacks with a
replace edit.

```rust
// Fragment. See examples/text_area.rs.
// Standard path: runtime preserves cursor & selection across rerenders
TextArea::new(ctx.state.content.clone())
    .line_numbers(true)
    .wrap(false)
    .h_scrollbar(true)
    .on_change(ctx.link().callback(|ev: TextAreaEvent| Msg::TextChanged(ev.value.to_string())))
```

### Read-only text

A focused `TextArea` with `read_only(true)`, or without `on_change`, has a caret that moves
with the [movement and selection actions](../keybindings.md#keymapconf-text-input--app-actions) of an editable area.
`PageUp`, `PageDown`, `j` and `k` work too, as in `DocumentView`. Shift extends the selection
and Copy takes it. No key, paste or semantic action can change the text, and Vim motions
stay off.

- The caret is drawn after the first of these keys, while the area has focus. Focus, clicks
  and scrolling alone do not show it.
- The area and any `ScrollView` or `PanView` around it scroll to keep the caret in view. The
  wheel leaves the caret behind. The next movement starts from the rows on screen, and
  extending a selection starts from the caret.
- `on_key`, component `on_key`, app commands and framework shortcuts see each key first. A
  key that only an enclosing `ScrollView` or `PanView` would take moves the caret until it
  reaches the end of the text, then scrolls that view.
- `on_editor_state_change` reports the caret and selection. `on_change`, if set, reports them
  too, with the text unchanged. A `cursor` you set applies again only when you change it.
  When the text changes, the caret stays with the text around it.

To leave the keys alone, return `true` from `key_interceptor` or `on_key` for the ones you
handle, or use `focusable(false)`. Mouse selection and Copy still work.

### TextArea editor primitives

Keyed `TextArea`s expose previous-frame geometry with
`ctx.text_area_metrics(key) -> Option<TextAreaMetrics>`. Metrics use
`tui_lipan::Rect` and byte offsets plus `TextPosition` projections; the first
frame, missing keys, and unkeyed text areas return `None`.

`TextArea::decoration` / `decorations` accept byte-range
`TextAreaDecoration`s. `Range`, `WholeLine`, and `Underline` styles render
through the normal overlay path before selection; `Underline` also enables the
underline modifier automatically. Virtual text has its own builders.

```rust
use tui_lipan::TextAreaVirtualText;

TextArea::new("compute(42)")
    .virtual_text(TextAreaVirtualText::inline(8, vec![Span::new("x: ")]))
    .virtual_texts([TextAreaVirtualText::eol(11, vec![Span::new(" → i32")])])
```

`TextArea::virtual_text` / `virtual_texts` accept `TextAreaVirtualText` for
non-editable inlay hints and diagnostics. `VirtualTextPlacement::Inline` inserts
styled columns before the anchor byte and shifts later visual columns without
changing the buffer. A cursor at the anchor renders after the inline virtual
text, while mouse clicks inside the virtual columns clamp to the anchor byte.
`VirtualTextPlacement::Eol` appends styled text after the logical line's final
visual row and does not participate in wrapping. Inline hints consume wrap
width. `TextAreaCursorMetrics::position` stays buffer-based while its `rect`
includes inline width. Selection, undo and clipboard text omit virtual content.
A sentinel occupies a real character in the value even when its label spans
many cells. Anchor a hint at the sentinel's starting byte to place it before
the label, or immediately after that character to place it after the label.
Recompute hint anchors after source edits. See `text_area_virtual_text` and
`text_area_sentinels` in the [examples](../examples.md).

Use `TextAreaGutter::new().line_numbers(...).signs(...)` with
`TextArea::gutter` to compose line numbers with sign/custom columns. Existing
`line_numbers`, `line_number_mode`, `gutter_lines`, and `gutter_inset` builders
remain supported.

### Vim motions

`TextArea::vim_motions(true)` enables an opt-in, widget-layer modal motion mode
for that `TextArea` only. Existing apps keep plain TextArea behavior unless they
enable it. An enabled TextArea starts in `TextAreaVimMode::Normal`; `i`, `a`,
`I`, or `A` enter Insert, `v` toggles characterwise Visual selection mode from
Normal/Visual, and `V` enters linewise Visual selection mode from Normal. Use
`on_vim_mode_change` to update app-owned status bars, frame headers, or other
mode-aware chrome.

When the resolved caret shape is `Block`, Vim mode uses a steady block cursor for
Normal, Visual, and VisualLine, and a steady vertical bar for Insert. Non-Vim
TextAreas keep the regular caret behavior, including selection-driven cursor
hiding for non-Vim selections.

| Mode | Key | Behavior |
|------|-----|----------|
| Insert | `Esc` | Switch to `TextAreaVimMode::Normal` |
| Insert | other keys | Existing TextArea editing behavior |
| Normal | `Esc` | Clear pending count/command or hide visible search feedback, stay Normal |
| Normal | `1..9`, then `0..9` | Build a count prefix for motions |
| Normal | `0` | Move to current logical line start when no count is pending |
| Normal | `h` / `l` | Move left/right by character |
| Normal | `j` / `k` | Move down/up; wrapped TextAreas use visual-line navigation where available |
| Normal | `w` / `b` / `e` | Move to next word start, previous word start, or word end; punctuation runs and word characters are separate |
| Normal | `W` / `B` / `E` | Move by Vim WORDs: contiguous non-whitespace runs such as `open-code` or `path/to/file` |
| Normal | `$` | Move to current logical line end |
| Normal | `gg` / `G` | Move to first/last line; counts target one-based line numbers (`Ngg`, `NG`) |
| Normal | `v` | Enter `TextAreaVimMode::Visual` and anchor the selection at the cursor |
| Normal | `V` | Enter `TextAreaVimMode::VisualLine` and select whole logical lines |
| Normal | `i` / `a` | Enter Insert at the cursor / after moving right once if possible |
| Normal | `I` / `A` | Enter Insert at first non-blank / end of the current logical line |
| Normal | `u` | Undo the previous edit group |
| Normal | `ctrl+r` | Redo the next edit group |
| Normal | `yy` | Yank the current logical line (`y` enters operator-pending mode) |
| Normal | `d{motion}` / `dd` | Delete a motion range / whole logical lines, yanking before delete |
| Normal | `c{motion}` / `cc` | Delete a motion range / whole logical lines, yank it, and enter Insert |
| Normal | `dw` / `cw` | Delete/change by Vim word motion; `cw` changes the current word |
| Normal | `x` / `X` | Delete characters after / before the cursor, yanking before delete |
| Normal | `o` / `O` | Open a new indented line below / above and enter Insert |
| Normal | `p` / `P` | Paste after / before the cursor or current logical line |
| Normal | `.` | Repeat the last Vim change command supported by TextArea |
| Normal | `/text` `Enter` / `?text` `Enter` | Search forward / backward; `Esc` cancels pending search input |
| Normal | `n` / `N` | Repeat the last search in the same / opposite direction |
| Normal | `m{a-z}` | Set a mark at the current byte cursor |
| Normal | `'a` / `` `a `` | Jump to mark line first non-blank / exact mark cursor |
| Normal | `"{reg}` | Select a register for the next yank/delete/change/paste (`+`, `_`, `0..9`, `a..z`) |
| Normal operator | `iw` / `aw`, `iW` / `aW` | Inner / around word or WORD text object |
| Normal operator | `ip` / `ap` | Inner / around paragraph text object |
| Normal operator | quotes/brackets | Text objects for `'`, `"`, `` ` ``, `()`, `[]`, `{}`, and `<>` |
| Visual | supported motion keys | Move the cursor and extend the cursor/anchor selection |
| Visual | `y` | Yank the active selection and return to `TextAreaVimMode::Normal` |
| Visual | `d` / `x` | Delete the active selection, yank it, and return to `TextAreaVimMode::Normal` |
| Visual | `c` | Delete the active selection, yank it, and enter Insert |
| Visual | `p` / `P` | Replace the active selection with pasted text and return to `TextAreaVimMode::Normal` |
| Visual | `v` | Exit Visual mode and return to `TextAreaVimMode::Normal` |
| Visual | `V` | Exit Visual mode and return to `TextAreaVimMode::Normal` |
| Visual | `Esc` | Exit Visual mode, clear pending input, and return to `TextAreaVimMode::Normal` |
| VisualLine | supported motion keys | Move by supported motions and extend the selection to whole logical lines |
| VisualLine | `y` | Yank the whole-logical-line selection and return to `TextAreaVimMode::Normal` |
| VisualLine | `d` / `x` | Delete the whole-logical-line selection, yank it, and return to `TextAreaVimMode::Normal` |
| VisualLine | `c` | Delete the whole-logical-line selection, yank it, and enter Insert |
| VisualLine | `p` / `P` | Replace the whole-logical-line selection with pasted text and return to `TextAreaVimMode::Normal` |
| VisualLine | `v` / `V` | Exit linewise Visual mode and return to `TextAreaVimMode::Normal` |
| VisualLine | `Esc` | Exit linewise Visual mode, clear pending input, and return to `TextAreaVimMode::Normal` |

Normal mode blocks unsupported printable and text-editing keys so accidental
typing does not mutate the buffer. Characterwise Visual mode uses the same
supported motions as Normal mode, but moves extend the active selection instead
of clearing it. Linewise Visual mode selects whole logical lines, not soft-wrapped
visual rows; each selected line includes its trailing newline except the final
line when the buffer has no trailing newline.
Vim mode uses Normal `u` and `ctrl+r` for undo/redo; `Ctrl+Z` and `Ctrl+Y` are
not the Vim undo/redo path. Registers are TextArea-local except the unnamed and
`+` registers, which also write/read the runtime clipboard. The black-hole
register (`_`) discards yanks/deletes, `0` stores the latest yank, and `1..9`
track recent deletes/changes.

Pending `/` and `?` searches render a dedicated bottom search bar on the focused
TextArea. The bar owns the full inner row, including line-number/custom gutter
space, uses `  ` for forward search and `  ` for backward search, moves the
terminal cursor into the query bar while typing, and right-aligns the current
match count (`[2/5]`). Visible matches stay underlined after `Enter`, and the
current match gets the configured current-match background highlight as `n` / `N`
navigate through results. After `Enter`, the bottom search bar disappears and the
`[current/total]` count is mirrored after the text on the visible row containing
the current match. Normal `Esc` hides the visible search highlights/count without
forgetting the stored query, so `n` / `N` can show and repeat it again.

Use `TextArea::vim_config(...)` for Vim-only visual affordances such as the
search bar style, search-match/current-match styles, current-line highlighting,
or the current line number/custom gutter style:

```rust
// Fragment. See examples/text_area.rs.
use tui_lipan::{TextAreaVimConfig, TextAreaVimCurrentLineHighlight};

TextArea::bound(&ctx.state.editor)
    .vim_motions(true)
    .vim_config(
        TextAreaVimConfig::new()
            .search_bar_prefix_style(Style::new().fg(Color::Cyan))
            .search_bar_count_style(Style::new().fg(Color::Yellow))
            .current_line_highlight(TextAreaVimCurrentLineHighlight::Full)
            .current_line_number_style(Style::new().fg(Color::Yellow).bold()),
    )
```

Clipboard shortcuts, configured clear bindings, `key_interceptor`, non-mutating
navigation actions, and app/global actions keep their existing precedence. Vim
bindings are not loaded from `keymap.conf`; use `TextArea::vim_keymap(...)` for
widget-local aliases to canonical Vim command characters:

```rust
use tui_lipan::TextAreaVimKeymap;

let vim_keymap = TextAreaVimKeymap::new()
    .bind("ctrl+n".parse().unwrap(), 'j')
    .bind("ctrl+p".parse().unwrap(), 'k');

TextArea::new("First\nSecond")
    .vim_motions(true)
    .vim_keymap(vim_keymap)
```

Mutating clipboard operations and clear bindings leave Visual or VisualLine mode
and clear the visual anchor after they run. Vim support is still TextArea-only:
it does not affect `Input` or `TextEditor` directly and does not render a built-in
mode label.

Mouse-created selections participate in Vim mode: double-click, triple-click, and
drag ranges enter `TextAreaVimMode::Visual` automatically. Current-line row
highlighting is suppressed while Visual/VisualLine selections are active. In
VisualLine mode (`V`), the emitted cursor/anchor still cover whole logical lines,
but the terminal caret is drawn on the active line at the original column clamped
to that line's length.

### Custom inline sentinels (extmarks)

Styled atomic tokens in the buffer use a **separate PUA range** from inline images: `SENTINEL_BASE` (`U+F000`). Entry `i` in `sentinels` maps to the single character `U+F000 + i` in `value`. One backspace/delete removes the whole codepoint; the framework prunes the parallel `sentinels` list and can emit `SentinelEvent` batches (see [`docs/enums.md`](../enums.md) and [`docs/events.md`](../events.md)).

| Type / API | Role |
|------------|------|
| `TextAreaSentinel` | Label, normal/focus/hover styles, optional type-erased `payload`, optional `SentinelId` (or assign via `insert_sentinel`) |
| `insert_sentinel(value, cursor, sentinels, sentinel)` | Insert at cursor; assigns `SentinelId::next()` when `id` is unset |
| `TextAreaSnapshot` | `capture` / `apply` / `diff` for in-memory stash–restore |

Prefer `on_sentinel_event` for cleanup keyed by stable id; keep `on_sentinels_change` if you only need the pruned list. Use `on_sentinel_click` when a sentinel should open or expand app-owned content stored in its payload. Use `TextAreaSentinel::hover_style` for hover affordances such as `ColorTransform::Lighten`.

**Example:** `examples/text_area_sentinels.rs`

### Syntax highlighting

With `syntax-lipan`, use the app's syntax palette and supply a language hint.

```rust features=syntax-lipan
use tui_lipan::{LipanSyntax, TextArea};

let editor = TextArea::new("let count = 42;")
    .language("rust")
    .color_strategy(LipanSyntax::default());
```

See [Text editing](../text-editing.md#syntax-highlighting) for file detection
and palette overrides.

#### Syntect grammars and themes

Enable `syntax-syntect` for `.with_syntax(...)`, `.language_from_path(...)`
and named or custom Syntect themes.

```rust features=syntax-syntect
use tui_lipan::SyntectStrategy;

let code = "fn main() {}";
let area = TextArea::new(code).with_syntax("rust", "base16-ocean.dark");
let colored = TextArea::new(code).with_syntax_bg("rust", "one-dark");

// Resolve the language from a path without reading the file.
let mut editor = TextArea::new(code)
    .language_from_path("src/main.rs")
    .with_syntax_strategy(SyntectStrategy::default(), "Rust", "base16-ocean.dark");
if let Some(language) = tui_lipan::language_from_path("src/main.rs") {
    editor = editor.language(language);
}

let custom = editor.with_syntax_custom_theme_from_file(
    "rust", "MyTheme", "/path/to/theme.tmTheme",
);
```

Built-in themes: `Catppuccin Frappe`, `Catppuccin Latte`, `Catppuccin Macchiato`, `Catppuccin Mocha`, `Dracula`, `InspiredGitHub`, `Monokai Extended`, `One Dark (Atom)`, `Solarized (dark)`, `Solarized (light)`, `base16-eighties.dark`, `base16-mocha.dark`, `base16-ocean.dark`, `base16-ocean.light`.

The lightweight bundled Syntect defaults do not include TypeScript/TSX grammars.
When `.language_from_path(...)` sees `.ts` or `.tsx` and no exact grammar is
present, it falls back to JavaScript highlighting instead of leaving the content
plain. Enable `syntax-extra` for the bat-curated grammar set, which includes
TOML, TypeScript/TSX, Dockerfile, Vue, Zig, Terraform, and many more.

`SyntectStrategy::use_background(true)` - apply syntax theme backgrounds (default: false).

When a `TextArea`, `DocumentView`, or `DiffView` uses `SyntectStrategy`, the app
theme can now gently recolor token categories via `Theme::syntax(...)` while
still using the selected syntect theme for tokenization and base styling.

### Image Modes *(requires feature `image`)*

**Inline mode** (images embedded as Unicode PUA sentinels in text value):

```rust
// Fragment. See examples/image_modes.rs.
use tui_lipan::TextAreaImageMode;

TextArea::new(self.input.clone())
    .image_mode(TextAreaImageMode::Inline)
    .images(self.images.clone())
    .on_images_change(ctx.link().callback(Msg::ImagesChanged))
    .image_placeholder("[Img]")
    .image_placeholder_style(Style::new().fg(Color::Magenta).bold())
```

Sentinel characters (U+E000…) represent images in the text value. Cursor movement and deletion work naturally. Use `IMAGE_SENTINEL_BASE` to construct sentinel chars manually if needed.

Inline image placeholders can be made interactive with `on_sentinel_click`; the event reports the image index and `ImageContent` for the clicked placeholder. Use `image_placeholder_hover_style` to add hover affordance to these image labels.

**Attachment mode** (images in separate list, text value unchanged):

```rust
// Fragment. See examples/messenger.rs.
use tui_lipan::TextAreaImageMode;

VStack::new()
    .gap(0)
    .child(
        if !self.images.is_empty() {
            DraggableTabBar::new()
                .tabs(self.images.iter().enumerate().map(|(i, _)| {
                    DraggableTab::new(format!("Image {}", i + 1)).closeable(true)
                }))
                .selected(None)
                .close_symbol("x")
                .draggable(false)
                .focusable(false)
                .on_close(ctx.link().callback(Msg::RemoveImage))
                .into()
        } else { Element::empty() }
    )
    .child(
        TextArea::new(self.input.clone())
            .image_mode(TextAreaImageMode::Attachment)
            .images(self.images.clone())
            .on_images_change(ctx.link().callback(Msg::ImagesChanged))
    )
```

**Image pasting is opt-in**: only active when `on_images_change` or `on_image_paste` is set. Without these, `Ctrl+V` pastes text only.

---

## DiffView *(requires feature `diff-view`)*

Content comparisons use [lipan-diff](https://github.com/tui-lipan/lipan-diff)
for line alignment and word highlights. Patch input keeps the supplied hunks
and line numbers. Repetitive files can have several valid alignments, so
prefer source line numbers over rendered row indices for saved annotations.

**Choose the vertical scroll owner first.**

- For a bounded diff without inline blocks, set a height on `DiffView`.
  Its panes own scrolling. Feed `on_scroll` offsets back through `scroll_offset`
  to synchronize split panes. An explicit offset wins over `scroll_to_anchor`,
  which wins over `scroll_to_hunk` when the anchor resolves. Drop the offset
  when restoring a source anchor after resizing or changing modes.
- Any supplied inline blocks force a direct `Element` to `Length::Auto`,
  even with an explicit height or no matching anchor. For a bounded review,
  call `.into_scroll_view().height(Length::Px(20))`. The returned `ScrollView`
  owns vertical targets, scrollbar and scroll callbacks. Use `reveal_key` for
  comments. Unwrapped panes retain independent horizontal scrolling.
- A wrapped diff with its vertical scrollbar off and the default flexible
  backend height also sizes to content unless you set an explicit height.

DiffView supports two backends.

- `DiffViewBackend::TextArea` (default) - supports editable mode
- `DiffViewBackend::DocumentView` - read-only review + selection optimized

Choose a backend and configure its panes.

- Explicit `.backend(...)` always wins.
- If backend is not set explicitly, calling `.document_view(...)` switches to `DocumentView`.
- If backend is not set explicitly, calling `.text_area(...)` switches to `TextArea`.
- The outer diff inherits backend dimensions unless overridden or auto-sized as described above.
- `.text_area(...)` reuses a configuration per pane or segment, including editor
  settings and callbacks. The diff supplies the rendered text, source gutter,
  coloring and read-only state. `.editable(true)` requires a configured
  `TextArea::on_change` for editing. Its byte offsets refer to the rendered pane,
  which can include prefixes and padding. For edits to the original source,
  bind a separate editor and [update a DiffDocument](#live-diffs-in-an-editor).
- A focused `TextArea` pane has a [caret in read-only text](#read-only-text). Split panes
  move together when you feed `on_scroll` back through `scroll_offset`. For diffs that only
  scroll, use the `DocumentView` backend or `.focusable(false)`.
- Pane borders are rendered by internal `Frame` wrappers, not by inner `TextArea`/`DocumentView` borders.

`DiffData` compares text with the same algorithm on native and web hosts. It skips
unchanged prefixes and suffixes, then searches for a shortest edit sequence in
the middle. For large changes it limits the search, partitions around unique
matching lines in order, and falls back to nearby matches when no unique anchors
remain, so a diff can still include more edits than necessary. When identical lines
repeat, several alignments may be valid. Supply a unified patch with
`DiffData::from_patch` to preserve an existing hunk layout.

Word highlighting compares runs of Unicode whitespace and non-whitespace.
Paired changed lines share their word ranges across split and unified panes.
The first highlight computes those ranges, so inspecting source coordinates
alone skips word comparison.

Line numbers in `DiffView` are source-mapped (git-style), not visual-row counters:

- Split left pane shows original (`before`) line numbers.
- Split right pane shows modified (`after`) line numbers.
- Unified mode uses original numbers for removed lines, and modified numbers for added/context lines.

| Prop | Type | Description |
|------|------|-------------|
| `before` | `String` | **Constructor** (first arg) - original text |
| `after` | `String` | **Constructor** (second arg) - modified text |
| `mode` | `DiffViewMode` | `Split` (default) or `Unified` |
| `backend` | `DiffViewBackend` | `TextArea` (default) or `DocumentView` |
| `editable` | `bool` | Enable editing (TextArea backend only) |
| `width` | `Length` | Override outer diff view width (otherwise inherit active backend width) |
| `height` | `Length` | Override pane viewport height or set the initial height for `into_scroll_view()`. Direct inline content stays auto-height |
| `wrap` | `bool` | Apply wrapping to both backends |
| `line_numbers` | `bool` | Toggle line numbers in both backends |
| `min_line_number_width` | `u8` | Minimum gutter digits in both backends |
| `gutter_inset` | `u16` | Empty cells before the gutter / line numbers in both backends |
| `change_bar` | `bool` | Draw a left stroke on added and removed rows using the diff palette's marker colors. Both backends use `line_bar` and skip split alignment padding. Off by default. Enable `vertical_separator(true)` to use the center divider in borderless split mode. |
| `border` | `bool` | Toggle outer border around the whole DiffView |
| `panels_border` | `bool` | Toggle per-pane wrapper borders |
| `scrollbar` | `bool` | Toggle vertical scrollbar in both backends |
| `h_scrollbar` | `bool` | Toggle horizontal scrollbar in both backends |
| `focusable` | `bool` | Toggle focusability in both backends |
| `single_scrollbar` | `bool` | In split mode, show vertical scrollbar only on right pane |
| `join_frame` | `bool` | Join split-pane wrapper frames (`Frame::join_frame`) |
| `vertical_separator` | `bool` | Insert vertical divider between split panes |
| `vertical_separator_char` | `char` | Character used by split divider |
| `vertical_separator_style` | `Style` | Style for split divider |
| `highlight_full_width` | `bool` | Extend changed-line background highlight to full row width |
| `word_diff` | `bool` | Word-level diff highlighting |
| `trim_common_indent` | `bool` | Trim the smallest shared leading indent from visible diff lines (default: `true`) |
| `show_prefixes` | `bool` | Show +/- prefix symbols |
| `diff_style` | `DiffPalette` | Added/removed/context-separator/patch-header styles |
| `neutral_bg` | `Color` | Convenience setter for context/unchanged line background |
| `base_color_strategy` | `impl TextAreaColorStrategy` | Syntax strategy applied beneath diff styling in both backends |
| `language` | `impl Into<Arc<str>>` | Language hint for the strategy |
| `theme` | `impl Into<Arc<str>>` | Syntax theme name for strategies such as Syntect |
| `text_area` | `TextArea` | Base TextArea for pane settings and callbacks |
| `document_view` | `DocumentView` | Base DocumentView for pane settings and callbacks |
| `scroll_offset` | `usize` | Controlled scroll offset (applies to rendered pane(s)) |
| `scroll_to_hunk` | `usize` | Scroll rendered pane(s) to a zero-based parsed patch hunk index; resolved after trim/context collapse and before backend wrap layout |
| `scroll_to_anchor` | `DiffLineAnchor` | Scroll rendered pane(s) to a source line, such as `DiffScrollEvent::anchor`, to keep the position when the mode or width changes |
| `context_lines` | `usize` | Collapse unchanged regions farther than `n` lines from any change into a separator line (default: show all) |
| `show_context_separator` | `bool` | Show/hide separator placeholders for hidden lines: collapsed context, and the lines a patch leaves out between hunks (default: `true`) |
| `context_separator_text` | `String` | Template for context separator text; supports `{count}`, `{line_word}`, `{direction}`, `{arrow}` |
| `context_separator_hover_style` | `Style` | Style patched over a context separator while the pointer hovers it |
| `context_separator_min_lines` | `usize` | Minimum hidden lines before a separator is shown; shorter runs render as normal context (default: `2`) |
| `context_expand_lines` | `usize` | Per-click reveal size used by `DiffContextSeparatorEvent::next_expansion` (default: `20`) |
| `expanded_contexts` | `IntoIterator<Item = DiffContextRange>` | Controlled set of collapsed context ranges that should render fully expanded |
| `expanded_context_expansions` | `IntoIterator<Item = DiffContextExpansion>` | Controlled partial or full expansions |
| `expanded_context` | `DiffContextRange` | Convenience setter to fully expand one collapsed context range |
| `expanded_context_lines` | `(DiffContextRange, usize)` | Expand one collapsed range by a specific number of lines |
| `on_context_separator_click` | `Callback<DiffContextSeparatorEvent>` | Fires when a visible context separator line is clicked |
| `on_line_click` | `Callback<DiffLineClickEvent>` | Fires when a mapped source row is clicked, with pane, modifiers, old/new line anchor, and pre-wrap logical row |
| `on_context_menu` | `Callback<(DiffLineClickEvent, MouseEvent)>` | Right-button press on a source row or its gutter; reports pane and source anchor across both backends and wrapping modes, preserving selection |
| `on_line_range_select` | `Callback<DiffLineRangeEvent>` | Fires after a plain left-button drag through a line-number gutter selects an inclusive source range |
| `line_range_style` / `extend_line_range_style` / `line_range_style_slot` | `Style` / `StyleSlot` | Replace, extend, or directly configure the theme selection role used for saved source ranges and live drag previews |
| `inline_block` | `DiffInlineBlock` | Insert one arbitrary full-width element after an anchored source row or inclusive range |
| `inline_blocks` | `IntoIterator<Item = DiffInlineBlock>` | Set all full-width anchored elements, such as ranged comment editors and saved review comments |
| `shared_selection_id` | `Arc<str>` | Cross-widget selection group id (unified: as-is; split: auto-suffixed `:left`/`:right`, while plain `DocumentView`s using the unsuffixed base id can still drag into split panes) |
| `on_scroll` | `Callback<DiffScrollEvent>` | Pane-aware scroll callback (`pane`, `ScrollEvent`, and the top line's `anchor`) |

```rust
// Fragment. See examples/diff_hub.rs.
let diff = DiffView::with_content(before, after)
    .mode(DiffViewMode::Split)
    .document_view(DocumentView::new("")) // backend inferred
    .height(Length::Auto) // useful for inline/message-style diff blocks
    .border(true)
    .panels_border(true)
    .wrap(true)
    .line_numbers(true)
    .min_line_number_width(4)
    .single_scrollbar(true)
    .join_frame(true)
    .vertical_separator(true)
    .vertical_separator_style(Style::new().dim())
    .highlight_full_width(true)
    .neutral_bg(Color::rgb(24, 24, 24))
    .word_diff(true)
    .show_prefixes(true);
```

By default, `DiffView` derives its added/removed/marker styling from `Theme::diff`.
Use `.diff_style(...)` only when you want per-widget overrides.

`DiffView` also trims shared leading indentation by default so deeply indented code is easier to read inline. Use `.trim_common_indent(false)` when you need the original left margin preserved exactly.

With the `DocumentView` backend in split mode, dragging selection across the
divider selects both panes row-by-row. Copy shortcuts copy that cross-pane
selection as tab-separated logical diff rows (`left\tright`), collapsing any
soft-wrapped visual rows back into their original diff line.

Inline review controls use stable source anchors returned by `on_line_click`:

```rust
// Fragment. See examples/diff_inline_comments.rs.
use tui_lipan::DiffInlineBlock;

DiffView::with_content(before, after)
    .mode(DiffViewMode::Split)
    .height(Length::Auto)
    .scrollbar(false)
    .inline_blocks(comments.iter().map(|comment| {
        DiffInlineBlock::after_range(comment.range, comment_editor(comment))
    }))
    .on_line_click(ctx.link().callback(Msg::OpenComment))
    .on_line_range_select(ctx.link().callback(Msg::OpenCommentRange))
```

`DiffLineAnchor` carries git-style 1-based `old_line` / `new_line` values, a
zero-based `hunk_index` for parsed patch input, and a `preferred_side`. The hunk
index disambiguates repeated line numbers across files; it is `None` for
before/after content diffs. The preferred side preserves whether the old or new
half was clicked when a paired split replacement becomes separate removed/added
rows in unified mode. In split mode `pane` still identifies where the click
landed. Added and removed rows can have only one source line. Patch headers and
context-collapse separators do not emit line clicks.

`on_line_range_select` reserves plain left-button dragging only inside the
line-number gutter. Content-area dragging remains ordinary text selection.
While the button is held, the active pane paints the in-progress gutter and
content rows with `line_range_style` (the theme selection style by default).
The callback receives a normalized `DiffLineRangeEvent` on release; pass its
`range` to `DiffInlineBlock::after_range(...)`. Both endpoints are inclusive,
the block is inserted after the final selected row, and every selected row
receives the same style. A click without dragging still emits `on_line_click`.
Patch ranges remain within one `hunk_index`, and split ranges remain within one
`pane`.

When at least one inline block matches a visible row, `DiffView` divides the
render into synchronized auto-height segments and places each block between
them across the complete width. Each segment performs split-wrap synchronization
independently, so soft-wrapped rows remain aligned and line-number gutter widths
stay constant between segments. Converting the diff directly to an `Element`
with inline blocks forces the outer height to `Auto` and suppresses segment
scrollbars and wheel handling.
Every row in an anchored range is pinned so context collapsing cannot hide
part of an existing editor or saved comment.

For keyboard navigation, `DiffData::source_lines(pane)` iterates source rows
in display order. Each `DiffSourceLine` carries a pane-aware `anchor`, the
zero-based `logical_line` and the original `text` without prefixes or line endings.
The iterator respects the data's precomputed context. It skips metadata,
separators and split padding, which still count toward logical row positions.
Use `line.matches_anchor(event.anchor)` to find a split click in unified rows.
A removed line uses the old side in either layout. Invalid hunk coordinates
and rows beyond the declared counts do not produce navigable source lines.

Use `DiffView::into_scroll_view()` to place code segments and inline blocks
directly in one scrollable viewport. Give the active editor or marker a key
and call `reveal_key` on the returned `ScrollView`. Its layout accounts for
soft wraps and the measured heights of earlier blocks. Set the viewport's
height, vertical scroll targets and vertical scrollbar on the returned builder.
Pane-local vertical targets are inactive even when no blocks match. With
wrapping off, use Shift+wheel over a long line to pan just that pane, even
when its horizontal scrollbar is below the viewport. Dragging the scrollbar
also leaves the other pane and inline comments in place. Set
`DiffView::h_scrollbar(false)` before conversion to hide the bars.

```rust features=diff-view
use tui_lipan::prelude::*;
use tui_lipan::{DiffData, DiffInlineBlock, DiffPane};

let data = DiffData::new("old", "new");
let line = data.source_lines(DiffPane::Right).next().unwrap();
let diff = DiffView::new()
    .with_diff(data)
    .inline_block(DiffInlineBlock::after(line.anchor, Text::new("Check this").key("note")))
    .into_scroll_view()
    .reveal_key("note")
    .reveal_margin(2);
```

See `cargo run --example diff_inline_comments --features diff-view` for a
complete click, gutter-drag range selection, focus, multiline edit, save, and
delete flow using a real `TextArea`.

```rust
// Fragment. See examples/diff_hub.rs.
use tui_lipan::{DiffData, DiffPalette, DiffScrollEvent};

// Efficient: build DiffData once, reuse across renders
let data = DiffData::with_config(before, after, config);
let diff = DiffView::new().with_diff(data);
// or: DiffView::new().with_shared_diff(Arc<DiffData>)

// Patch navigation: anchors are logical rendered rows, not final wrapped rows.
// Use scroll_to_hunk(index) so the backend resolves wrapping during layout.
let patch_data = DiffData::from_patch(patch);
let hunk_count = patch_data.hunk_anchors(DiffViewMode::Unified).len();
let diff = DiffView::from_patch(patch)
    .mode(DiffViewMode::Unified)
    .scroll_to_hunk(selected_hunk.min(hunk_count.saturating_sub(1)));

// DiffData::hunk_anchors_for_pane(DiffPane::Right) is also available when an
// app needs pane-specific logical anchors. Before/after content diffs have no
// patch hunk anchors unless built from a unified patch.

// DiffDataConfig fields:
// - word_diff: bool        - enable lazy word highlights
// - context_lines: Option<usize> - omit hidden rows from the snapshot
// - show_context_separator: bool   - insert separator placeholder (default: true)
// - context_separator_text: Arc<str> - template for separator text

// Split scroll sync pattern (controlled):
let mut offset: Option<usize> = None;
let mut diff = DiffView::with_content(before, after)
    .mode(DiffViewMode::Split)
    .on_scroll(ctx.link().callback(|ev: DiffScrollEvent| Msg::DiffScrolled(ev)));
if let Some(v) = offset {
    diff = diff.scroll_offset(v);
}

// Offsets are wrapped rows of one layout. After a mode or width change, restore
// the line instead: diff.scroll_to_anchor(anchor) with the last ev.anchor.

// Custom diff colors (lines + markers + line numbers):
let style = DiffPalette {
    added: Style::new().bg(Color::rgb(0x14, 0x2F, 0x20)),
    removed: Style::new().bg(Color::rgb(0x3B, 0x1E, 0x24)),
    context_line_number: Style::new().fg(Color::DarkGray), // fg/bg for unchanged line numbers in gutter
    added_marker: Style::new().fg(Color::Green),
    removed_marker: Style::new().fg(Color::Red),
    added_line_number: Style::new().fg(Color::DarkGray),   // fg/bg for added line numbers in gutter
    removed_line_number: Style::new().fg(Color::DarkGray), // fg/bg for removed line numbers in gutter
    context_separator_style: Style::new().fg(Color::DarkGray).dim(), // style for context-collapse separator lines
    patch_header: Style::new().fg(Color::Cyan).bold(), // style for in-band `diff --git ...` metadata lines
    ..DiffPalette::default()
};

// Context lines - collapse unchanged regions far from changes:
DiffView::with_content(before, after)
    .context_lines(3) // show 3 lines of context around each change
    .context_separator_text("{arrow} {count} {line_word} omitted {direction}")
    .show_context_separator(false) // omit separator placeholders entirely
    .mode(DiffViewMode::Unified);
// Separator lines are excluded from copy operations.
// Both Split and Unified modes support context_lines.
// Default separator text is arrow-based and direction-aware, e.g. "↑ 9 hidden lines above ↑".
// The separator style is themed by default (dimmed muted text); override via DiffPalette::context_separator_style.
// Raw patch metadata lines like `diff --git a/... b/...` stay in the scrollable diff and use DiffPalette::patch_header.

// Click-to-expand pattern (controlled by your component state):
DiffView::with_content(before, after)
    .context_lines(3)
    .context_expand_lines(20)
    .expanded_context_expansions(expansions.clone())
    .context_separator_text("+ show {count} {line_word} {direction}")
    .context_separator_hover_style(Style::new().underline())
    .on_context_separator_click(ctx.link().callback(Msg::ExpandDiffContext));
// In update(), find the current expansion by ev.range, then store ev.next_expansion(current).
// Scroll position is preserved automatically when context lines are revealed.

// Auto-detect language from file path (requires feature `syntax-syntect`):
DiffView::with_content(before, after)
    .base_color_strategy(SyntectStrategy::default())
    .language_from_path("src/main.rs")  // resolves to "Rust", no-op if unknown
    .theme("One Dark (Atom)");          // set theme separately; with_syntax() would override the detected language
```

For `.ts` and `.tsx` paths, `DiffView::language_from_path(...)` uses the same
JavaScript fallback as `TextArea` when the active Syntect syntax set has no
TypeScript/TSX grammar.

With `diff-view` and `syntax-lipan`, use the same strategy for both sides
of the diff. The diff palette still controls additions and removals.

```rust features=diff-view,syntax-lipan
use tui_lipan::{DiffView, LipanSyntax};

let diff = DiffView::with_content("count = 1", "count = 2")
    .base_color_strategy(LipanSyntax::from_path("settings.toml"));
```

### Live diffs in an editor

Keep a `DiffDocument` in component state for each open file. It remembers the
baseline and working copy. Apply edits in the update handler, then build one
`DiffData` snapshot for the new revision. Reuse that snapshot while scrolling
or changing the layout.

```rust features=diff-view
use tui_lipan::{DiffData, DiffDataConfig, DiffDocument, DiffView, InvalidDiffRange};

fn apply_edits(doc: &mut DiffDocument) -> std::result::Result<DiffData, InvalidDiffRange> {
    // The working copy initially contains "red\nblue\n".
    doc.replace_range(0..3, "RED")?;
    doc.replace_ranges(&[(4..8, "green"), (0..3, "gold")])?;
    let config = DiffDataConfig {
        context_lines: Some(3),
        ..Default::default()
    };
    Ok(DiffData::from_document_with_config(doc, config))
}

fn view(data: &DiffData) -> DiffView {
    DiffView::new().with_diff(data.clone())
}
```

Pass disjoint UTF-8 byte ranges in descending order, measured before the
batch. An invalid range rejects the whole batch. If an editor supplies the
entire updated text, use `doc.update(text)`. Each operation returns a
`DiffEdit` with zero-based line ranges to refresh in the previous and
updated working copies. Display anchors still use one-based source lines.

Fixed context skips hidden rows during snapshot construction. To let readers
expand a gap or pin a range inside it, use `DiffData::from_document(&doc)`
and set `.context_lines(3)` on the view. A document keeps distant alignment
choices stable across edits. Call `doc.rebuild()` for a fresh alignment of
ambiguous repeated lines.

---

## Checkbox

Toggle widget for boolean values.

| Prop | Type | Description |
|------|------|-------------|
| `checked` | `bool` | **Constructor** - checked state |
| `state` | `CheckboxState` | Full state (overrides `checked`) |
| `indeterminate` | `bool` | Show indeterminate state |
| `label` | `String` | Label text |
| `variant` | `CheckboxVariant` | Visual variant (`Bracket`, `Circle`, `Box`, `Switch`, or `Custom`) |
| `gap` | `u16` | Space between box and label |
| `style` | `Style` | Idle style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focus style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `checked_style` | `Style` | Style when checked |
| `unchecked_style` | `Style` | Style when unchecked |
| `indeterminate_style` | `Style` | Style when indeterminate |
| `label_style` | `Style` | Label style |
| `padding` | `impl Into<Padding>` | Padding |
| `disabled` | `bool` | Disable interaction |
| `disabled_style` | `Style` | Style when disabled |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `on_toggle` | `Callback<bool>` | Toggle callback |
| `on_click` | `Callback<()>` | Click callback |

---

## Options with stable IDs

Run `cargo run --example choice_identity` and reverse the route. Two stops have
the same label, so the app stores their IDs and shows their cities as descriptions.

```rust
use tui_lipan::{Choice, ItemId, Select};

let stop = Select::new()
    .choices([
        Choice::new("pl", "Central").description("Łódź"),
        Choice::new("ch", "Central").description("Zürich"),
        Choice::new(4_u64, "Museum").disabled(true),
    ])
    .selected_id(ItemId::from("ch"));
```

Use the same `Choice` values with `ComboBox::new().choices(...)`,
`MultiSelect::new().choices(...)`, `Radio::choices(...)` and `SegmentedControl::choices(...)`. The original
string constructors still work. `Choice::new(id, label)` accepts
`impl Into<ItemId>` and `impl Into<Arc<str>>`. Both `description(impl Into<Arc<str>>)`
and `disabled(bool)` are optional. Disabled options keep an existing selection
or check. Navigation and activation skip them. ComboBox knows its options while it
filters, but give them IDs when the options themselves change. Supply a unique ID for every
option under [ID control](index.md#selection-highlight-contract).

## SegmentedControl

Choose one value on a single row. The committed value uses the theme’s selection
fill and a check mark. Focus adds an underline and uses the focus role for
previews. When focus returns to the current value, its selection colors stay
visible. Use manual activation to preview a choice before applying it, as in [Permissions](../../examples/segmented_control.rs).

```rust
let permissions = SegmentedControl::new(["Ask", "Edits", "Full access"])
    .selected(0)
    .activation(SegmentedActivation::Manual);
```

Tab enters on the current value or the first enabled segment. Left and Right
wrap by default. Home and End jump to the first and last enabled choices.
Up and Down remain available to a parent focus group.
The row is one Tab stop and one item in a parent focus group. Holding Enter
or Space commits only on the initial press.

In automatic mode, focus follows the value supplied by the app. If the app
declines a change, the next arrow starts from the committed value. In manual
mode, a preview follows a unique choice ID across reordering. Plain labels
use their index. Leaving the control ends the preview. If the highlight changes,
`on_highlight` reports the committed choice or the first enabled choice when
the committed one is unavailable. With no enabled choice it emits nothing.
App changes to the value or options that reset the preview are silent.

| Prop | Type | Description |
|------|------|-------------|
| `options` | `impl IntoIterator<Item = impl Into<Arc<str>>>` | Constructor labels |
| `SegmentedControl::choices` | `impl IntoIterator<Item = Choice>` | IDs, accessible descriptions and disabled states |
| `selected` | `impl Into<Option<usize>>` | Committed index, initially none |
| `selected_id` | `impl Into<Option<ItemId>>` | Overrides the index even when cleared |
| `activation` | `SegmentedActivation` | `Automatic` (default) selects on movement. `Manual` waits for Enter, Space or click |
| `wrap` | `bool` | Defaults to `true`. With `false`, the control consumes Left and Right at the first and last enabled choices without moving |
| `on_highlight` | `Callback<SegmentedEvent>` | Keyboard movement or a changed highlight on blur |
| `on_select` | `Callback<SegmentedEvent>` | Feed the committed index or ID back into the control |
| `width` | `Length` | Whole row, defaults to `Flex(1)` |
| `disabled` | `bool` | Disable the entire row |
| `focus_key` | `impl Into<Arc<str>>` | Key on the active segment, unique per mounted control by default |
| `style` | `Style` | Shared surface, defaults to the theme’s element background when available |
| `checked_style`, `unchecked_style`, `disabled_style` | `Style` | Replace the selected, plain or disabled decoration |
| `extend_checked_style`, `extend_unchecked_style`, `extend_disabled_style` | `Style` | Patch the default decoration |
| `inherit_checked_style`, `inherit_unchecked_style`, `inherit_disabled_style` | `()` | Restore the default decoration |
| `checked_style_slot`, `unchecked_style_slot`, `disabled_style_slot` | `StyleSlot` | Forward a decoration slot |
| `hover_style`, `focus_style` | `Style` | Replace the themed overlay |
| `extend_hover_style`, `extend_focus_style` | `Style` | Patch the themed overlay |
| `inherit_hover_style`, `inherit_focus_style` | `()` | Restore the theme role |
| `hover_style_slot`, `focus_style_slot` | `StyleSlot` | Forward a slot directly |

Segments share width equally. Auto sizing makes room for the longest label,
the check and padding. As space runs out, the gap after the check
disappears first, then the label shortens with an ellipsis. A single cell
still shows the check. Allow at least one cell per segment.

## Radio

Radio button group.

| Prop | Type | Description |
|------|------|-------------|
| `Radio::choices` | `impl IntoIterator<Item = Choice>` | Options with IDs, descriptions and disabled states |
| `selected_id` | `impl Into<Option<ItemId>>` | Committed option by ID, including an explicit empty selection |
| `options` | `Vec<Arc<str>>` | **Constructor** - option labels |
| `selected` | `impl Into<Option<usize>>` | Selected index (`None` clears selection) |
| `layout` | `RadioLayout` | `Vertical` or `Horizontal` |
| `variant` | `RadioVariant` | Visual variant |
| `gap` | `u16` | Space between options |
| `style` | `Style` | Base style |
| `checked_style` | `Style` | Selected item style |
| `unchecked_style` | `Style` | Unselected item style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focus style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `label_style` | `Style` | Label style |
| `disabled` | `bool` | Disable interaction |
| `disabled_style` | `Style` | Style when disabled |
| `focusable` | `bool` | Whether the active option accepts focus |
| `tab_stop` | `bool` | Include the active option in Tab traversal (default: `true`) |
| `focus_key` | `impl Into<Arc<str>>` | Key on the active option so focus follows arrows. Default: derived from option labels |
| `on_focus` / `on_blur` | `Callback<usize>` | Active option gained / lost focus (payload = option index) |
| `on_key` | `KeyHandler` | Key while the active option is focused (runs before arrows) |
| `on_select` | `Callback<RadioEvent>` | Selection changed (`RadioEvent { id, index, label }`) |

The selected enabled option owns the tab stop. If the selection is missing or
disabled, focus enters on the first enabled option. Arrows wrap and Home/End
move to the first/last enabled option. The default focus key depends on option
labels. Give groups with changing or identical labels distinct stable keys,
such as `.focus_key("billing")` and `.focus_key("shipping")`.

```rust
// Fragment. See examples/forms.rs.
Radio::new(vec!["Option A".into(), "Option B".into(), "Option C".into()])
    .selected(self.choice)
    .layout(RadioLayout::Horizontal)
    .on_select(ctx.link().callback(|e: RadioEvent| Msg::ChoiceChanged(e.index)))
```

---

## Select

The popup fits the number of options, up to eight rows by default. A border and
vertical padding add to that height. With three options, the default popup is
five rows tall. The scrollbar appears only when the options overflow. An empty
list reserves one row for its message, plus any empty-text padding.

`ComboBox` uses the same rules after filtering. Override the **total** popup
height with `list_height(Length::Px(n))`, or use `list_height(Length::Auto)`
to fit all options within the space available. To keep the previous fixed
sizes, use six rows for `Select` and eight for `ComboBox`. Set
`list_scrollbar(false)` to hide the scrollbar and `list_border_color(color)`
to match an existing text foreground.

| Prop | Type | Description |
|------|------|-------------|
| `choices` | `impl IntoIterator<Item = Choice>` | Options with IDs, descriptions and disabled states |
| `selected_id` | `impl Into<Option<ItemId>>` | Committed option by ID, including an explicit empty selection |
| `animation` | `impl Into<Option<VisibilityAnimation>>` | Opt-in popup entry/exit effects and timing, forwarded to Popover |
| `options` | `Vec<String>` | Available options |
| `selected` | `impl Into<Option<usize>>` | Selected index (`None` shows `placeholder` and leaves popup unhighlighted) |
| `placeholder` | `String` | Placeholder when nothing selected, and the accessible name |
| `expanded` | `bool` | Controlled expanded state |
| `width` | `Length` | Width |
| `disabled` | `bool` | Disable interaction |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include trigger in Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Trigger focus gained / lost |
| `on_key` | `KeyHandler` | Key while trigger focused (caller-first) |
| `on_select` | `Callback<SelectEvent>` | Option selected (`SelectEvent { id, index, label }`): fires on closed-trigger navigation or when committing a pick in the open popup (Enter or mouse click); moving the highlight inside an open popup does not emit `on_select` |
| `on_toggle` | `Callback<bool>` | Dropdown opened/closed |
| `button_variant` | `ButtonVariant` | Trigger button variant |
| `button_padding` | `impl Into<Padding>` | Trigger button padding (default: 1 cell horizontally) |
| `button_align` | `Align` | Trigger label alignment in a wider trigger (default: centered) |
| `button_style` | `Style` | Button idle style |
| `button_hover_style` | `Style` | Button hover style |
| `extend_button_hover_style` / `inherit_button_hover_style` | `Style` / `()` | Extend or inherit the button hover theme role |
| `button_focus_style` | `Style` | Button focus style |
| `extend_button_focus_style` / `inherit_button_focus_style` | `Style` / `()` | Extend or inherit the button focus theme role |
| `button_disabled_style` | `Style` | Button disabled style |
| `button_border_style` | `BorderStyle` | Trigger border style (outlined variant) |
| `button_hover_border_style` | `BorderStyle` | Trigger border style when hovered |
| `button_focus_border_style` | `BorderStyle` | Trigger border style when focused |
| `button_open_suffix` | `String` | Trigger suffix while expanded |
| `button_closed_suffix` | `String` | Trigger suffix while collapsed |
| `button_suffix_style` | `Style` | Trigger suffix style |
| `list_title` | `String` | Dropdown title (bordered list) and its accessible name, which is otherwise the control's |
| `list_title_style` | `Style` | Dropdown title style |
| `list_config` | `ListConfig` | Replace the inner list configuration |
| `list_border` | `bool` | Show the dropdown border (default `true`) |
| `list_border_style` | `BorderStyle` | Dropdown border glyphs |
| `list_border_color` | `impl Into<Paint>` | Border foreground (defaults to the active theme’s border color) |
| `list_padding` | `impl Into<Padding>` | Dropdown padding |
| `list_style` | `Style` | Dropdown list style |
| `list_selection_style` | `Style` | Selected item style |
| `extend_list_selection_style` / `inherit_list_selection_style` | `Style` / `()` | Extend or inherit the selection theme role instead of replacing it |
| `list_unfocused_selection_style` | `Style` | Selected item style while dropdown list is not focused; defaults to `list_selection_style` |
| `extend_list_unfocused_selection_style` / `inherit_list_unfocused_selection_style` | `Style` / `()` | Extend or inherit the unfocused selection theme role instead of replacing it |
| `list_selection_full_width` | `bool` | Extend selection style across full row |
| `list_selection_symbol` | `Option<String>` | Selection symbol for selected row |
| `list_selection_symbol_style` | `Style` | Selection symbol style |
| `list_unfocused_selection_symbol_style` | `Style` | Selection symbol style while dropdown list is not focused; defaults to `list_selection_symbol_style` |
| `list_hover_style` | `Style` | Hover style in list |
| `extend_list_hover_style` / `inherit_list_hover_style` | `Style` / `()` | Extend or inherit the list hover theme role |
| `list_width` | `Length` | Dropdown width override |
| `list_height` | `Length` | Override the total height including borders and padding |
| `match_button_width` | `bool` | Force dropdown width to trigger width |
| `list_scrollbar` | `bool` | Show a scrollbar on overflow (default `true`) |
| `list_scrollbar_config` | `ScrollbarConfig` | Full scrollbar configuration (variant, gap, thumb, thumb styles) |
| `list_empty_text` | `String` | Dropdown empty text |
| `list_empty_text_style` | `Style` | Dropdown empty text style |
| `list_disabled_style` | `Style` | Dropdown disabled style |

Keyboard behavior:
- **Closed trigger (focused, enabled):** `Up`/`Down` (and `k`/`j`), `Home`/`End`, and `PageUp`/`PageDown` step through options without opening the popup and emit `on_select` once per actual change (no emission at the ends or with zero options). `Enter` and `Space` open/toggle the popup.
- **Open popup:** arrow/page/home/end keys move the popup highlight without emitting `on_select`; `Enter` or mouse click commits the pick (emitting `on_select` once) and closes the popup; `Esc` dismisses without emitting `on_select`.

Say what the choice is for with a placeholder such as "Town", a [Field](#field)
label or `semantic_name`. Screen readers get it as the name and the choice as the value.

Select forwards shared dropdown-list chrome through `ListConfig`, including
`symbol_column`, `gutter_gap`, and `gutter_for_non_selectable` for row-local
leading adornment alignment.

---

## ComboBox

The input filters a controlled list of options. The popup follows the
[Select sizing rules](#select) using the current number of matches.

| Prop | Type | Description |
|------|------|-------------|
| `choices` | `impl IntoIterator<Item = Choice>` | Options with IDs, descriptions and disabled states |
| `selected_id` | `impl Into<Option<ItemId>>` | Committed option by ID, including an explicit empty selection |
| `highlighted_id` | `impl Into<Option<ItemId>>` | Independent cursor by ID, or `None` for no highlight |
| `on_highlight_id` | `Callback<ChoiceEvent>` | Cursor movement with ID and source index |
| `external_results` | `(impl Into<Arc<str>>, impl IntoIterator<Item = ItemId>)` | Query and ranked source IDs, bypassing local filtering |
| `custom_value_policy` | [`ComboBoxCustomValue`](../enums.md#comboboxcustomvalue) | Enter behavior, default `Never` |
| `committed_custom_value` | `impl Into<Arc<str>>` | Committed free-form text for accessibility, independent of the query |
| `animation` | `impl Into<Option<VisibilityAnimation>>` | Opt-in popup entry/exit effects and timing, forwarded to Popover |
| `items` | `Vec<Arc<str>>` | Source options |
| `query` | `Arc<str>` | Controlled input value |
| `placeholder` | `String` | Input placeholder and the accessible name |
| `open` | `bool` | Controlled dropdown state |
| `highlighted` | `impl Into<Option<usize>>` | Highlighted source index in the dropdown |
| `selected` | `impl Into<Option<usize>>` | Selected source index (`None` clears selection) |
| `allow_custom_value` | `bool` | Shorthand for `WhenNoSelection` when true and `Never` when false |
| `width` | `Length` | Input width |
| `list_width` | `Length` | Dropdown width override |
| `list_height` | `Length` | Override the total height including borders and padding |
| `list_config` | `ListConfig` | Replace the inner list configuration |
| `list_border` | `bool` | Show the dropdown border (default `true`) |
| `list_border_style` | `BorderStyle` | Dropdown border glyphs |
| `list_border_color` | `impl Into<Paint>` | Border foreground (defaults to the active theme’s border color) |
| `list_style` | `Style` | Dropdown list style |
| `list_padding` | `impl Into<Padding>` | Dropdown padding |
| `list_scrollbar` | `bool` | Show a scrollbar on overflow (default `true`) |
| `list_scrollbar_config` | `ScrollbarConfig` | Scrollbar appearance |
| `list_selection_style` | `Style` | Active dropdown item style |
| `extend_list_selection_style` / `inherit_list_selection_style` | `Style` / `()` | Extend or inherit the selection theme role instead of replacing it |
| `list_unfocused_selection_style` | `Style` | Active dropdown item style while dropdown list is not focused; defaults to `list_selection_style` |
| `extend_list_unfocused_selection_style` / `inherit_list_unfocused_selection_style` | `Style` / `()` | Extend or inherit the unfocused selection theme role instead of replacing it |
| `list_unfocused_selection_symbol_style` | `Style` | Active dropdown item symbol style while dropdown list is not focused; defaults to `list_selection_symbol_style` |
| `match_input_width` | `bool` | Force dropdown width to match input width |
| `disabled` | `bool` | Disable interaction |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include input in Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Input focus gained / lost |
| `on_key` | `KeyHandler` | Key while input focused (caller-first) |
| `input_hover_style` | `Style` | Input hover style |
| `extend_input_hover_style` / `inherit_input_hover_style` | `Style` / `()` | Extend or inherit the input hover theme role |
| `input_focus_style` | `Style` | Input focus style |
| `extend_input_focus_style` / `inherit_input_focus_style` | `Style` / `()` | Extend or inherit the input focus theme role |
| `input_disabled_style` | `Style` | Input disabled style |
| `input_hover_border_style` | `BorderStyle` | Input border style while hovered |
| `input_open_suffix` | `String` | Suffix when dropdown is open |
| `input_closed_suffix` | `String` | Suffix when dropdown is closed |
| `input_suffix_style` | `Style` | Input suffix style |
| `input_focus_suffix_style` | `Style` | Input suffix style when focused |
| `on_query_change` | `Callback<Arc<str>>` | Input query changed |
| `on_open_change` | `Callback<bool>` | Request open/close change |
| `on_highlight` | `Callback<Option<usize>>` | Highlighted source index changed |
| `on_commit` | `Callback<ComboBoxCommitEvent>` | Enter/activate commit event |

Local substring search ignores Unicode case. Plain terms like `cafe` match
`Café`, while an explicit accent remains significant. For remote search, pass
`.external_results(response.query, response.ids)` with the complete source
in `.choices(...)`. Results keep server order and ignore unknown, duplicate
or ambiguous IDs. When the response query differs from the current input
the list is empty. Use `TaskPolicy::LatestOnly` or an application request
counter to discard older responses, including repeated identical queries.

With ID control a missing, filtered, disabled or explicitly empty cursor
leaves no suggestion active. Arrow navigation can establish a new cursor.
Index control retains the selected/first enabled fallback. Keep the query in
app state and update it on commit. For a committed custom value, omit
`selected_id` and pass `committed_custom_value`. Selecting a source option or
using explicit ID control takes precedence over that value.

`ComboBoxCommitEvent` contains:
- `id: Option<ItemId>`
- `index: Option<usize>`
- `value: Arc<str>`
- `from_custom_value: bool`

Interaction notes:
- The input keeps focus while the popup is open. Type to filter, move the highlight with
  `Up` and `Down`, jump to the ends with `Home` and `End` while open, and page through matches with `PageUp` and `PageDown`. The app receives
  source indices through `on_highlight`. Enter commits a match and Esc dismisses the popup.
  Tab and Shift+Tab request dismissal and continue focus traversal.
- With `match_input_width(true)`, dropdown width follows the rendered trigger/input width.
- ComboBox forwards dropdown-list chrome through `ListConfig`, including
  `symbol_column`, `gutter_gap`, and `gutter_for_non_selectable`.

---

## MultiSelect

Controlled list for selecting multiple items with `Space` toggle and `Enter` commit.

| Prop | Type | Description |
|------|------|-------------|
| `choices` | `impl IntoIterator<Item = Choice>` | Options with IDs, descriptions and disabled states |
| `highlighted_id` | `impl Into<Option<ItemId>>` | Independent cursor by ID, or `None` for no highlight |
| `on_highlight_id` | `Callback<ChoiceEvent>` | Cursor movement with ID and source index |
| `selected_ids` | `impl IntoIterator<Item = ItemId>` | Controlled checked set, including an empty set |
| `on_toggle_id` | `Callback<(ChoiceEvent, bool)>` | Option and proposed checked state |
| `items` | `Arc<[MultiSelectItem]>` / `items_arc` | Source rows (`items(...)` collects into `Arc`; prefer `items_arc` when sharing) |
| `highlighted` | `impl Into<Option<usize>>` | Highlighted cursor source index (`None` clears highlight) |
| `selected_indices` | `Vec<usize>` | Controlled selected source indices |
| `max_selected` | `usize` | Optional maximum selected rows |
| `active_symbol` | `Option<impl Into<Arc<str>>>` | Checked marker, default `[x] ` |
| `unselected_symbol` | `Option<impl Into<Arc<str>>>` | Unchecked marker, default `[ ] ` |
| `selection_symbol` | `Option<impl Into<Arc<str>>>` | Highlighted unchecked marker, default `[ ] ` |
| `description_style` | `Style` | Style used for item descriptions |
| `description_placement` | `MultiSelectDescriptionPlacement` | Description placement: `Inline`, `Right`, `Above`, `Below` |
| `description_overflow` | `MultiSelectDescriptionOverflow` | Description overflow policy: `Truncate` or `Wrap` (`Wrap` applies to `Above`/`Below`) |
| `description_selection` | `bool` | Whether selection highlight applies to descriptions |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `title` | `String` | List title (requires border) |
| `title_style` | `Style` | List title style |
| `selection_style` | `Style` | Active row style |
| `extend_selection_style` / `inherit_selection_style` | `Style` / `()` | Extend or inherit the selection theme role instead of replacing it |
| `unfocused_selection_style` | `Style` | Active row style while list is not focused; defaults to `selection_style` |
| `extend_unfocused_selection_style` / `inherit_unfocused_selection_style` | `Style` / `()` | Extend or inherit the unfocused selection theme role instead of replacing it |
| `unfocused_selection_symbol_style` | `Style` | Active row symbol style while list is not focused; defaults to `selection_symbol_style` |
| `selection_full_width` | `bool` | Expand selection style across row width |
| `disabled` | `bool` | Disable interaction |
| `disabled_style` | `Style` | Style when disabled |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include in Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `on_key` | `KeyHandler` | Key while focused (caller-first; returning `true` skips Space toggle) |
| `empty_text` | `String` | Text when list is empty |
| `empty_text_style` | `Style` | Empty-text style |
| `on_highlight` | `Callback<usize>` | Highlighted row changed |
| `on_toggle` | `Callback<MultiSelectToggleEvent>` | Current row toggled |
| `on_context_menu` | `Callback<(ListEvent, MouseEvent)>` | Right-button press reports the source item index; preserves checked items and highlighted row |
| `on_change` | `Callback<MultiSelectChangeEvent>` | Selected set changed |
| `on_commit` | `Callback<MultiSelectCommitEvent>` | Enter commit with selected set |

Event payloads:
- `MultiSelectToggleEvent { index, selected }`
- `MultiSelectChangeEvent { selected_ids, selected_indices }`
- `MultiSelectCommitEvent { selected_ids, selected_indices }`

Interaction notes:
- Space toggles the highlighted row. Checked IDs outside the current source
  survive toggles and count towards `max_selected`. Indices reflect only
  currently resolved rows. Keep the returned ID set when filtering.
- Mouse click on a row toggles that row and updates the highlighted row.
- Enter emits `on_commit` (mouse click does not commit).

`MultiSelectItem` supports optional descriptions:

```rust
use tui_lipan::{MultiSelect, MultiSelectItem};

MultiSelect::new()
    .items([MultiSelectItem::new("Cargo.toml").description("Workspace manifest")])
    .active_symbol(Some("[x] "))
    .unselected_symbol(Some("[ ] "))
    .selection_symbol(Some("> "))
```

`description_selection(false)` only affects `Above`/`Below` description lines.
For `Inline` and `Right`, selection/hover styling still applies to the full row.

`description_overflow(MultiSelectDescriptionOverflow::Wrap)` affects only `Above`/`Below` placement.
`Inline` and `Right` keep single-row truncation behavior.

MultiSelect forwards its inner `List` chrome through `ListConfig`, including
`symbol_column`, `gutter_gap`, and `gutter_for_non_selectable` for consistent
marker-column alignment.

---

## HexArea

Hex/ASCII viewer and controlled binary editor. It starts read-only.
Enable editing with `read_only(false)` and choose an output callback.

- **Shared buffer** — keep a `HexBuffer` in state, pass a clone to `buffer`,
  and store `event.buffer`, `event.cursor` and `event.anchor` from `on_delta`.
  Each event carries one byte edit in the applied direction, including undo
  and redo. Use `get` for random access, `chunks` for streaming and `snapshot`
  for explicit contiguous output. See `cargo run --example hex_area`.
- **Contiguous bytes** — `HexArea::new(bytes)` and `on_change` still work.
  Each edit, undo and redo requests a complete `Arc<[u8]>`, even if `on_delta`
  is also set. This costs O(document length) per operation. Retaining those
  events keeps old buffers alive independently of the undo budget.

Use `on_cursor_change` for keyboard and mouse navigation with either path.
The editor operates on in-memory documents. For multi-MiB data use shared
versions and consult the [10 MiB probe](../perf.md#binary-editing). A change
to the supplied bytes outside the edit sequence resets undo and redo. Each
nibble is one history step. Starting a new edit discards redo.

| Prop | Type | Description |
|------|------|-------------|
| `bytes` | `impl Into<Arc<[u8]>>` | **Constructor** or setter for contiguous input |
| `buffer` | `HexBuffer` | Shared input, including a previous delta's version |
| `history_bytes` | `usize` | Combined undo and redo record budget, default 65,536 bytes. Zero disables replay. Excludes the live buffer and allocation overhead |
| `cursor` | `usize` | Controlled cursor byte index |
| `anchor` | `Option<usize>` | Optional selection anchor byte index |
| `read_only` | `bool` | Read-only mode flag |
| `bytes_per_row` | `u16` | Number of bytes rendered per row |
| `show_ascii` | `bool` | Show ASCII preview column |
| `show_offsets` | `bool` | Show hexadecimal offset gutter |
| `uppercase_hex` | `bool` | Uppercase (`AA`) or lowercase (`aa`) hex output |
| `scroll_offset` | `Option<usize>` | Controlled row scroll offset |
| `style` | `Style` | Base style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focus style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `selection_style` | `Style` | Byte-range selection style |
| `extend_selection_style` / `inherit_selection_style` | `Style` / `()` | Extend or inherit the text-selection theme role instead of replacing it |
| `cursor_style` | `Style` | Cursor byte style |
| `pending_edit_style` | `Style` | Background/style for half-entered nibble edits |
| `border` | `bool` | Draw border (default: `false`) |
| `border_style` | `BorderStyle` | Border style |
| `padding` | `impl Into<Padding>` | Inner padding |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `focusable` | `bool` | Accept keyboard focus |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `disabled` | `bool` | Disable interaction |
| `on_cursor_change` | `Callback<HexAreaCursorEvent>` | Emits on cursor movement (keyboard/mouse) |
| `on_delta` | `Callback<HexAreaDeltaEvent>` | Shared document, applied edit, cursor and anchor |
| `on_change` | `Callback<HexAreaChangeEvent>` | Contiguous bytes, cursor and anchor |
| `on_edit` | `Callback<HexAreaEditEvent>` | Observe direct edits and cancellation only. Replay is available through `on_delta` |
| `on_scroll` | `Callback<ScrollEvent>` | Emits desired row offset during navigation/wheel scrolling |
| `on_key` | `KeyHandler` | Custom key handler fallback |

`HexAreaCursorEvent` contains:
- `cursor: usize`
- `anchor: Option<usize>`

Interaction notes:
- Hex and ASCII columns are both clickable and map to the same byte index.
- Click-and-drag creates/extends a byte-range selection.
- First typed hex digit clears the cell to `<digit> ` and enters pending-nibble mode.
- Pending-nibble mode highlights the edited cell with `pending_edit_style`.
- `Esc` cancels pending-nibble mode and restores the original byte.

`HexAreaEditEvent` contains:
- `index: usize`
- `before: Option<u8>`
- `after: Option<u8>`
- `kind: HexAreaEditKind`

Editing supports the following keys with either output callback.

- Hex digits (`0-9`, `a-f`) replace bytes in two-keystroke nibble mode
- `Insert` inserts `0x00` at cursor
- `Delete` removes byte at cursor
- `Backspace` removes byte before cursor
- `Ctrl+Z` undo, `Ctrl+Shift+Z`/`Ctrl+Y` redo

---

## Slider

Numeric selection slider.

| Prop | Type | Description |
|------|------|-------------|
| `value` | `f64` | **Constructor** - current value |
| `min` | `f64` | Minimum value |
| `max` | `f64` | Maximum value |
| `step` | `f64` | Step increment; drags snap to it |
| `key_step` | `f64` | Arrow-key increment (default: `step`) |
| `precision` | `u8` | Decimal places (0–15). Defaults to at least one, accounting for range bounds and both steps. Call last because this returns an `Element` |
| `label` | `String` | Label text |
| `show_value` | `bool` | Show current value |
| `thumb_symbol` | `char` | Thumb character |
| `track_symbol` | `char` | Empty track character |
| `filled_track_symbol` | `char` | Filled track character |
| `hover_thumb_symbol` | `char` | Thumb on hover |
| `style` | `Style` | Base style |
| `filled_track_style` | `Style` | Filled portion style |
| `filled_track_gradient` | `ColorGradient` | Filled portion gradient |
| `thumb_style` | `Style` | Thumb style |
| `thumb_gradient` | `ColorGradient` | Thumb gradient |
| `disabled` | `bool` | Disable interaction |
| `disabled_style` | `Style` | Style when disabled |
| `hover_style` | `Style` | Track hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role for the track |
| `focus_style` | `Style` | Focus style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `focus_thumb_style` | `Style` | Thumb when focused |
| `extend_focus_thumb_style` / `inherit_focus_thumb_style` | `Style` / `()` | Extend or inherit the focus theme role for the thumb |
| `hover_thumb_style` | `Style` | Thumb on hover |
| `extend_hover_thumb_style` / `inherit_hover_thumb_style` | `Style` / `()` | Extend or inherit the hover theme role for the thumb |
| `label_style` | `Style` | Label style |
| `padding` | `impl Into<Padding>` | Padding |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `on_key` | `KeyHandler` | Key while focused (caller-first; returning `true` skips default stepping) |
| `on_change` | `Callback<f64>` | Value changed |
| `on_click` | `Callback<f64>` | Click / Enter |

---

## DatePicker

Calendar-based date selection.

| Prop | Type | Description |
|------|------|-------------|
| `year` | `i32` | Current year |
| `month` | `u32` | Current month (1–12) |
| `day` | `u32` | Selected day, clamped to the displayed month |
| `date` | `DateEvent` | Set year, month and day together |
| `locale` | `CalendarLocale` | Month names, weekday labels, week start and month navigation names |
| `week_start` | `Weekday` | Override the current locale's first column |
| `weekday_width` | `u16` | Uniform cell width, at least two columns. Defaults to the widest weekday label. Explicit picker width caps this to fit seven cells. |
| `min_date` / `max_date` | `DateEvent` | Inclusive endpoint limits |
| `disabled_day` | `Fn(DateEvent) -> bool` | Exclude dates from both pointer and keyboard selection |
| `day_button` | `Fn(DateEvent, Button) -> Button` | Customize day rendering before the picker sets size and event routing |
| `title` | `Option<impl Into<Arc<str>>>` | Calendar title |
| `title_style` | `Style` | Border title style |
| `show_outside_days` | `bool` | Show days from adjacent months |
| `border` | `bool` | Draw border (default: `false`) |
| `border_style` | `BorderStyle` | Border appearance |
| `padding` | `impl Into<Padding>` | Padding |
| `style` | `Style` | Base style |
| `header_style` | `Style` | Month/year header style |
| `weekday_style` | `Style` | Weekday name row style |
| `day_style` | `Style` | Regular day style |
| `day_hover_style` | `Style` | Day hover style |
| `extend_day_hover_style` / `inherit_day_hover_style` | `Style` / `()` | Extend or inherit the hover theme role for day cells |
| `selected_style` | `Style` | Selected day style |
| `outside_month_style` | `Style` | Adjacent-month day style |
| `nav_style` | `Style` | Navigation button style |
| `nav_hover_style` | `Style` | Navigation button hover |
| `extend_nav_hover_style` / `inherit_nav_hover_style` | `Style` / `()` | Extend or inherit the hover theme role for navigation buttons |
| `nav_disabled_style` | `Style` | Disabled navigation style |
| `disabled` | `bool` | Disable the whole picker (nav + day cells) |
| `disabled_style` | `Style` | Style applied to day cells when disabled |
| `focusable` | `bool` | Whether the selected day accepts focus |
| `tab_stop` | `bool` | Include the selected day in Tab traversal (default: `true`) |
| `focus_key` | `impl Into<Arc<str>>` | Key on the selected day so focus follows arrows. Default: derived from `title` when set |
| `on_focus` / `on_blur` | `Callback<DateEvent>` | Selected day gained / lost focus |
| `on_key` | `KeyHandler` | Key while the selected day is focused (runs before arrows) |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `on_select` | `Callback<DateEvent>` | Day selected (year, month, day) |
| `on_prev_month` / `on_next_month` | `Callback<()>` | Optional header button handlers. Otherwise the button proposes a valid date through `on_select`. |

Build a date with `DateEvent::new(2028, 2, 29)`. Invalid dates return `None`.
Supply `CalendarLocale::new(months, weekdays)` with twelve names starting with
January and seven labels starting with Sunday. The first displayed column
comes from `week_start`. Set `navigation_labels(previous, next)` to translate
the accessible names of month buttons. English and Sunday-first remain the
defaults. The day buttons expose a full date name and the selected state.

Use `on_select` to update the controlled date. The selected day is one Tab
stop. If it becomes disabled, focus enters on the nearest enabled day in
that month while the selected date remains visible. Give repeated pickers
distinct stable `focus_key` values. The default derives from `title`.

Left/Right move one day and Up/Down one week. A disabled target advances in
the same direction for up to another 31 days. PageUp/PageDown and the header
buttons target the adjacent month, choosing the nearest enabled day to the
current day number. A fully disabled adjacent month blocks that move.
Home/End select the first or last enabled day of this month. Apply the same
bounds and exclusions in any custom header handlers.

## DateRangePicker

Edit an inclusive interval with two linked calendars. Each endpoint has a
single Tab stop. The start cannot pass the end, and the end cannot precede
the start. Supply an initially ordered pair with both endpoints enabled.
The calendars check the endpoints. A disabled day may fall inside a range,
as when a shop closes on a Sunday between pickup and return.

| Prop | Type | Purpose |
|------|------|---------|
| `start` / `end` | `DateEvent` | Controlled endpoint, default 1 January 2024 |
| `calendar` | `DatePicker` | Shared localization, limits, navigation keys, styles and per-day customization. Border enabled by default. |
| `labels` | Two `impl Into<Arc<str>>` arguments | Titles, default Start and End |
| `range_style` | `Style` | Highlight within the interval, default underline |
| `gap` | `u16` | Space between calendars, default 1 |
| `stacked` | `bool` | Stack vertically at narrow widths, default false |
| `on_change` | `Callback<DateRangeEvent>` | Apply both proposed endpoints in the next view |

The range supplies the template's dates, titles and selection callbacks.
Use `calendar(DatePicker::new().border(true).focus_key("booking"))` to get
`booking:start` and `booking:end` as the two focus keys.

## TimePicker

`TimeOfDay::new(hour, minute)` returns `None` outside 00:00–23:59. The clock
uses local wall time with minute precision. Up/Right and Down/Left match
the plus and minus buttons. PageUp/PageDown move an hour. Home/End reach
the first or last allowed minute. Stepping skips excluded targets in the
same increments and stops at day boundaries.

| Prop | Type | Purpose |
|------|------|---------|
| `value` | `TimeOfDay` | Current time, default midnight |
| `min` / `max` | `TimeOfDay` | Inclusive limits |
| `step` | `u16` | Minute increment, minimum and default 1 |
| `disabled_time` | `Fn(TimeOfDay) -> bool` | Exclude choices in both directions |
| `formatter` | `Fn(TimeOfDay) -> String` | Display and accessible time text, default HH:MM |
| `labels` | Three `impl Into<Arc<str>>` arguments | Accessible names for time, earlier and later |
| `button` / `nav_buttons` | One or two `Button` arguments | Customize the time button or the two navigation buttons |
| `style` / `nav_style` / `disabled_style` | `Style` | Time, navigation and disabled styles |
| `disabled` / `focusable` / `tab_stop` | `bool` | Interaction and focus controls |
| `focus_key` | `impl Into<Arc<str>>` | Key on the time button |
| `on_focus` / `on_blur` | `Callback<()>` | Focus change |
| `on_key` | `KeyHandler` | Runs before navigation |
| `on_change` | `Callback<TimeOfDay>` | Proposed time after a change |

## Form

Use `Form` to lay out controls and keep a `tui_lipan::FormState` in component
state. [The booking example](../../examples/booking_form.rs) combines all the
controls below with a local background validation command. Run it with
`cargo run --example booking_form` and try `taken` as the booking code.

| Prop | Type | Purpose |
|------|------|---------|
| `name` | `impl Into<Arc<str>>` | Accessible name |
| `child` / `children` | `impl Into<Element>` / iterator of `Element` | Append one child or replace the ordered content |
| `gap` / `padding` | `u16` / `impl Into<Padding>` | Row gap (default 1) and inner spacing |
| `style` | `Style` | Group style |
| `width` / `height` | `Length` | Form dimensions, auto height by default |

For forms taller than the viewport, wrap the group in a
`ScrollView::new().virtualize(false)` so offscreen inputs remain mounted.

### FormState

1. Register unique names in focus order with `field(name, initial_text)`.
   Use `validator(name, StringValidator)` for text and
   `cross_validator(name, Validator<FormState>)` to compare fields through
   `value(name)`. Rules run on demand. Only read data in cross-field rules
   to avoid recursive validation.
2. Build `field_view(name, label)` and pass it a control. `input(name)` returns
   an `Option<Input>` bound to text, selection and cursor. Route its `on_change`
   through `apply(name, &event)`. Apply every event, including cursor moves.
   The return value indicates a text change. Other controls can call
   `set_value(name, text)`. Store typed dates and numbers in component state.
3. Call `touch(name)` on blur. `error(name)` returns the first failure.
   `visible_error(name)` and `field_view` wait until the field is touched.
   `dirty(name)` compares text to the accepted value. `is_dirty()` checks all
   fields. A cursor move alone has no effect on dirtiness.
4. Route Enter or a submit button to the same message. `validate()` touches
   all fields and returns whether submission can proceed. `is_valid()` checks
   without touching. Pass `first_invalid()`, when present, to
   `ctx.request_focus(key)`. Keys default to field names. Use
   `focus_key(name, key)` to disambiguate repeated forms. Call `mark_clean()`
   after a successful save or `reset()` to restore accepted text and clear
   touched and remote state.

For a remote rule, set `require_async(name, true)` and start a check when
`needs_validation(name)` becomes true. `begin_validation(name)` yields a
`ValidationTicket` only after local rules pass. Move the ticket and required
data into a keyed command. Return the ticket and a `Result<(), ValidationError>`
in a typed message to `finish_validation(ticket, result)`. Keep `FormState`
and the validator closures on the UI thread. The ticket contains no field text.

A pending check blocks submission. Superseded, repeated and post-reset replies
are ignored. Use `async_dependencies(name, ["other"])` for a remote rule
that also reads `other`. Changing either value invalidates the ticket and
any old result. Use `invalidate(name)` to cancel acceptance explicitly.
Cancelling the worker itself remains the command owner's responsibility.

## Field

Wrap one control in `Field::new(label)`. The label becomes its accessible name
unless you set `semantic_name` on the control. The group around both has the
label as its name only when no single control takes it, for example around a date
picker. Set `semantic_name` on the field to name the group yourself. An error
marks the control invalid and becomes its accessible description. A direct
`Input` or `NumberInput` shows it in the input's own error row. Other controls
get a separate error row. Screen readers announce the error when it appears or
changes, wherever the focus is, unless the control is marked with
`sensitive_value(true)`. See [Semantic tree](../automation.md#semantic-tree).
Masked inputs retain their masked semantic value. Keep secrets out of the label,
hint, validation messages and pending content.

| Prop | Type | Purpose |
|------|------|---------|
| `label` | `impl Into<Arc<str>>` | Constructor and accessible name |
| `child` | `impl Into<Element>` | Control to label |
| `focus_key` | `impl Into<Key>` | Key applied to the control |
| `required` | `bool` | Display a marker. Add a matching validation rule in the model. |
| `required_marker` | `impl Into<Arc<str>>` | Localized suffix including spacing, default `" *"` |
| `label_style` / `required_style` / `error_style` | `Style` | Style the default label, marker or error message |
| `label_content` / `help` / `pending_content` | `impl Into<Element>` | Custom visible label including marker, instructions or pending feedback |
| `error` | `Option<impl Into<Arc<str>>>` | Current error text |
| `pending` / `reserve_error_row` | `bool` | Show pending content or reserve one row for validation |
| `width` / `style` | `Length` / `Style` | Width and base style |
| `gap` / `padding` | `u16` / `impl Into<Padding>` | Child spacing and inner padding |

## NumberInput

Keep a `NumberInputState` in component state. Render `NumberInput::bound(&state)`
and apply every `NumberInputEvent` through `state.apply(&event)`. The text
draft accepts partial numbers such as `-` and `1.`, invalid input and pasted
text. A draft edit leaves `state.value()` unchanged. The control is read-only
until you provide `on_change`.

Enter and, by default, blur try to parse a finite `f64` with a decimal point,
check inclusive bounds and run the supplied validator. An empty draft commits
no value unless the field is `required`. On failure the draft
stays editable and `state.error()` holds the error. Escape restores the accepted
value. Up/Down adjust by one step and PageUp/PageDown by ten. Stepping starts
from a finite draft, falling back to the accepted value or zero, and clamps
to bounds before validation. An explicit commit outside the bounds fails.

Screen readers get a spin button with the committed value, limits and step. See
[Semantic tree](../automation.md#semantic-tree).

| Prop | Type | Purpose |
|------|------|---------|
| `value` | `impl Into<Option<f64>>` | Constructor accepts a number or `None` for a blank initial draft |
| `draft` | `impl Into<String>` | Replace the draft without accepting it |
| `input` | `Input` | Customize the editor, including prefix, suffix, padding, colors and caret. Numeric binding owns the text, error, submit and change callbacks. |
| `min` / `max` / `step` | `f64` | Limits and positive finite increment, default unbounded with step 1 |
| `validator` | `Validator<f64>` | Application rules after parsing and limits |
| `required` | `bool` | Reject an empty commit, default false |
| `invalid_message` | `impl Into<Arc<str>>` | Parse, limits and required error |
| `commit_on_blur` | `bool` | Attempt commit before the blur callback, default true |
| `on_change` | `Callback<NumberInputEvent>` | Draft, action, accepted value and error |
| `width` / `disabled_style` | `Length` / `Style` | Editor width and disabled style |
| `disabled` / `focusable` / `tab_stop` | `bool` | Interaction and focus controls |
| `on_focus` / `on_blur` | `Callback<()>` | Focus change |
| `on_key` | `KeyHandler` | Input interceptor before numeric stepping and editing |
