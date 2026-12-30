# Overlays & Navigation Widgets

With [reduced motion or motion off](../components.md#motion-preference), modals and popovers
open and close immediately. A toast still observes its timeout and hover pause. Dismissal
and restacking need no animation frames.

## Overlay Z-Ordering

Overlays are rendered above the main content at the root level:

1. **Modal** - lowest (backdrop covers entire screen)
2. **Popover** - middle
3. **Toast** - highest (always visible)

---

## Modal

Create a centered dialog with `Modal::new().title("Title")`. By default the dialog
opens at the root regardless of declaration location.
Root-portal modals capture keyboard focus and backdrop pointer routing; if the
modal content has no focusable descendants, focus is suspended until the modal is
dismissed. Use `OverlayScope::Local` only for inline composition without full
modal focus/backdrop semantics. A local backdrop handles clicks inside its panel
but outside the dialog frame. Local scope leaves Escape and focus traversal to
the enclosing component. Run `cargo run --example modal_percent_repro` to compare
both scopes.

Root capture is independent of `FocusPolicy`: `auto_focus: true` also focuses and traps under
`Manual`. With `auto_focus: false`, capture and trapping remain active while focus is suspended.
Dismissal restores the prior entry, including an unfocused `OnDemand` state; so does rendering a
controlled overlay closed.

| Prop | Type | Description |
|------|------|-------------|
| `title` | `impl Into<RichText>` | Optional dialog title set after `Modal::new()` |
| `child` | `Element` | Dialog content |
| `scope` | `OverlayScope` | `RootPortal` (default) or `Local` |
| `animation` | `impl Into<Option<VisibilityAnimation>>` | Opt-in enter/exit timing and custom paint effects for a complete root-portal frame; `None` disables it |
| `chrome` | `impl Into<Option<OverlayChrome>>` | Opt-in host-drawn rounded corners and soft drop shadow (`None` inherits `Theme::overlay_chrome.modal`, off by default; `Some(OverlayChrome::NONE)` forces square/unshadowed). Needs a background in every cell ([why](../styling.md#overlay-chrome-native-hosts-only)). Ignored in a terminal |
| `auto_focus` | `bool` | Focus the first focusable descendant (`true` by default); `false` suspends focus while retaining the modal trap |
| `on_close` | `Callback<()>` | Close callback (Esc/backdrop click) |
| `dismiss_on_escape` | `bool` | Root scope only. Defaults to true, which fires `on_close` or traps Esc when absent. False lets Esc reach focused widgets |
| `dismiss_on_click_outside` | `bool` | Both scopes. Defaults to true. False keeps backdrop clicks from calling `on_close` and preserves root pointer capture |
| `width` | `Length` | Dialog width |
| `height` | `Length` | Dialog height |
| `max_height` | `Length` | Cap the modal height; pair with `height(Length::Auto)` so the modal hugs its content but never exceeds the cap (inner content scrolls past it) |
| `reserve_height` | `Length` | For `RootPortal` modals: center as if the modal were this tall, then top-align it in that band, so the top edge stays fixed as content grows and shrinks. Positions only — content taller than the band extends past its bottom |
| `backdrop_style` | `Style` | Backdrop overlay style. A backdrop that dims or tints also dims images behind it ([details](terminal-images.md#under-a-modal-backdrop)) |
| `spotlight` | `impl IntoIterator<Item = impl Into<Key>>` | Keys of widgets beneath a `RootPortal` modal to exclude from `backdrop_style` (their laid-out rects keep original colours, images, and effects; unmatched keys are ignored) |
| `frame_style` | `Style` | Dialog container style. Without a `bg`, the dialog is solid terminal background in both scopes and hides the content beneath it; set a `bg` (solid or translucent) to paint it instead |
| `focus_style` | `Style` | Dialog frame style while the modal or a descendant holds focus |
| `extend_focus_style` | `Style` | Extend the themed dialog frame focus style |
| `inherit_focus_style` | — | Restore the themed dialog frame focus style |
| `focus_style_slot` | `StyleSlot` | Set the dialog frame focus style slot directly (`Replace` / `Extend` / `Inherit`) |
| `border_style` | `BorderStyle` | Dialog border |
| `padding` | `impl Into<Padding>` | Dialog inner padding |
| `title_style` | `Style` | Title style |

```rust
// Fragment. See examples/modal_animation.rs.
if ctx.state.show_confirm {
    Modal::new().title("Confirm Delete")
        .dismiss_on_click_outside(false)
        .child(
            VStack::new()
                .gap(1)
                .child(Text::new("This action cannot be undone."))
                .child(
                    HStack::new().gap(1)
                        .child(Button::new("Cancel")
                            .on_click(ctx.link().callback(|_| Msg::CancelDelete)))
                        .child(Button::new("Delete")
                            .style(Style::new().fg(Color::White).bg(Color::Red))
                            .on_click(ctx.link().callback(|_| Msg::ConfirmDelete)))
                )
        )
        .on_close(ctx.link().callback(|_| Msg::CancelDelete))
        .into()
} else {
    Element::empty()
}
```

**Content-hugging modals with a stable top** - a modal whose content grows and
shrinks (for example a `SearchPalette` filtered as the user types) can hug its
content while staying capped, without drifting toward the vertical center as it
shrinks:

```rust
Modal::new().title("Commands")
    .height(Length::Auto)              // hug the visible rows
    .reserve_height(Length::Percent(50)) // center a 50%-tall band; top-align in it
    .max_height(Length::Percent(75))   // ...but never grow past 75% of the viewport
    .padding(0)
    .child(SearchPalette::<String>::new())
```

Without `reserve_height`, the modal re-centers by its actual height, so a
shrinking palette drifts upward toward the middle each keystroke. With it, the
overlay is centered as if it were `reserve_height` tall, then the content is
top-aligned within that reserved band, fixing the top edge at
`(viewport - reserve_height) / 2`. Has no effect in `OverlayScope::Local`.

`reserve_height` **positions**; `max_height` **bounds**. They are independent, so
content taller than the band keeps the same top edge and extends past the band's
bottom — as above, a modal anchored a quarter of the way down the viewport that
may grow to 75% of it. Give a modal `reserve_height` without a `max_height` and
it can run off the bottom of the screen.

---

### Animate a modal or picker

`Modal::animation` is opt-in. Give the resulting element a stable key and place it directly in a
`ZStack`, `Canvas`, `VStack`, or `HStack`. Removing it from the view retains the frame through its
exit, while releasing focus and disabling all retained input handlers. Reopening the same key
reverses from the current visibility. Unkeyed elements or unsupported parents disappear immediately
when removed. `OverlayScope::Local` does not use this root-overlay animation.

```rust
use tui_lipan::prelude::*;

let picker: Element = Modal::new()
    .title("Commands")
    .animation(VisibilityAnimation::new())
    .child(Text::new("Choose a command"))
    .into();
let root: Element = ZStack::new().child(picker.key("commands")).into();
```

`VisibilityAnimation` fades in over 150 ms and out over 100 ms. Use `.enter(TransitionConfig)` and
`.exit(TransitionConfig)` for independent durations and easing. A zero duration snaps to its target.
The active recipe is held for the current transition; view rebuilds do not restart it.

Use `.effect(|context| VisualEffect::Custom(...))` to replace the content fade with an application
pattern such as a portal, scan, or dissolve. `context.progress` is visibility from zero to one;
enter runs toward one and exit toward zero. `context.phase` distinguishes entry and exit when an
effect needs different behavior in each direction. The factory runs on the UI thread and can
capture `Rc` configuration. The complete frame, including its title and border, receives the effect.
At full visibility the factory is idle and the frame paints normally.

Use `.slide(dx, dy)` to travel in as well. Hidden content sits `dx` of its own width and `dy` of
its own height away from its place and moves there as visibility rises; exit travels back out.
`.slide(1.0, 0.0)` enters from one full width to the right. The fade or custom effect runs alongside
the slide, which is painting only: hit-testing uses the resting rectangle, and content past the
screen edge is clipped. Toasts, modals, and popovers slide; inline hosts ignore it.

Use `.handoff()` when one Modal can open in the update that removes another, such as a picker
that leads to a second picker. With it set on both, the arriving Modal starts at the visibility the
departing one had and the departing one is dropped, so the swap takes one frame and the backdrop
holds steady instead of the new Modal fading in over the remains of the old. Both must be children
of the same `ZStack` or `Canvas`. Opening or closing a Modal on its own animates as usual.

A custom `CellEffect` can implement `uses_backdrop` and `apply_with_backdrop` to restore the live
cells beneath erased areas. Its backdrop includes the dialog's current dim. The backdrop dim follows
visibility separately, so a custom effect does not receive an additional automatic content fade.

Run `cargo run --example modal_animation` for a complete application-defined portal with entry,
retained exit, backdrop compositing, and focus handling. Animation controls presentation; removing
and re-adding a component still follows its normal component lifecycle.

`CommandPalette::animation(...)` forwards the recipe to its Modal. Give the palette element a stable
key in a retention-capable container. Transparent component roots retain their portal frame during exit.

## Toast Notifications

Toasts use `ctx.toast()` - no view tree setup required.

**App configuration:**

```rust
// Fragment. See examples/showcase.rs.
App::new()
    .toast_placement(ToastPlacement::BottomEnd)  // default
    .toast_gap(1)
    .mount(Root)
    .run()
```

**Showing toasts:**

```rust
// Fragment. See examples/showcase.rs.
fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::SaveSuccess => {
            ctx.toast().push(Toast::new("Saved successfully!"));
            Update::full()
        }
        Msg::SaveError(e) => {
            ctx.toast().push(
                Toast::new(format!("Save failed: {e}"))
                    .title("Error")
                    .border(true)
            );
            Update::full()
        }
        Msg::ShowCustom => {
            let id = ctx.toast().push(
                Toast::new("Custom message")
                    .duration(10.0)
                    .border(true)
            );
            ctx.state.toast_id = Some(id);  // Store to dismiss later
            Update::full()
        }
        Msg::DismissToast => {
            if let Some(id) = ctx.state.toast_id.take() {
                ctx.toast().dismiss(id);
            }
            Update::none()
        }
    }
}
```

**ToastHandle methods:**

| Method | Description |
|--------|-------------|
| `animation` | `VisibilityAnimation` | Shared visibility recipe; defaults to the existing 150 ms entry / 100 ms exit fade |
| `.push(Toast)` | Show toast, returns `OverlayId` |
| `.renew(id)` | Restart an active toast's dismissal countdown without redrawing it |
| `.dismiss(id)` | Dismiss a specific toast |
| `.dismiss_immediately(id)` | Remove a toast synchronously without its exit transition; returns whether it was still on screen |
| `.clear()` | Clear all toasts |

Use `.dismiss_immediately(id)` before pushing a replacement when the old and new toast must never
occupy the stack at the same time. Ordinary dismissal should use `.dismiss(id)` so the toast keeps
its exit transition.

`Toast::animation(VisibilityAnimation)` configures timing and custom effects using the existing
managed-overlay clock. Timeout dismissal and hover reversal use the recipe's exit and entry timing.
`dismiss_immediately` still removes the toast synchronously. Without customization, timing and fade
behavior remain unchanged.

Toasts stack in arrival order, so one arriving or leaving moves the others. `Toast::restack(TransitionConfig)`
makes a toast glide to its new place instead of jumping there. Pair it with a recipe that slides
toward the placement's edge for toasts that enter and leave from the side:

```rust
use std::time::Duration;
use tui_lipan::prelude::*;

let motion = TransitionConfig {
    duration: Duration::from_millis(220),
    easing: Easing::EaseOutQuad,
};
let toast = Toast::new("Saved")
    .animation(VisibilityAnimation::new().enter(motion).slide(1.0, 0.0))
    .restack(motion);
```

**ToastPlacement:** `TopStart`, `TopCenter`, `TopEnd`, `BottomStart`, `BottomCenter`, `BottomEnd` (default).

**Toast props:**

| Prop | Type | Description |
|------|------|-------------|
| `message` | `impl Into<Arc<str>>` | **Constructor** - toast text |
| `Toast::rich` | `impl Into<RichText>` | **Constructor** - toast text with per-span styles |
| `duration` | `f64` | Auto-dismiss delay in seconds |
| `copyable` | `bool` | Allow copying text by right-clicking the toast; bordered toasts also show a copy glyph by default |
| `copy_text` | `impl Into<Arc<str>>` | Copy this text instead of the displayed message; enables copying |
| `on_click` | `Callback<()>` | Run an action on a left click or activation through the toast handle |
| `dismiss_on_click` | `bool` | Dismiss on click or keyboard activation (default true) |
| `copy_affordance` | `ToastCopyAffordance` | Optional visual copy control (`BorderGlyph` or `None`) |
| `title` | `Option<impl Into<Arc<str>>>` | Optional title |
| `title_prefix` | `impl Into<RichText>` | Title prefix symbol |
| `title_suffix` | `String` | Title suffix |
| `title_alignment` | `Align` | Title alignment |
| `title_style` | `Style` | Title style |
| `message_style` | `Style` | Message style |
| `frame_style` | `Style` | Container style |
| `border` | `bool` | Show border |
| `border_style` | `BorderStyle` | Border style |
| `padding` | `impl Into<Padding>` | Padding |
| `width` | `Length` | Width |
| `min_width` | `Length` | Minimum width |
| `max_width` | `Length` | Maximum width |
| `wrap` | `bool` | Wrap long messages |
| `animation` | `VisibilityAnimation` | Entry and exit timing, slide, and custom effects |
| `chrome` | `impl Into<Option<OverlayChrome>>` | Opt-in host-drawn rounded corners and soft drop shadow (`None` inherits `Theme::overlay_chrome.toast`, off by default; `Some(OverlayChrome::NONE)` forces square/unshadowed). Needs a background in every cell ([why](../styling.md#overlay-chrome-native-hosts-only)). Ignored in a terminal |
| `restack` | `TransitionConfig` | Glide to a new stack position; zero duration (the default) jumps |
| `decoration` / `decorations` | `FrameDecoration` | Edge decorations |

Use `Toast::rich(...)` when part of the message needs its own style, such as a highlighted name or
a dimmed hint line. Each span's style is laid over `message_style`, so a span only sets what differs:

```rust
let toast = Toast::rich(vec![
    Span::new("vim").style(Style::new().fg(Color::Cyan).bold()),
    Span::new(" is not available\n"),
    Span::new("set $EDITOR").style(Style::new().dim()),
])
.message_style(Style::new().fg(Color::White));
```

The toast's `message` is the plain text of the spans, which is what copying takes unless
`.copy_text(...)` is set.

Use `Toast::new("...").copyable(true)` for error strings, paths, command output, or IDs that
users may need to paste elsewhere. The copied text is the toast message by default. Use
`.copy_text(full_path)` when the displayed text abbreviates a value. Right-click anywhere
inside a copyable toast to copy it; a left click dismisses the toast by default. Set `.on_click(...)`
to run an action on left click. The toast still dismisses unless `.dismiss_on_click(false)` is set.
Bordered toasts also render a copy glyph by default. Use
`.copy_affordance(ToastCopyAffordance::None)` to keep the
right-click copy behavior without showing the glyph. Successful toast copies briefly apply
`ClipboardConfig::copy_feedback.style` for its `duration`, matching selection-copy feedback, unless
the effect is `CopyFeedbackEffect::Off`.

**Keyboard actions.** Bind an app shortcut in `Component::on_key` or a command
to `ctx.toast().activate(id)` for the `OverlayId` returned by `push`, or to
`ctx.toast().activate_latest()` for the newest live actionable toast. Both
return `bool`, call the same action as a left click and respect `dismiss_on_click`.
Missing, passive and closing toasts are skipped. These calls leave focus alone.
Include the shortcut in the message and keep a persistent route to consequential
actions. The [workspace example](../../examples/keyboard_workspace.rs) binds U
to the toast and keeps an Undo link available after it expires.

Hovering a toast pauses its auto-dismiss countdown without resetting it. If the pointer catches a
toast during its automatic fade-out, the toast fades back in and remains paused; after the pointer
leaves, it stays active for up to one additional second before fading out again.

> Toasts are suppressed in inline mode to avoid terminal history corruption.

---

## Popover

A controlled floating panel. Set `open` from app state and clear it in
`on_close`. Choose the focus and pointer policy for the content.

| Root-portal use | Configuration | Behavior |
|---|---|---|
| Passive help | Prefer [Tooltip](#tooltip) for hover or focus. For explicit placement use `capture_focus(false).capture_pointer(false)` with static content | The trigger keeps focus. Empty popup space passes clicks through. |
| Autocomplete | `capture_focus(false).fit_trigger_width(true)` with pointer capture left on | Keep typing and handling navigation in the editor. Clickable suggestions still receive pointer input. |
| Interactive panel | Default `capture_focus(true).auto_focus(true).capture_pointer(true)` | Focus moves into the panel, Tab stays inside and dismissal restores prior focus. |

If the editor handles Escape itself, set `close_on_escape(false)`. Turning off
`auto_focus` alone suspends focus inside a capturing popup. Use
`capture_focus(false)` to continue typing in the trigger.

Root-portal popovers are suppressed while an ancestor ScrollView fully clips
the trigger. Their content stays mounted and their controlled open state is
preserved, but they do not paint, capture focus, or enter the Tab ring. They
reappear when the trigger becomes visible. A partially visible trigger can
still show its popover, whose content can extend beyond the scroll viewport.
Content inside a root Portal, including a Modal or root Popover, does not
inherit ScrollView clipping from the overlay's declaration site.

| Prop | Type | Description |
|------|------|-------------|
| `trigger` | `Element` | The trigger element |
| `content` | `Element` | Popover content |
| `anchor_table_cursor` | `bool` | Anchor to the visible cursor cell of a direct `Table` trigger. Requests closure when that cell leaves view. While the selected row of an on-demand table is loading, the content hides without closing. Default `false`. |
| `open` | `bool` | Controlled open state |
| `scope` | `OverlayScope` | `RootPortal` (default) or `Local` |
| `animation` | `impl Into<Option<VisibilityAnimation>>` | Opt-in popup lifecycle timing and custom effects; keep the widget mounted and change `open` |
| `chrome` | `impl Into<Option<OverlayChrome>>` | Opt-in host-drawn rounded corners and soft drop shadow for root-portal popovers (`None` inherits `Theme::overlay_chrome.popover`, off by default; `Some(OverlayChrome::NONE)` forces square/unshadowed). Needs a background in every cell ([why](../styling.md#overlay-chrome-native-hosts-only)). Ignored in a terminal |
| `capture_focus` | `bool` | Capture and trap focus in a root-portal popover (`true` by default); disable for passive overlays whose trigger retains keyboard focus |
| `capture_pointer` | `bool` | Block unhandled pointer events inside root-portal content (`true` by default); `false` lets non-interactive popup space pass through while interactive descendants still receive events |
| `auto_focus` | `bool` | Focus the first focusable descendant (`true` by default); `false` suspends focus while retaining capture/trapping |
| `close_on_escape` | `bool` | Dismiss root-portal popover directly on `Esc` (`true` by default); `false` passes `Esc` through to focused content |
| `on_close` | `Callback<()>` | Close callback |
| `placement` | `PopoverPlacement` | `Above`, `Below`, `Left`, `Right` + start/center/end variants |
| `offset` | `impl Into<PopoverOffset>` | Shift from the placed position; mirrored on the flipped axis when `auto_flip` flips |
| `clamp` | `bool` | Keep within screen bounds |
| `auto_flip` | `bool` | Flip to the opposite side when out of bounds and that side has at least as much room (more room, for vertical flips); the offset flips with it |
| `min_trigger_width` | `bool` | Keep popover at least as wide as the trigger; content may still make it wider |
| `fit_trigger_width` | `bool` | Force popover width to exactly match the trigger, unless capped by `max_width` |
| `max_width` | `Length` | Cap the resolved popover width; percent resolves against overlay bounds |
| `anchor` | `Option<(u16, u16)>` | Absolute content-coordinate anchor instead of trigger rect. With `clamp`, a popover too tall for either side of the point slides over it instead of shrinking |
| `anchor_area` | `impl Into<Option<Rect>>` | Place against this area of the trigger (relative to its top-left corner) instead of the whole trigger; follows the trigger as it moves. `anchor` wins |

`Popover` renders through the root overlay pipeline by default, so it appears above normal in-tree content and captures focus while open. Auto-focus and trapping remain active under `FocusPolicy::Manual`. Use `.capture_focus(false)` for passive root-portal overlays, such as autocomplete suggestions, that must render above the tree while the trigger retains keyboard focus. Use `.scope(OverlayScope::Local)` when the content should stay inside parent stacking order; in local scope `max_width(Length::Percent(..))` and automatic shrinking resolve against the enclosing local host, content stays mounted while `open` is true, hides with an empty rectangle rather than covering its trigger's entire visible area when the host has no room beside it, and scrolls away clipped by the host when the trigger scrolls out of view. Use `.auto_focus(false)` for a capturing popover that must suspend focus while retaining its trap.

With `.capture_pointer(false)` and `.capture_focus(false)`, unhandled clicks inside
passive content continue through lower overlays before reaching background controls.
A lower popover can still consume or dismiss an outside click. Interactive descendants
in the upper popup receive their clicks before those lower-overlay policies run.

By default, `Popover` uses `.min_trigger_width(true)`: the overlay is at least as wide as its trigger but can grow wider for long content. Use `.fit_trigger_width(true)` for exact trigger width, or `.max_width(...)` to cap content-driven growth.


### Animate popup content

`Popover::animation(VisibilityAnimation::new())` animates root-portal content when `open` changes.
Keep the Popover mounted while closing. Its trigger stays active; closing content releases focus,
dismissal, pointer capture, and callbacks immediately, then unmounts when the exit finishes.
Reopening reverses from the current visibility. Closed content does not mount or animate until opened.
Local-scope popovers keep their existing immediate behavior.

`Select`, `ComboBox`, `ContextMenu`, and `Tooltip` expose the same `.animation(...)` property and
forward it to Popover. Tooltips stay passive and do not acquire focus because animation is enabled. Animated
tooltips never fade over one another: a tooltip that opens ends any other tooltip's fade-out, and
one that swaps in without waiting (after warm-up, or between nested tooltips) appears at once.
Only a tooltip that waited for its delay fades in.

```rust
Popover::new()
    .trigger(Button::new("Options"))
    .content(Text::new("Popup content"))
    .open(true)
    .animation(VisibilityAnimation::new())
```

Run `cargo run --example visibility_animation` for an interactive Animation Studio comparing
Modal, Popover, Toast, and Accordion with Portal, Scan, and Fade recipes. Press `D` for a guided
tour or `S` for slow mode. The same custom-effect factory receives each widget's visibility and
phase, and can restore live backdrop cells for portal, scan, or wipe reveals.

---

## Tooltip

Tooltips do not capture focus or block pointer events. If viewport clamping places
a tooltip over its trigger, the trigger remains hoverable and clickable.

Help text or a rich card on hover or focus. `Tooltip::new` takes a string or any element: rich
content (styled rows, icons, a summary card) gets the same delay, warm-up, and passive behavior as
plain text, and shares warm state with every other tooltip. Content must stay non-interactive; the
popup never takes focus or pointer input. Its text also
[describes the control](../automation.md#semantic-tree) to screen readers while closed.

`Tooltip::new` takes `impl Into<TooltipContent>`. Every standard string type converts, but a helper
generic over `impl Into<Arc<str>>` must convert first: `let text: Arc<str> = text.into();` then
`Tooltip::new(text)`.

Set `delay` to wait before a hover opens the tooltip, as desktop apps do: sweeping the pointer
across a toolbar then opens nothing. Once one delayed tooltip has shown, a neighbour opens at once
if the pointer reaches it within `skip_delay`. Visible keyboard focus skips the delay. Pressing a
mouse button on the trigger immediately hides its automatic tooltip and cancels any pending
delay. Moving within the trigger keeps it hidden until the pointer leaves and re-enters.
The trigger still receives the press and keeps its hover styling.

A controlled tooltip (`open(...)`) follows the supplied value even on a press. It runs no hover
timer, so it never warms its neighbours. Changing `delay` mid-hover counts from when the pointer arrived.

Nested tooltips, such as a button's tooltip on a row with a hover card, behave like one set of
controls. One shows at a time: while the pointer is on the nested trigger, the outer tooltip hides.
Once either has shown, moving between them swaps tooltips at once, in both directions; a hidden
outer tooltip stays revealed and comes back immediately. Until then, each delay counts only time
spent on its own part, so moving onto the nested trigger cancels the outer delay and moving back
starts it again.

Warm-up stays within a `warmup_group`. Give large hover cards their own group, so that closing one
does not open the small tooltips of nearby controls at once. With a zero `skip_delay` as well, each
card in a list waits for its delay:

```rust
use std::time::Duration;

let cards = TooltipConfig::new()
    .delay(Duration::from_secs(1))
    .warmup_group("hover-cards")
    .skip_delay(Duration::ZERO);
```

| Prop | Type | Description |
|------|------|-------------|
| `animation` | `impl Into<Option<VisibilityAnimation>>` | Opt-in popup animation, forwarded to Popover |
| `scope` | `OverlayScope` | `RootPortal` (default) or `Local`. Local scope keeps the tooltip inside its nearest local host, clipped and flipped there, without entering the root overlay pipeline |
| `content` | `impl Into<TooltipContent>` | **Constructor** - a string, or any element for rich content |
| `child` | `Element` | The element to add tooltip to |
| `open` | `bool` | Controlled open state; overrides automatic behavior |
| `auto` | `bool` | Auto-show on hover/focus |
| `show_on_focus` | `bool` | Show automatically on [visible keyboard focus](../focus.md#focus-visibility) (default `true`) |
| `delay` | `Duration` | Hover time before the tooltip opens (default zero) |
| `skip_delay` | `Duration` | Open at once if another delayed tooltip closed this recently (default `DEFAULT_TOOLTIP_SKIP_DELAY`, 300 ms) |
| `warmup_group` | `impl Into<Arc<str>>` | Warm up only with tooltips in the same group; tooltips without one share the default group |
| `text_style` | `Style` | Style for string content; element content carries its own styles |
| `container_style` | `Style` | Tooltip container style |
| `border` | `bool` | Show border |
| `border_style` | `BorderStyle` | Border style |
| `padding` | `impl Into<Padding>` | Inner padding |
| `max_width` | `Length` | Cap the popup width (percent resolves against the overlay bounds) |
| `placement` | `PopoverPlacement` | Tooltip placement |
| `offset` | `impl Into<PopoverOffset>` | Shift from the placed position; mirrored when `auto_flip` flips |
| `clamp` | `bool` | Keep within screen bounds |
| `auto_flip` | `bool` | Flip when out of bounds |
| `config` | `TooltipConfig` | Replace all of the timing, surface and placement props above at once |

`TooltipConfig` holds the timing, scope, surface and placement props (`animation` through `auto_flip`)
with the same builders. Build one for the app and pass it to every `Tooltip` with `.config(...)`
and to widgets that show tooltips for parts of themselves, such as
[`DocumentView::tooltips`](display.md#tooltips), so they all open and look alike.

```rust
// Fragment. See examples/showcase.rs.
Tooltip::new("This button saves your work")
    .auto(true)
    .delay(Duration::from_millis(800))
    .placement(PopoverPlacement::AboveCenter)
    .child(
        Button::new("Save")
            .on_click(ctx.link().callback(|_| Msg::Save))
    )

// Rich content: a hover card beside a list row
Tooltip::new(
    VStack::new()
        .child(Text::new(thread.title.clone()).style(title_style))
        .child(Text::new(format!("{} files changed", thread.changed)).style(muted)),
)
.delay(Duration::from_secs(1))
.placement(PopoverPlacement::RightStart)
.offset((2, 0))
.max_width(Length::Px(56))
.child(row)
```

When help needs a button, move the card into a controlled [Popover](#popover).
Here the trigger opens it with click, Enter or Space. Handle `Msg::Help(false)`
by clearing `help_open` on either dismissal path.

```rust
// Fragment. See examples/search_palette_hub.rs.
Popover::new()
    .trigger(Button::new("Help").on_click(ctx.link().callback(|_| Msg::Help(true))))
    .open(ctx.state.help_open)
    .content(
        VStack::new()
            .child(Text::new("Save writes the current document."))
            .child(Button::new("Done").on_click(ctx.link().callback(|_| Msg::Help(false)))),
    )
    .on_close(ctx.link().callback(|_| Msg::Help(false)))
```

---

## Accordion

Collapsible content sections.

| Prop | Type | Description |
|------|------|-------------|
| `animation` | `impl Into<Option<VisibilityAnimation>>` | Opt-in reversible section reveal and height reflow |
| `exclusive` | `bool` | Show the first expanded section only, default false |
| `expansion` | `AccordionExpansion` | Optional controlled ID set, overrides legacy flags |
| `on_expansion` | `Callback<AccordionExpansionEvent>` | Proposal with ID, index and next expansion |
| `gap` | `u16` | Gap between sections |
| `padding` | `impl Into<Padding>` | Outer padding |
| `border` | `bool` | Section border |
| `border_style` | `BorderStyle` | Section border style |
| `style` | `Style` | Container style |
| `header_style` | `Style` | Header idle style |
| `header_hover_style` | `Style` | Header hover style |
| `header_focus_style` | `Style` | Header focus style |
| `header_padding` | `impl Into<Padding>` | Header padding |
| `content_padding` | `impl Into<Padding>` | Content area padding |
| `content_border` | `bool` | Content area border |
| `content_style` | `Style` | Content area style |
| `expanded_icon` | `impl Into<Arc<str>>` | Expanded section icon |
| `collapsed_icon` | `impl Into<Arc<str>>` | Collapsed section icon |
| `disabled_style` | `Style` | Style when disabled |
| `focusable` | `bool` | Whether accordion headers can accept focus (default: `false`) |
| `tab_stop` | `bool` | Include focusable headers in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Header focus gained / lost |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `on_toggle` | `Callback<usize>` | Section index requested by click, Space or Enter |

With `exclusive(true)` the first `AccordionItem::expanded(true)` wins in display
order. Commit an `on_toggle` request by clearing the previous flag and setting the
requested flag, or clearing it too when closing the current section. Remove
`exclusive(true)` to keep multiple flags open. Opt into keyboard headers with
`focusable(true)`. Disabled headers skip activation.

For dynamic sections, use `AccordionItem::id(impl Into<ItemId>)` and supply
`AccordionExpansion::Single(Option<ItemId>)` or `Multi(BTreeSet<ItemId>)`.
Return the proposed `event.next` on the next render to commit. A multi proposal
keeps IDs that are currently filtered out. Unidentified and duplicate sections
stay collapsed and disabled in ID mode. The framework diagnoses duplicate IDs
and mixing expansion with `exclusive` or individual `expanded` flags.
See `cargo run --example visibility_animation`.

```rust
use tui_lipan::{Accordion, AccordionExpansion, AccordionItem, Text};

let sections = Accordion::new()
    .focusable(true)
    .expansion(AccordionExpansion::Single(Some("one".into())))
    .item(AccordionItem::new("Section 1", Text::new("First body")).id("one"))
    .item(AccordionItem::new("Section 2", Text::new("Second body")).id("two"));
```

`Accordion::animation(VisibilityAnimation::new())` uses `Animated::visibility` to retain closing
section content, disable its input immediately, and reflow its height with visibility progress.
Headers remain active during closing. A rapid toggle reverses from the current height and effect
progress. Initially collapsed nested components never mount. Closing disposes their component
scopes immediately while their inert visuals finish the exit; reopening mounts fresh scopes.
Custom effects are optional; an ordinary recipe fades
and clips the content while neighboring sections move.

## CommandPalette

`CommandPalette` is a composite overlay widget that reads commands from `ctx.command_registry()` and renders them through `SearchPalette<CommandId>` inside a `Modal`.

Use `ctx.register_command(...)` inside a component to register component-scoped commands, or `ctx.command_registry().register(...)` for app-wide commands.

With an empty query the palette lists commands under their categories. By default, typing ranks every match
by score in one list: a command whose label matches leads one that only matches through its
description or keybinding hint.

| Prop | Type | Description |
|------|------|-------------|
| `on_close` | `Callback<()>` | Fired when the modal closes or a command executes |
| `match_mode` | `SearchMatchMode` | `Fuzzy` by default, `Hybrid` for tiered ranking or `External` for an unfiltered registry |
| `case_matching` / `normalization` | `CaseMatching` / `Normalization` | Smart defaults, normalization applies to fuzzy search |
| `typo_tolerance` | `bool` | Enable one edit per eligible fuzzy term |
| `preserve_groups` | `bool` | Keep categories and their order while searching |
| `match_style` | `Style` | Style matching text |
| `placeholder` / `input_prefix` | `impl Into<Arc<str>>` | Empty field hint and persistent query prefix |
| `input_padding` / `input_style` | `impl Into<Padding>` / `Style` | Search field padding and base style |
| `input_border` / `input_divider` | `bool` | Field border (off) and result divider (on) |
| `show_disabled` | `bool` | Include disabled commands in results (muted and non-activating) |
| `title` | `impl Into<RichText>` | Modal title |
| `width` | `Length` | Modal width |
| `height` | `Length` | Modal height |
| `scope` | `OverlayScope` | `RootPortal` (default) or `Local` |
| `animation` | `impl Into<Option<VisibilityAnimation>>` | Opt-in enter/exit timing and custom paint effects for a complete root-portal frame; `None` disables it |
| `chrome` | `impl Into<Option<OverlayChrome>>` | Opt-in host-drawn rounded corners and soft drop shadow, forwarded to its `Modal` (`None` inherits `Theme::overlay_chrome.modal`, off by default; `Some(OverlayChrome::NONE)` forces square/unshadowed). Needs a background in every cell ([why](../styling.md#overlay-chrome-native-hosts-only)). Ignored in a terminal |
| `backdrop_style` | `Style` | Backdrop overlay style |
| `spotlight` | `impl IntoIterator<Item = impl Into<Key>>` | Keys of widgets beneath the palette to exclude from `backdrop_style`, forwarded to [`Modal::spotlight`](#modal) |
| `frame_style` | `Style` | Modal frame style |
| `border` | `bool` | Show modal border |
| `border_style` | `BorderStyle` | Modal border style |
| `padding` | `impl Into<Padding>` | Modal content padding |
| `title_style` | `Style` | Title style |
| `title_alignment` | `Align` | Title alignment |

```rust
// Fragment. See examples/command_palette.rs.
fn init(&mut self, ctx: &mut Context<Self>) -> Update {
    let link = ctx.link().clone();
    ctx.register_command(
        CommandEntry::builder("app.toggle-wrap")
            .label("Toggle word wrap")
            .description("Enable or disable editor wrapping")
            .category("Application")
            .shortcut("ctrl-w".parse().unwrap())
            .handler(Callback::new(move |_| link.send(Msg::ToggleWrap)))
            .build(),
    );
    Update::none()
}

fn view(&self, ctx: &Context<Self>) -> Element {
    if ctx.state.show_palette {
        CommandPalette::new()
            .title("Commands")
            .match_mode(tui_lipan::SearchMatchMode::Hybrid)
            .input_prefix("> ")
            .placeholder("Find command")
            .show_disabled(true)
            .on_close(ctx.link().callback(|_| Msg::ClosePalette))
            .into()
    } else {
        Element::empty()
    }
}
```

The palette and [command buttons](input.md#button) share
[shortcut labels](../keybindings.md#layered-dispatch-rust-api). The palette refreshes
registry entries on render and checks the live id before executing. A successful
activation emits `on_close` after the handler runs. Clear the app's open flag
there. See [matching config](#matching-config) for the mode differences. For
app-supplied results and query callbacks use [SearchPalette](#searchpalette).

---

## SearchPalette

A fuzzy search widget that composes an `Input` and `List` into a filterable, keyboard-navigable search panel. See [Matching config](#matching-config) for `Fuzzy` (default), `Hybrid` and `External` strategies.

SearchPalette is **not** an overlay by itself - wrap it in `Modal` for the classic command-palette experience, or embed it inline in a `Frame`, sidebar, or any other container.

| Prop | Type | Description |
|------|------|-------------|
| `tab_stop` | `bool` | Include internal focus targets in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Internal focus target gained / lost focus |

### Search entries

Items can be provided flat via `.items()` or grouped via `.entries()` using `SearchEntry::item(...)`, `SearchEntry::header(...)`, and `SearchEntry::spacer()`.

Headers and spacers are **display-only** rows (not searchable/selectable). Group rendering rules:

- With an empty query, all item rows are shown and headers/spacers render in entry order.
- With a non-empty query, groups are hidden by default. Matched rows are ranked by
  score unless `preserve_item_order(true)` is set. Rows carrying `SearchItem::priority` lead
  that list in local search modes. Set `preserve_groups(true)` to retain matching groups in definition order.

Item text is typically built from `SearchItem::new(label, value)` and optional
`.description("...")`. By default, description renders inline as
`label - description` and uses `description_style`.

Per-item builders:

| Builder | Type | Default / behaviour |
|---------|------|---------------------|
| `label_style` | `Style` | No override; patches the palette label style |
| `right_style` | `Style` | Patches right-hand metadata styling |
| `focused_right_style` | `Style` | Replaces the per-item right style on the focused row |
| `disabled` | `bool` | `false`; muted and selectable, activation blocked |

When migrating code that constructs `SearchItem` with a struct literal, prefer
`SearchItem::new(label, value)` and its builders. Otherwise add `label_style: None`,
`right_style: None`, `focused_right_style: None` and `disabled: false` to the literal. Exhaustive matches on
`SearchMatchMode` must handle the new `External` variant.

Labels split on `\n` in the default renderer, including empty and trailing lines.
Descriptions and right-hand metadata attach to the first label line; above/below
placement surrounds the complete label block. Match indices still refer to the
original label, including newline characters.

Use `SearchItem::label_style(Style)` and `SearchItem::right_style(Style)` to patch
the palette's label and right-hand text styles per item. These keep the default
layout, truncation, and match highlights. Explicit per-item foreground colours
survive selection, while List supplies the selection background. Match styles
patch over item styles. Active label styles apply before the per-item style;
focused/active description overrides apply before the per-item right style.
`SearchItem::focused_right_style(Style)` replaces the right style on the focused
row only, for example to give a colored status footer the highlighted row's
secondary color.

`SearchItem::disabled(true)` and `SearchEntry::disabled(true)` mute the row using
the theme's muted style with dim text, including custom-rendered text, status and
gutter content, and label/description spinners with their labels. Explicit slot
colours are muted even while the row is selected. Disabled
rows remain selectable for inspection and emit `on_highlight` and `on_select`,
but never emit `on_activate` through the keyboard or mouse. Navigation and
result counts include them. CommandPalette uses this behaviour for
`show_disabled(true)`.

For async or server-backed filtering, use `.match_mode(SearchMatchMode::External)`
and `.on_query_change(...)` to start the caller's search. Replace `.items(...)`
or `.entries(...)` when results arrive. The palette retains its input and
navigation and preserves the selected item across result updates using
`item_key`, or value equality when no key is supplied. Screen readers follow items the same
way: they announce another selected item, not a new label on the same one. External mode displays
all supplied items in source order, regardless of query, priority,
`preserve_item_order`, or `sync_match_limit`, and does not run a background matcher.
Scores are zero and match highlights are empty. Group chrome follows the usual
`preserve_groups` rule; set it to `true` to retain headers with a non-empty query.
The caller must discard stale server responses.

```rust
use std::sync::Arc;
use tui_lipan::SearchMatchMode;

fn remote(results: Vec<SearchItem<u64>>, start_search: Callback<Arc<str>>) -> SearchPalette<u64> {
    SearchPalette::new()
        .items(results)
        .match_mode(SearchMatchMode::External)
        .on_query_change(start_search)
}
```

You can also add hidden aliases with `SearchItem::alias(...)` or
`SearchItem::aliases(...)`. Aliases are searched and scored like the label,
but they are never rendered, which makes them useful for abbreviations,
legacy names, or alternate command titles.

You can also mark rows active with `.active(true)` on `SearchItem` or `SearchEntry::item(...)`.

`.priority(n)` on `SearchItem` or `SearchEntry::item(...)` pins a subset of rows
ahead of the rest: higher values lead, and rows sharing a priority keep the order
matching produced. It is how a "favorites first" list keeps favorites at the top
of otherwise score-ranked results without hard-coding an order for everything
else. Priority applies to the flat result list — both the unfiltered list and
search results — and is ignored under `preserve_groups(true)`, where the result
order is the visual order navigation walks.

### Core props

| Prop | Type | Description |
|------|------|-------------|
| `items` | `impl IntoIterator<Item = SearchItem<T>>` / `items_arc` | Flat searchable items (clears entries; prefer `items_arc` when sharing) |
| `entries` | `impl IntoIterator<Item = SearchEntry<T>>` / `entries_arc` | Grouped entries via item/header/spacer rows (prefer `entries_arc` when sharing) |
| `sync_match_limit` | `usize` | Max item count that still matches synchronously (default: `100`) |
| `sync_selection` | `bool` | Keep `on_select` synced with the selected source item; reranking that item alone does not emit again. Prefer `on_highlight` for previews that also need to clear on empty results |
| `preserve_item_order` | `bool` | Keep matched rows in source order instead of fuzzy-score order; applies to synchronous and asynchronous results |
| `initial_query` | `impl Into<Arc<str>>` | Pre-populate search field |
| `reset_key` | `Option<Arc<str>>` | Changing the value returns the search field to `initial_query` with an empty undo history and the highlight to `initial_selected_item_index` while the palette stays mounted, so focus and the state of `results_header` survive. Use it when one palette presents several pages, such as category tabs |
| `initial_selected_item_index` | `Option<usize>` | Seed selection from this `items` index (else first row); changing the prop reseeds, while an unchanged value does not override navigation during refresh/reranking |
| `activate_on_click` | `bool` | Activate an enabled result with one left click. Defaults to `false` so one click selects the row for preview. |
| `navigation_wrap` | `bool` | Wrap Up/Down at the first and last result (default: `true`). Forwards to the inner `List` and uses `List::step_index` for input-focused navigation |
| `placeholder` | `impl Into<Arc<str>>` | Input placeholder (default: `"Search..."`) |
| `width` | `Length` | Requested palette width (default: `Flex(1)`) |
| `height` | `Length` | Requested palette height (default: `Flex(1)`) |
| `max_width` | `Length` | Maximum palette width constraint |
| `max_height` | `Length` | Maximum palette height constraint |

### Callbacks

| Prop | Type | Description |
|------|------|-------------|
| `on_query_change` | `Callback<Arc<str>>` | Fired when the query text changes |
| `on_highlight` | `Callback<Option<SearchEvent<T>>>` | Fired when the highlighted result changes, or with `None` when nothing is highlighted. Use this for previews |
| `on_select` | `Callback<SearchEvent<T>>` | Fired when selection moves; with `sync_selection(true)` also fires for initial/result-driven source-item changes (hits only) |
| `on_activate` | `Callback<SearchEvent<T>>` | Fired on Enter, double-click, or a single click with `activate_on_click(true)` |
| `on_context_menu` | `Callback<(SearchEvent<T>, MouseEvent)>` | Right-button press on an enabled result without changing selection or focus |

Use `on_highlight` to drive a live preview. It reports the highlighted result at
mount (including an initial `None` when items are empty, nothing matches, or
`auto_select(false)` leaves nothing chosen), on keyboard and mouse moves, query
changes, `reset_key`, item replacement, controlled and uncontrolled queries, and
async results. It fires once per change of highlighted item identity (`item_key`
when set, else value/index identity): reranking the same item does not re-fire,
and a pending async search keeps the current highlight without emitting a
transient `None`. Both `on_highlight` and `on_select` may be set together.

### Input forwarding

| Prop | Type | Description |
|------|------|-------------|
| `input_prefix` | `impl Into<Arc<str>>` | Prefix before query text (default: `" "`) |
| `input_suffix` | `impl Into<Arc<str>>` | Suffix after query text (default: `"{matches}/{total}"`) |
| `input_border` | `bool` | Show input border |
| `input_divider` | `bool` | Reserve a divider row below the input (uncontrolled mode, default: `true`) |
| `input_accessory` | `impl Into<Element>` | Content beside the built-in input. Hidden in controlled mode. |
| `auto_select` | `bool` | Automatically highlight the first result after a reset. Defaults to true. |
| `results_header` | `impl Into<Element>` | Content between the input divider and results, such as category tabs. In controlled mode, appears above the results. Set an explicit content height for fixed-height palettes. |
| `input_divider_style` | `Style` | Divider style below input |
| `input_divider_join_frame` | `bool` | Join divider with surrounding frame border (default: `true`) |
| `input_caret_shape` | `CaretShape` | Override the active theme's input caret shape (`Block`, `Bar`, `Underline`) |
| `input_caret_color` | `Color` | Override the active theme's input caret color (OSC 12 cursor color, terminal support required) |
| `input_border_style` | `BorderStyle` | Input border style |
| `input_padding` | `impl Into<Padding>` | Input padding |
| `input_style` | `Style` | Input base style |
| `input_hover_style` | `Style` | Input hover style |
| `input_focus_style` | `Style` | Input focus style |
| `input_placeholder_style` | `Style` | Placeholder style |
| `input_focus_placeholder_style` | `Style` | Placeholder style when focused |
| `input_prefix_style` | `Style` | Prefix style |
| `input_focus_prefix_style` | `Style` | Prefix style when focused |
| `input_suffix_style` | `Style` | Suffix style |
| `input_focus_suffix_style` | `Style` | Suffix style when focused |
| `input_key_interceptor` | `KeyHandler` | Runs before text insertion; return `true` to consume the key (uncontrolled mode only) |

With physical modifier reporting enabled by the application
(`ctx.set_modifier_key_reporting(true)`), left `Alt+j` / `Alt+k` move down/up.
Right Alt, AltGr, and unknown Alt sides do not navigate. Plain letters still filter.
Disable reporting when the overlay closes; keys held before reporting starts need to be
released and pressed again to establish their side.

The palette claims its own navigation keys first - arrows, left `Alt+j` / `Alt+k`, `PageUp`/`PageDown`, `Home`/`End`, and
`Enter` to activate - so `input_key_interceptor` never sees them *while a matching row exists*.
With no matches there is nothing to navigate to or open, so those keys reach the interceptor
first: that is what lets `Enter` mean "create what was typed" or "start something new" in an empty
list. If the interceptor declines left `Alt+j` / `Alt+k`, the palette consumes them to prevent
inserting `j` / `k` into the query; other declined keys continue through normal input handling.

### List forwarding

Forwarded list state-style setters use [StyleSlot semantics](../styling.md#state-style-slots):
`list_selection_style`, `list_item_hover_style`, and `list_active_style` replace
theme roles; use matching `extend_list_*_style` / `inherit_list_*_style` methods
to extend or inherit the scoped theme roles.

| Prop | Type | Description |
|------|------|-------------|
| `list_border` | `bool` | Show list border |
| `list_border_style` | `BorderStyle` | List border style |
| `list_padding` | `impl Into<Padding>` | List padding |
| `list_style` | `Style` | List base style |
| `list_hover_style` | `Style` | List hover style |
| `list_selection_style` | `Style` | Selected item style |
| `extend_list_selection_style` / `inherit_list_selection_style` | `Style` / `()` | Extend or inherit the selection theme role instead of replacing it |
| `list_unfocused_selection_style` | `Style` | Selected item style while list is not focused; defaults to `list_selection_style` |
| `extend_list_unfocused_selection_style` / `inherit_list_unfocused_selection_style` | `Style` / `()` | Extend or inherit the unfocused selection theme role instead of replacing it |
| `list_selection_symbol` | `impl Into<Arc<str>>` | Selection indicator (default: `"> "`) |
| `list_selection_symbol_style` | `Style` | Selection indicator style |
| `list_unfocused_selection_symbol_style` | `Style` | Selection indicator style while list is not focused; defaults to `list_selection_symbol_style` |
| `list_symbol_column` | `bool` | Control whether the internal list reserves and renders its symbol/status column |
| `list_unselected_symbol` | `impl Into<Arc<str>>` | Non-selected item indent |
| `list_selection_full_width` | `bool` | Extend selection to full width |
| `list_item_hover_style` | `Style` | Individual item hover style |
| `extend_list_item_hover_style` / `inherit_list_item_hover_style` | `Style` / `()` | Extend or inherit the item hover theme role instead of replacing it |
| `list_active_style` | `Style` | Active item style |
| `extend_list_active_style` / `inherit_list_active_style` | `Style` / `()` | Extend or inherit the active item theme role instead of replacing it |
| `list_active_symbol` | `impl Into<Arc<str>>` | Active item symbol |
| `list_active_symbol_style` | `Style` | Active symbol style |
| `list_item_horizontal_padding` | `impl Into<Padding>` | Normal row padding (left/right used). Selection caps consume this inset on the selected row. |
| `list_header_horizontal_padding` | `impl Into<Padding>` | Header row padding (left/right used) |
| `list_focusable` | `bool` | Allow list keyboard focus (default: `true`) |
| `list_scrollbar` | `bool` | Show scrollbar |
| `list_scrollbar_config` | `ScrollbarConfig` | Full scrollbar configuration (variant, gap, thumb, thumb styles) |
| `empty_text` | `impl Into<Arc<str>>` | Empty state text (default: `"No matches"`) |
| `empty_text_style` | `Style` | Empty state text style |
| `empty_text_padding` | `impl Into<Padding>` | Extra inset around empty-state text, independent of row padding. Combined with `list_item_horizontal_padding`. Defaults to none |

> `list_item_horizontal_padding` and `list_header_horizontal_padding` accept `Padding`, but only `left` and `right` are applied by `List`.

> SearchPalette forwards the same `ListConfig` symbol/gutter fields as `List`:
> use `list_symbol_column(bool)` to control the status/selection symbol column,
> and configure `gutter_gap` / non-selectable gutter participation with
> `list_config(ListConfig::new().gutter_gap(n).gutter_for_non_selectable(true))`.
> Gutters reserve across participating rows; the default gap is `0`.

### Item rendering

| Prop | Type | Description |
|------|------|-------------|
| `item_style` | `Style` | Item label base style |
| `header_style` | `Style` | Group header row style for entries created with `SearchEntry::header(...)` |
| `description_style` | `Style` | Item description style |
| `description_placement` | `DescriptionPlacement` | Description placement: `Inline`, `Right`, `Above`, `Below` |
| `description_selection` | `bool` | Whether selection highlight applies to description text |
| `description_overflow` | `DescriptionOverflow` | Description overflow policy: `Truncate` or `Wrap` (`Wrap` applies to `Above`/`Below`) |
| `primary_truncate_description_first` | `bool` | Truncate right-aligned primary description before the label (default: `true`); set `false` to keep metadata visible and truncate the label first |
| `primary_description_gap` | `u16` | Blank columns between a row's label and its right-aligned description (default: `0`, a single space). With a gap, a description cut to a bare `…` is hidden |
| `primary_min_label_width` | `Length` | With `primary_truncate_description_first(false)`, the share of the row the label keeps before the description is cut further, e.g. `Length::Percent(40)`; see `ListItem::primary_min_label_width` |
| `match_style` | `Style` | Matched character style |
| `show_scores` | `bool` | Show numeric match scores |
| `score_gradient` | `ColorGradient` | Gradient for score coloring |
| `score_range` | `(u64, u64)` | Explicit score range for gradient |
| `render_item` | `SearchRenderer<T>` | Custom item renderer (`Arc<dyn Fn>`) |
| `item_status` | `SearchStatusRenderer<T>` | Add per-item content in the existing list symbol column |
| `item_gutter` | `SearchGutterRenderer<T>` | Add a per-item left gutter while keeping default row rendering |

> `description_selection(false)` has no effect with `DescriptionPlacement::Inline` and `DescriptionPlacement::Right`, because selection/hover styling applies to the whole primary row in those modes.

> `description_selection` also controls description hover styling when `list_item_hover_style` is set.

> `description_overflow(DescriptionOverflow::Wrap)` affects only `DescriptionPlacement::Above` and `DescriptionPlacement::Below`; inline and right placement keep single-row truncation behavior.

> `header_style` applies only to generated group headers. Use `list_header_horizontal_padding` for header row padding.

> `ItemDescription::right(...)` is trailing metadata: it is bounded and truncated before the primary label, so long right-side hints do not displace item labels in narrow palettes.

> Queries match `ItemDescription::right(...)` text by default. Call `.right_searchable(false)` when it only annotates the row, such as a category or shortcut footer, so typing the annotation does not list every row that carries it.

`ItemDescription::spinner(...)` animates a spinner next to a row's description,
for rows whose work is still running:

```rust
use tui_lipan::{ItemDescription, ListSymbolPosition};

SearchItem::new("Deploy", 1).description(
    ItemDescription::new()
        .left("building")
        .spinner(Spinner::new())
        .spinner_position(ListSymbolPosition::Right), // default: Left
)
```

The spinner takes its own reserved cells out of the description's width budget, so
it never shifts the fuzzy-match highlights inside the description text and never
re-truncates it as the glyph cycles. Where it lands depends on
`description_placement`:

| Placement | Spinner position |
|-----------|------------------|
| `Above` / `Below` | Beside the description text, on the description's own line |
| `Right` | Beside the right-aligned description column |
| `Inline` | At the start or end of the whole row, since label and description share one line |

Leaving `Spinner::frame` unset lets the app's spinner ticker animate it; setting a
frame explicitly keeps it static.

Use `item_status(...)` for symbol-column status indicators without replacing the
default renderer:

```rust
use std::sync::Arc;

SearchPalette::new()
    .items([SearchItem::new("Upload", true)])
    .item_status(Arc::new(|item, _highlight| {
        item.value.then(|| Spinner::new().into())
    }))
```

Use `item_gutter(...)` when a row-local leading adornment needs its own extra
column instead of the selection/status symbol column:

```rust
use std::sync::Arc;

SearchPalette::new()
    .items([SearchItem::new("Upload", true)])
    .item_gutter(Arc::new(|item, _highlight| {
        item.value.then(|| Spinner::new().into())
    }))
```

### Matching config

| Mode | Result order and fields | Options honored |
|---|---|---|
| `Fuzzy` (default) | Scored subsequences, all terms within a field | Case, normalization, typo tolerance |
| `Hybrid` | Exact, prefix, word prefix, substring, then strong fuzzy matches. Different terms may match different fields | Case. Normalization and typo tolerance are ignored |
| `External` | Every supplied item in source order. The app supplies filtered results to `SearchPalette` | Skips built-in matching, scoring, priority sorting and the sync cap |


`SearchMatchMode::Hybrid` allows separate whitespace-delimited query terms to
match different item fields. For example, `openai 5.6` can match `OpenAI` in an
item description and `5.6` in its label. Every term must match, and characters
within a single term are never combined across fields. Separators within one
field may be omitted, so `switchmodel` matches `Switch model`. Unless the
query covers the whole field, such a match ranks with substring matches, below
a match that respects word boundaries: `tabs` lists `Sidebar tabs` above
`Tab strip`.

| Prop | Type | Description |
|------|------|-------------|
| `match_mode` | `SearchMatchMode` | Matching strategy (`Fuzzy` by default, `Hybrid` or `External`) |
| `case_matching` | `CaseMatching` | Case sensitivity (default: `Smart`) |
| `normalization` | `Normalization` | Unicode normalization (default: `Smart`) |
| `typo_tolerance` | `bool` | Allow one edit per fuzzy term of 4–64 folded characters (default: `false`) |

> Fuzzy and hybrid matching use synchronous updates for lists up to `sync_match_limit`
> items and background searches for larger lists; items do not need
> `Send`/`Sync`.

Import `CaseMatching` and `Normalization` from `tui_lipan`. Apps migrating from
`nucleo_matcher::pattern` can keep their existing variant names and remove
`nucleo-matcher` from Cargo.toml if nothing else uses it.

```rust
use tui_lipan::{CaseMatching, Normalization, SearchItem, SearchPalette};

let palette = SearchPalette::new()
    .items([SearchItem::new("Café", 1)])
    .case_matching(CaseMatching::Ignore)
    .normalization(Normalization::Smart);
```

With the default fuzzy strategy, separate terms with spaces. All terms must
match within one field, in any order. Escape a space with `\ ` to include it
in a term. `CaseMatching::Smart` respects case for terms containing uppercase
letters. `Normalization::Smart` lets `cafe` find `Café` while keeping the
accent in a query like `café` significant. Set `Normalization::Never` to
disable accent folding. The matcher handles common Latin and Greek accents,
decomposed marks and case expansions such as `ß` to `ss`. It supports a subset
of Unicode normalization. Highlight indices refer to the original characters.

With `.typo_tolerance(true)`, typing `serach` can find `Search`. For each positive
fuzzy term of 4–64 folded characters, a contiguous span can match after a
substitution, adjacent swap or extra query character. Ordinary subsequences
already allow omitted letters and receive higher scores. Hybrid and external
matching ignore this option.

Native and web builds use the same [matcher](https://github.com/tui-lipan/lipan-match).
It rewards contiguous runs, whole words, initials and filename hits. Large
palettes prepare labels once and share them between searches. Extending a
fuzzy query rechecks only previous matches when that set is complete and the
edit can only narrow it. Deleting a character, changing the data or enabling
new typo matches can bring rows back. These changes trigger a full scan.

Raw scores and the order of close matches may change between versions.
Review any fixed thresholds in custom scoring callbacks when upgrading.

#### `SearchMatchMode`

- **`Fuzzy`** (default) - built-in subsequence matching. Label matches keep a
  ranking bonus over synonym-only alias hits; description text (left and
  right) adds to the score.
- **`Hybrid`** - evaluates exact, prefix, word-prefix, substring, and fuzzy
  matching together, per field, and ranks results by that priority order
  first: a real substring or prefix match always outranks a fuzzy one, no
  matter how strong the fuzzy score. Fuzzy candidates are additionally
  quality-gated on match density, span, start position, and whether the hit
  characters stay mostly within one word, so weak scattered matches (e.g.
  `layo` against "Enable pane synchronization") are rejected while tight
  abbreviations (e.g. `prd` against "production") still match.

  Fields are matched **independently** - characters never combine across the
  label, an alias, the description, and the right-hand hint to form a single
  match. Labels carry the highest weight and a match bonus so **any** label
  hit outranks a synonym-only alias hit on another row (aliases still surface
  rows the label alone would miss). The description has a lower weight, and
  the right-hand hint (`ItemDescription::right`) only matches via exact or
  substring comparison, which suits keybinding-style hints
  (`ItemDescription::right_searchable(false)` leaves it out of matching). `Hybrid` ignores
  the `normalization` prop; matching runs on raw (non-normalized) characters.

  ```rust
  use tui_lipan::SearchMatchMode;

  SearchPalette::new()
      .items([SearchItem::new("Open", 1)])
      .match_mode(SearchMatchMode::Hybrid)
  ```

### Custom renderer selection

`render_item` replaces row content. List owns the selection highlight, so a
renderer should not add its own selected-row background. For semantic colours,
set `.row_style_policy(RowStylePolicy::PreserveForeground)` on the relevant
`Span`s. List will retain their foreground colours and apply its selection
background. `RowStylePolicy::Disabled` opts out of the entire row style and can
leave holes in the selection. Prefer per-item text styles when the default
layout meets your needs.

**Standalone ranking** - `rank_search_palette_indices(&[SearchItem<T>], query)` returns each item’s index in the source slice ordered like the palette’s fuzzy results (smart case matching and normalization). Use `rank_search_palette_indices_with_score(..., |index, item, score| ...)` when another signal should boost or demote matched items before final ordering; `NaN` adjusted scores rank after finite scores. Use `rank_search_palette_indices_with_mode(..., match_mode, |index, item, score| ...)` to pick the matching strategy (for example `SearchMatchMode::Hybrid`) while still applying a score adjustment; `_with_score` is the `Fuzzy` shorthand. Use these helpers when another widget owns the query/focus but you need the same ordering for keyboard selection.

**As a modal overlay** - wrap in `Modal` and set `on_close`/size there:

```rust
// Fragment. See examples/search_palette_hub.rs.
use std::sync::Arc;
use tui_lipan::SearchEntry;

if ctx.state.show_palette {
    let palette = SearchPalette::<Arc<str>>::new()
        .entries(vec![
            SearchEntry::header("Sources"),
            SearchEntry::item("src/lib.rs", Arc::from("src/lib.rs"))
                .description("Crate root"),
            SearchEntry::header("Examples"),
            SearchEntry::item("examples/demo.rs", Arc::from("examples/demo.rs")),
        ])
        .list_scrollbar(true)
        .list_selection_full_width(true)
        .list_item_hover_style(Style::new().bg(Color::DarkGray))
        .on_activate(ctx.link().callback(Msg::Activated));

    Modal::new().title("Open File")
        .child(palette)
        .width(Length::Px(60))
        .height(Length::Px(20))
        .border_style(BorderStyle::Rounded)
        .padding(0)
        .on_close(ctx.link().callback(|_| Msg::ClosePalette))
        .into()
} else {
    Element::empty()
}
```

**Inline** - embed directly without Modal:

```rust
Frame::new()
    .title("Search")
    .border(true)
    .child(SearchPalette::new().items([SearchItem::new("Open", 1)]))
```

---

## ContextMenu

Start with structured `entries` for stable action ids and cascading submenus.
The trigger owns opening. Store the open flag in app state, set it from a
button or context-click callback and clear it in `on_close`.

```rust
// Fragment. See examples/showcase.rs.
ContextMenu::new(
    Button::new("Options").on_click(ctx.link().callback(|_| Msg::ToggleMenu))
)
    .entries([
        ContextMenuEntry::action("rename", "Rename").icon("󰲶"),
        ContextMenuEntry::submenu("copy", "Copy", [
            ContextMenuEntry::action("copy-path", "Path"),
            ContextMenuEntry::action("copy-id", "ID"),
        ]),
        ContextMenuEntry::separator(),
        ContextMenuEntry::action("delete", "Delete").destructive(true),
    ])
    .open(ctx.state.menu_open)
    .on_action(ctx.link().callback(Msg::MenuAction))
    .on_close(ctx.link().callback(|_| Msg::CloseMenu))
```

| Interaction | Structured `entries` | Flat `items` |
|---|---|---|
| Move the highlight | No action | No action |
| Activate an enabled leaf | `on_action(id)` followed by `on_close(())` | `on_select(index)` only. Close in that handler if desired |
| Escape | Close the deepest submenu first, then request root dismissal | Request dismissal through `on_close` |
| Outside click | Request dismissal through `on_close` | Request dismissal through `on_close` |

Enter and left click activate rows. Right-clicking a flat item also emits its
zero-based index. In structured menus Right opens a submenu and Left returns
to the parent. Headers, separators and disabled items never run an action.
The last call to `entries` or `items` chooses the mode.

| Prop | Type | Default | Description |
|------|------|---------|-------------|
| `animation` | `impl Into<Option<VisibilityAnimation>>` | `None` | Opt-in popup animation, forwarded to Popover |
| `scope` | `OverlayScope` | `RootPortal` | `RootPortal` (default) or `Local`. Local scope keeps the menu and its submenus clipped and flipped inside the nearest local host without capturing focus; `Esc` still dismisses while focus is inside the menu except inside a `Modal` that closes on `Esc` (which closes the modal first — use `RootPortal` there or `.dismiss_on_escape(false)` on the `Modal`), and outside-click dismissal is left to the caller via `open` |
| `trigger` | `impl IntoElement` | **Constructor** | The element that owns the menu |
| `items` | `impl IntoIterator<Item = impl Into<ListItem>>` | `[]` | Flat menu items |
| `entries` | `impl IntoIterator<Item = impl Into<ContextMenuEntry>>` | `None` | Structured menu entries with actions, submenus, separators, and headers |
| `open` | `bool` | `false` | Controlled open state |
| `on_select` | `Callback<usize>` | - | Flat item activation by Enter, click or context click |
| `on_action` | `Callback<Arc<str>>` | - | Fires with the activated leaf action `id` in structured `entries` mode |
| `on_close` | `Callback<()>` | - | Fires when menu should close |
| `anchor` | `Option<(u16, u16)>` | `None` | Absolute anchor position (content coordinates). A menu too tall for either side of it slides over it to stay whole |
| `placement` | `PopoverPlacement` | `BelowStart` | Menu placement relative to trigger |
| `offset` | `impl Into<PopoverOffset>` | `0` | Distance from trigger |
| `clamp` | `bool` | `true` | Keep within screen bounds |
| `auto_flip` | `bool` | `true` | Flip placement when out of bounds |
| `width` | `Length` | `Px(20)` (flat) / auto (entries) | Menu width |
| `min_width` | `u16` | `16` | Minimum auto-sized menu width for `entries` (builder / `ui!` only; in `rsx!`, `min_width` sets the outer `Element`'s `Length` constraint) |
| `max_width` | `u16` | `48` | Maximum auto-sized menu width for `entries` (builder / `ui!` only; in `rsx!`, `max_width` sets the outer `Element`'s `Length` constraint) |
| `height` | `Length` | `Auto` | Menu height |
| `border` | `bool` | `true` | Show border |
| `border_style` | `BorderStyle` | `Plain` | Border style |
| `padding` | `impl Into<Padding>` | default | Inner padding |
| `style` | `Style` | default | Base style |
| `selection_style` | `Style` | default | Selected item style |
| `extend_selection_style` / `inherit_selection_style` | `Style` / `()` | - | Extend or inherit the selection theme role instead of replacing it |
| `unfocused_selection_style` | `Style` | - | Selected item style while menu list is not focused; defaults to `selection_style` |
| `extend_unfocused_selection_style` / `inherit_unfocused_selection_style` | `Style` / `()` | - | Extend or inherit the unfocused selection theme role instead of replacing it |
| `item_hover_style` | `Style` | - | Hovered item style |
| `extend_item_hover_style` / `inherit_item_hover_style` | `Style` / `()` | - | Extend or inherit the hover theme role instead of replacing it |
| `selection_full_width` | `bool` | `false` (flat) / `true` (entries) | Fill full row width with selection highlight |
| `symbol_column` | `bool` | `true` (flat) / `false` (entries) | Reserve left selection-symbol column |
| `selection_symbol` | `Option<impl Into<Arc<str>>>` | `"> "` (flat) / `None` (entries) | Selection indicator |
| `selection_symbol_right` | `Option<impl Into<Arc<str>>>` | `None` | Symbol after the highlighted entry, such as a pill's right cap; shares `selection_symbol_style`. See [List](data.md) for pill caps |
| `unselected_symbol` | `Option<impl Into<Arc<str>>>` | `None` | Symbol column on other entries; `Some("")` reserves no column for them |
| `selection_symbol_style` | `Style` | - | Selection indicator style |
| `unfocused_selection_symbol_style` | `Style` | - | Selection indicator style while menu list is not focused; defaults to `selection_symbol_style` |
| `gutter_gap` | `u16` | `0` (flat) / `1` (entries) | Columns between icon/check gutter and label |
| `item_horizontal_padding` | `impl Into<Padding>` | default | Horizontal padding on normal and disabled rows |
| `header_horizontal_padding` | `impl Into<Padding>` | default | Horizontal padding on separators and headers |
| `separator_style` | `Style` | theme border | Horizontal separator rule style |
| `header_style` | `Style` | theme muted | Section header style |
| `detail_style` | `Style` | theme muted | Right-aligned detail text style |
| `active_detail_style` / `extend_active_detail_style` / `inherit_active_detail_style` / `active_detail_style_slot` | `Style` / `Style` / `()` / `StyleSlot` | inherits `detail_style` | Detail and submenu indicator style on the highlighted entry |
| `detail_gap` | `u16` | `2` | Minimum blank columns before detail or submenu chevron |
| `disabled_style` | `Style` | theme muted | Disabled entry style |
| `destructive_style` | `Style` | theme error | Destructive entry style |
| `icon_style` | `Style` | theme muted | Default icon gutter style |
| `submenu_indicator` | `impl Into<Arc<str>>` | `"›"` | Trailing submenu indicator glyph |
| `submenu_indicator_style` | `Style` | detail style | Submenu indicator style |
| `submenu_delay` | `Duration` | `0ms` | Wait before hovering a submenu row opens it (keyboard and clicks open immediately) |
| `check_symbol` | `impl Into<Arc<str>>` | `"✓"` | Checked radio/toggle glyph |
| `check_style` | `Style` | label style | Check glyph style |
| `check_placement` | [`CheckPlacement`](../enums.md#checkplacement) | `Leading` | Draw checks in the icon gutter or use `Trailing` to place them after shortcut details, in the same column as submenu arrows. Applies to every submenu level. |
| `scrollbar` | `bool` | `false` | Show scrollbar |
| `scrollbar_config` | `ScrollbarConfig` | default | Scrollbar configuration |

With trailing checkmarks, narrow menus drop shortcut details first. Checkmarks and submenu arrows
stay visible when they fit beside the full action label.
