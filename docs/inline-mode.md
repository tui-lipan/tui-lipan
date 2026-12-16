# Inline Viewport Mode

tui-lipan supports rendering in an inline viewport instead of taking over the terminal with an alternate screen. The terminal history remains intact because inline mode does not enter the alternate screen.

[Document previews](widgets/display.md#image-links-and-previews) keep their
text labels in inline mode. A cell-only paint uses colored half blocks for
available previews.

## Surface Modes

The app surface mode determines how the viewport occupies terminal space.

| Mode | Builder | Behavior |
|------|---------|----------|
| Fullscreen | `.fullscreen()` (default) | Takes over the full terminal using the alternate screen. |
| Ephemeral | `.inline_ephemeral(height)` | Inline viewport intended for short-lived sessions (e.g., a list picker). |
| Transcript | `.inline_transcript(height)` | Inline viewport intended for transcript-friendly sessions (e.g., a chat CLI). |

## Viewport Height

Every inline builder accepts either a fixed row count or an `InlineHeight` policy:

| Height | Behavior |
|--------|----------|
| `8` / `InlineHeight::Fixed(8)` | Fixed viewport of 8 rows (clamped to at least 1). |
| `InlineHeight::auto()` | The viewport follows the content's measured height every frame, capped only by the terminal height. |
| `InlineHeight::auto_capped(12)` | Content-sized, but never taller than 12 rows. |

Auto height removes the guesswork of picking a row count: the framework measures the view at the current terminal width after every layout change and grows or shrinks the viewport to match, so widgets are never clipped by a too-small fixed height.

```rust
App::new()
    .inline_ephemeral(InlineHeight::auto())
    .mount(MyPicker)
    .run()
```

Notes on auto height:

- The measured height is the content's natural (minimum) height at the current width; flexible fillers collapse to their minimum.
- If the content exceeds the terminal height or the configured cap, the layout keeps its natural height and the viewport clips the bottom. To scroll through the content, give a `ScrollView` an explicit height. For stacks with limited space in their own layout, see the [the layout guide](widgets/layout.md).
- Open anchored popovers (`Popover`, `Select`, `ComboBox`, `ContextMenu`, `Tooltip`) temporarily expand an auto-height viewport to fit their popup (up to any configured `max` cap and the terminal height) without stretching or shifting the underlying base layout, and shrink the viewport back when the popover closes. If a popup would still overflow the cap or terminal height below its trigger and more space exists above, it flips above instead of adding blank rows below the content.
- Growing the viewport near the bottom of the screen scrolls host output up, exactly like printing lines would.
- On host terminal resize the visible frame stays coherent, but rows the emulator moved into scrollback during its own reflow can remain there as stale copies. This is inherent to inline TUIs (fzf and chat CLIs show the same residue); no app can edit the emulator's scrollback without erasing all of it.

## Basic Setup

### Ephemeral Mode

Best for tools that provide a temporary UI and then exit, leaving only the `exit_view` in scrollback.

```rust
App::new()
    .inline_ephemeral(8)
    .mount(MyPicker)
    .exit_view(|_component, ctx| {
        Text::new(format!("Selected: {}", ctx.state.selection)).into()
    })
    .run()
```

### Transcript Mode

Best for chat-style apps that append messages to terminal history while running.

```rust
App::new()
    .inline_transcript(12)
    // .inline_transcript_with_startup(12, InlineStartupPolicy::ClearHost)
    .mount(ChatApp)
    .run()
```

## Mouse Behavior

| Mode | Mouse default | Behavior |
|------|--------------|----------|
| Fullscreen | Enabled | Wheel events delivered to app; terminal scrollback inactive |
| Inline | **Disabled** | Native terminal scrolling preserved by default |

Enable mouse in inline mode when your app needs wheel events:

```rust
App::new().inline_ephemeral(8).mouse(true).mount(Root).run()
```

Runtime mouse control:

```rust
ctx.mouse_capture_enabled()      // Current state
ctx.set_mouse_capture(true)      // Enable at runtime
ctx.set_mouse_capture(false)     // Disable at runtime
ctx.toggle_mouse_capture()       // Toggle, returns new state
```

## Context Methods for Inline Mode

```rust
ctx.is_inline()                    // true if running in inline mode
ctx.append_transcript_lines(lines) // Append styled lines above the viewport
ctx.append_transcript_element(el)  // Append a rendered Element to history
```

## Transcript / Native Scroll Pattern

Inline transcript mode allows modeling a Claude Code or Gemini CLI style interaction:

- Keep a small live viewport for the composer and any in-progress response.
- Call `ctx.append_transcript_element(element)` when a user/assistant message is complete.
- The appended element is rendered once and inserted into terminal history above the viewport.
- `append_transcript_element` is for already-expanded widget trees. Do not pass `Component` elements or subtrees that still contain them.
- Use `Text::overflow(Overflow::Wrap)` (or `Overflow::Auto` with a width constraint) inside appended subtrees so lines wrap to the current terminal width instead of clipping.

```rust
fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::UserSubmitted(prompt) => {
            ctx.append_transcript_element(message_card("You", &prompt));
            Update::full()
        }
        Msg::AssistantFinished(text) => {
            ctx.append_transcript_element(message_card("Assistant", &text));
            Update::full()
        }
    }
}
```

## Resize Behavior

Inline resize behavior is defined by **surface mode semantics**, not by user-facing terminal wrap controls.

- **Ephemeral mode** keeps a fixed inline viewport, disables terminal autowrap, and preserves the current live session during resize.
- **Transcript mode** resets to a full-height inline surface on resize, clears the visible terminal, and redraws the app from scratch while leaving prior output in native scrollback.

The last terminal column is reserved only for ephemeral inline mode, where autowrap stays disabled during resize.

## Popovers and Overlays in Inline Mode

Anchored popovers (`Popover`, `Select`, `ComboBox`, `ContextMenu`, and `Tooltip`) work in both ephemeral and transcript inline surfaces, for both fixed and auto heights:

- **Fixed inline height** (`InlineHeight::Fixed(rows)`): Popovers are placed using the same rules as fullscreen mode, bounded to the inline viewport — opening at their configured placement, flipping to the opposite side when that side offers more space, shrinking to fit the available side if needed, and clamping inside the viewport.
- **Auto inline height** (`InlineHeight::auto()` / `InlineHeight::auto_capped(max)`): The viewport temporarily grows to accommodate an open popover (up to the cap and terminal height) without stretching the base layout, then shrinks back once the popover closes. When the popup cannot fit below even at the cap or terminal height, it follows the normal auto-flip/clamp rules inside the capped viewport.
- **Clipped triggers**: A root-portal popover can appear only while some part of its trigger is visible within the viewport and any enclosing `ScrollView`.

## Limits in Inline Mode

- **Modal and Toast portals suppressed**: `Modal`, `CommandPalette`, and `Toast` overlays remain disabled in inline mode to avoid terminal history corruption. Use `OverlayScope::Local` overlays or inline widgets instead.
- **Image rendering disabled**: Falls back to text placeholders.
- **Last column reserved**: Avoids width-change soft-wrap artifacts.
- **Mouse coordinates**: Translated from terminal-space to viewport-space before hit testing.

## Examples

- `examples/inline.rs` - Basic inline ephemeral session
- `examples/inline_auto_height.rs` - Content-sized viewport with `InlineHeight::auto()`
- `examples/native_scroll_chat.rs` - Transcript-style native scrollback chat
- `examples/inline_list_picker.rs` - Inline lists, filtering, and activation
- `examples/inline_choices.rs` - Choice selection in inline mode
