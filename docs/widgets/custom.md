# CustomWidget

Use `CustomWidget` for a leaf that needs its own cell drawing or intrinsic
measurement. For a container, compose children with a stack, `Canvas` or a
[composite builder](../patterns.md). Each custom leaf has one focus target,
one hit rectangle and one accessible node.

Run `cargo run --example custom_widget` to try the color picker. Click a swatch,
move with the arrow keys, press Home to reset or q to quit.

```rust
use tui_lipan::{CustomWidget, SemanticRole, Style};

let status = CustomWidget::new(|canvas| {
    let style = canvas.theme().accent;
    canvas.cell(0, 0, '●', style);
    canvas.text(2, 0, "Ready", Style::new());
})
.measure(|_, _| (7, 1))
.semantic_role(SemanticRole::Status)
.semantic_name("Ready");
```

The prelude exports `CustomWidget`. Import `tui_lipan::CustomCanvas` when naming
the draw argument in a helper. Use the same builder inside `ui!`, or pass the
draw function as the `draw` constructor key in `rsx!`.

## Builder

| Method | Argument | Default | Behavior |
|---|---|---|---|
| `new` | `impl Fn(&mut CustomCanvas<'_>) + 'static` | required | Paint the current allocation |
| `measure` | `impl Fn(Option<u16>, Option<u16>) -> (u16, u16) + 'static` | one cell | Return intrinsic columns and rows for the given maximum width and height |
| `width`, `height` | `Length` | `Auto` | Request size along each axis |
| `revision` | `u64` | off | Reuse the last drawing for this mounted leaf |
| `focusable` | `bool` | true with `on_key` | Allow focus by pointer, key or traversal |
| `tab_stop` | `bool` | true | Include a focusable leaf in traversal |
| `disabled` | `bool` | false | Reject input and focus |
| `on_key` | `KeyHandler` | none | Handle focused keys, returning false to let them bubble |
| `on_focus`, `on_blur` | `Callback<()>` | none | Receive queued focus changes |
| `on_mouse_down`, `on_mouse_up`, `on_click` | `Callback<MouseRegionEvent>` | none | Primary press, release over the leaf or completed click |
| `on_mouse_move` | `Callback<MouseMoveEvent>` | none | Pointer motion over the leaf without a pressed button |
| `semantic_role` | `SemanticRole` | `Generic` | Identify the control |
| `semantic_name`, `semantic_description`, `semantic_value` | `impl Into<Arc<str>>` | none | Supply a label, usage hint and current value |
| `semantic_checked` | `SemanticChecked` | none | Report a checked, unchecked or mixed state |
| `semantic_selected`, `semantic_expanded` | `bool` | unset | Report selection and expansion |

## Measuring and drawing

A missing measurement bound means unbounded. Respect zero as a real bound.
For wrapping content, compute the row count at the offered width. The final
allocation can be smaller. Layout may measure more than once, including at
different bounds. Keep both callbacks pure and capture immutable view inputs.

`CustomCanvas` always uses zero-based coordinates relative to the full leaf.
`width()` and `height()` return its allocated dimensions in cells. Iterate
`visible_columns()` and `visible_rows()` to limit work to the visible part
after scrolling, ancestor clipping and partial redraws.

- `cell(x, y, ch, style)` draws one `char`. Wide characters occupy two columns.
- `text(x, y, text, style)` draws one unwrapped `&str` and skips control
  characters. A grapheme crossing either edge is omitted. Later text keeps
  its original column.
- `fill(style)` covers the visible area with spaces. Untouched cells preserve
  the underlying surface. Each write patches the existing style.

All three use `u16` coordinates where applicable and the framework's `Style`.
The same writes reach terminal, hosted and web frames and text captures.
Use `theme()` for the scoped palette, `focused()` for selection and
`focus_visible()` for the [keyboard highlight](../focus.md#focus-visibility).
Use `hovered()` and `disabled()` to paint feedback. Hover tracks interactive leaves and those
with a move handler. Honor `theme().focus_decoration` for optional focus chrome.

## Input and accessibility

Use `ctx.link().callback(...)` and `ctx.link().key_handler(...)` to send typed
messages to the owning component. Pointer events include `local_x`, `local_y`,
`target_w` and `target_h` in the same coordinate system as drawing. Use
`MouseRegion` for drag capture or secondary buttons.

Give each action a keyboard equivalent. A button-like leaf should handle
Enter and Space explicitly. Leave Tab unhandled for traversal. Focus and
click support are advertised from focus eligibility and `on_click`.
Provide a stable `.key(...)` and an independent `.automation_id(...)`.
A semantic name and value must be supplied explicitly. Use
`.sensitive_value(true)` to redact a value in semantics and widget descriptions.
Draw a masked representation too if the screen must hide it.

## Reusing drawings

By default the draw callback runs on every visible paint. With `.revision(n)`
the leaf retains its most recent visible writes in order. Change `n` whenever
captured drawing inputs or the drawing implementation change. Use a stable key
for reordered siblings. Reuse also requires matching size, local clip, theme,
focus, hover and disabled state. Moving an unchanged leaf replays its writes
at the new origin against the current background.

Measurement, event handlers and accessibility metadata remain independent of
the paint revision. Only opt in if skipping the drawing work is useful.
Retained memory scales with the number and text of visible writes, including
overdraw. Prefer a single `text` call for a run of cells with one style.
