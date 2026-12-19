# Terminal Widgets *(`terminal` or `terminal-rust`)*

This guide covers `main`, where [Native](#native-engine) is the default.
The published `0.55.0` crate defaults to Alacritty and lacks the Native
features. To try the current code from an app beside a tui-lipan checkout,
use a local dependency.

```toml
tui-lipan = { path = "../tui-lipan", features = ["terminal"] }
```

Choose the owner of the process first.

| Goal | API and example |
|------|-----------------|
| Embed a local program that should close with its pane | [ManagedTerminal](#managedterminal) owns the PTY, input routing and screen. Try [manual launch](../../examples/managed_terminal.rs) or [automatic launch](../../examples/terminal_filetree_devtools.rs). |
| Keep a session alive across views, replay a stream or route input yourself | The app owns the bytes and [TerminalScreen](#terminalscreen). Pass a live screen or snapshot to [Terminal](#terminal-low-level). Use [TerminalPty](#terminalpty) for a local process. See [copy mode](../../examples/terminal_copy_mode.rs). |
| Serve the app itself over SSH | Run the [OpenSSH forced command](../hosting.md#openssh-forced-command) on the login PTY. No embedded emulator is required. |

## ManagedTerminal

The widget starts a program in a background command, feeds its output into a
live screen and forwards input. Output wakes the runner only when needed.
Parser changes can repaint cells or graphics without rebuilding the component.
Lifecycle and resize changes still update the view.

| Prop | Type | Description |
|------|------|-------------|
| `config` | `TerminalPtyConfig` | Command, working directory and environment for the next launch |
| `engine` | `TerminalEngineKind` | Emulator for the next launch. Omit for [Native](#native-engine) |
| `on_handle` | `Callback<ManagedTerminalHandle>` | Receive launch controls once at mount |
| `scrollback` | `usize` | Scrollback buffer size in lines (default: 2000) |
| `initial_cols` | `u16` | Initial columns (default: 120) |
| `initial_rows` | `u16` | Initial rows (default: 24) |
| `auto_start` | `bool` | Start PTY on init (default: true) |
| `placeholder` | `Option<Arc<str>>` | Text shown while idle or starting |
| `forward_mouse` | `bool` | Forward mouse events to PTY (default: true) |
| `scroll_wheel` | `bool` | Mouse wheel for scrollback (default: true) |
| `scroll_wheel_multiplier` | `Option<u16>` | Scrollback rows per wheel tick, overriding the app-wide multiplier (default: `None`) |
| `link_activation_mods` | `KeyMods` | Modifiers required for link activation (default: `KeyMods::CTRL`; extras allowed) |
| `link_hover_style` | `StyleSlot` | Style for the link under a modified pointer (default: underline) |
| `on_link_activate` | `Callback<TerminalLinkEvent>` | Modified click on an OSC 8 link, a detected URL, an accepted path, or a custom link pattern |
| `on_link_hover` | `Callback<Option<TerminalLinkEvent>>` | Fires when the modifier-hovered link changes (`None` on leave) |
| `link_paths` | `TerminalPathFilter` | Treat detected file paths the filter accepts as links (default: paths are not links) |
| `link_pattern` / `link_patterns` | `(u16, HintScanner)` / `IntoIterator<Item = TerminalLinkPattern>` | Register custom plain-text link matchers reported as `TerminalLinkKind::Custom(tag)` |
| `resize_debounce` | `Duration` | PTY/screen resize coalescing window (default: 16ms; zero is immediate) |
| `style` | `Style` | Terminal content style |
| `focusable` | `bool` | Accept focus (default: true) |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `width` | `Length` | Width (default: `Flex(1)`) |
| `height` | `Length` | Height (default: `Flex(1)`) |
| `on_status` | `Callback<ManagedTerminalStatus>` | Status change callback |

```rust
use tui_lipan::prelude::*;

let terminal = ManagedTerminal::new()
    .config(TerminalPtyConfig::default().term("xterm-256color"))
    .scrollback(5000)
    .initial_size(120, 40);
```

`initial_size(cols, rows)` sizes both the initial PTY and screen. Viewport
changes take over once measured. The first resize of a burst starts a timer.
When it fires the latest size applies, even during a continuous drag. Set
`resize_debounce(Duration::ZERO)` for immediate resizing.

### Manual start and restart

Run `cargo run --example managed_terminal --features terminal-rust`. Select
**Start** with Enter or a click. **Restart** replaces the child while it is
running. Focus the pane and press Enter to let the child finish. The example
runs a copy of itself so it works without a particular shell.

In a parent component, keep the handle and latest status in separate
`Option` fields, both initially `None`. These fragments are from the
[complete example](../../examples/managed_terminal.rs).

```rust,ignore
// In view(), with Msg::Mounted(ManagedTerminalHandle) and Msg::Status(ManagedTerminalStatus)
ManagedTerminal::new()
    .auto_start(false)
    .config(self.0.clone())
    .on_handle(ctx.link().callback(Msg::Mounted))
    .on_status(ctx.link().callback(Msg::Status))
```

```rust,ignore
// In update(), store the handle once per mount and use it in a button or shortcut handler.
match message {
    Msg::Mounted(handle) => ctx.state.control = Some(handle),
    Msg::Status(status) => ctx.state.status = Some(status),
    Msg::Launch => {
        if let Some(handle) = &ctx.state.control {
            if ctx.state.status == Some(ManagedTerminalStatus::Ready) {
                handle.restart();
            } else {
                handle.start();
            }
        }
    }
    Msg::Quit => ctx.quit(),
}
```

Import `tui_lipan::ManagedTerminalHandle` alongside the prelude. The cloneable
handle is local to the UI thread. It queues requests to one mounted component.
Keep its reconciliation key stable when rearranging panes. A new mount
receives a new handle. Old handles become inert and do not keep the PTY alive.

| Current status | `start()` | `restart()` |
|----------------|-----------|-------------|
| Idle (no event), `Exited(code)` or `Error(message)` | Launch | Launch |
| `Starting` | Keep the pending launch | Keep the pending launch |
| `Ready` | Keep the current process | Close the old PTY and launch with a fresh screen and scrollback |

`auto_start` is read at mount. With `false`, the default placeholder says
“Terminal idle” and **no status is emitted**. Apps that assumed an initial
`Starting` should initialize their status to `None`. The exhaustive
`ManagedTerminalStatus` enum is unchanged.

Each launch reads the current command, engine and scrollback props. Changing
those props alone leaves a running child alone. Let changed props reach the
child before requesting a restart. The widget reports `Starting` when it
schedules a launch, then `Ready` when it can accept input. A failed spawn
goes directly from `Starting` to `Error(Arc<str>)`. Runtime I/O errors also end
the session and allow retry. A normal exit drains the output and leaves the
final screen visible for selection and scrolling. `Exited(i32)` carries the
exit code, 128 plus the signal number on Unix, or -1 if unavailable.

Replacement and unmount discard queued output, wake a blocked reader and
release the old PTY. Late events from an old child cannot overwrite the new
screen or report a stale exit. See [shutdown](#shutdown) for platform limits.

---

## Terminal (Low-Level)

The low-level terminal viewport widget. Use when you need custom PTY handling, multiple terminals, or specialized input routing.

When the child enables focus reporting with `CSI ? 1004 h`, `on_input` receives focus-in
and focus-out events as keyboard or host-window focus changes. Enabling reporting while the
terminal already holds focus sends one focus-in event, including when a live screen restores
the mode during session replay. Replacing the live screen on a focused keyed widget also sends
focus-in to the replacement child if it has reporting enabled. Recreating a callback for the
same live screen does not repeat the report. Paint-only updates also synchronize these reports.

| Prop | Type | Description |
|------|------|-------------|
| `snapshot` | `TerminalRenderSnapshot` | Current screen snapshot |
| `screen` | `TerminalScreenHandle` | Read a live app-owned screen instead of a snapshot, so output repaints rather than rebuilds ([below](#live-screens-vs-snapshots)) |
| `decorations` | `Arc<[TerminalDecoration]>` | Overlays applied on top of a live screen's snapshot |
| `show_cursor` | `bool` | Show the hardware caret |
| `cursor_shape` | `CaretShape` | Hardware caret shape |
| `cursor_blinking` | `bool` | Override blinking, including child requests on live screens |
| `cursor_override` | `Option<(u16, u16)>` | Put the caret at a viewport `(row, col)` over a live screen's own and show it even while the child hides its cursor or a selection is active, for an app-driven cursor such as copy mode; `show_cursor(false)` still hides it. `None` (default) follows the screen |
| `caret_color` | `Color` | Hardware caret color via OSC 12 (terminal support required) |
| `style` | `Style` | Container style |
| `hover_style` | `Style` | Hover style |
| `extend_hover_style` / `inherit_hover_style` | `Style` / `()` | Extend or inherit the hover theme role instead of replacing it |
| `focus_style` | `Style` | Focus chrome style |
| `extend_focus_style` / `inherit_focus_style` | `Style` / `()` | Extend or inherit the focus theme role instead of replacing it |
| `focusable` | `bool` | Accept focus |
| `tab_stop` | `bool` | Include in sequential Tab traversal (default: `true`) |
| `on_focus` / `on_blur` | `Callback<()>` | Focus gained / lost |
| `scroll_wheel` | `bool` | Mouse wheel scrollback |
| `scroll_wheel_multiplier` | `u16` | Scrollback rows per wheel tick, overriding the app-wide multiplier |
| `selection_style` | `Style` | Text selection style |
| `extend_selection_style` / `inherit_selection_style` | `Style` / `()` | Extend or inherit the text-selection theme role instead of replacing it |
| `selection` | `Option<TerminalSelection>` | Controlled selection in absolute retained-line coordinates |
| `border` | `bool` | Show border |
| `border_style` | `BorderStyle` | Border style |
| `padding` | `impl Into<Padding>` | Padding |
| `width` | `Length` | Width |
| `height` | `Length` | Height |
| `on_input` | `Callback<TerminalInputEvent>` | Key, entered text (`TerminalInputKind::Text`, see [Hosting](../hosting.md#events)), paste and focus input for the program |
| `on_paste` | `Callback<TerminalPasteEvent>` | Optional text/image/file paste handler before PTY encoding |
| `paste_shortcut_behavior` | `TerminalPasteShortcutBehavior` | Direct `Ctrl+V` routing (`Forward` by default; `Performable` pastes text and forwards rich/non-text content) |
| `on_resize` | `Callback<TerminalViewport>` | Viewport size changed; emitted synchronously during reconciliation |
| `on_scroll_to` | `Callback<usize>` | Scrollback offset changed |
| `on_mouse_forward` | `Callback<Vec<u8>>` | Mouse event bytes for PTY |
| `on_mouse_forward_event` | `Callback<ForwardedMouseEvent>` | Structured mouse report with terminal-local coordinates, modes, and encoded bytes |
| `mouse_input_target` | `impl Into<Key>` | Stable child identity for an active right-button gesture on `Terminal` |
| `link_activation_mods` | `KeyMods` | Modifiers required for link activation (default: `KeyMods::CTRL`; extras allowed) |
| `link_hover_style` | `StyleSlot` | Style for the link under a modified pointer (default: underline) |
| `on_link_activate` | `Callback<TerminalLinkEvent>` | Modified click on an OSC 8 link, a detected URL, an accepted path, or a custom link pattern |
| `on_link_hover` | `Callback<Option<TerminalLinkEvent>>` | Fires when the modifier-hovered link changes (`None` on leave) |
| `link_paths` | `TerminalPathFilter` | Treat detected file paths the filter accepts as links (default: paths are not links) |
| `link_pattern` / `link_patterns` | `(u16, HintScanner)` / `IntoIterator<Item = TerminalLinkPattern>` | Register custom plain-text link matchers reported as `TerminalLinkKind::Custom(tag)` |
| `on_selection` | `Callback<TerminalSelectionEvent>` | Selection and extracted text changed |
| `on_context_menu` | `Callback<MouseEvent>` | Handles a right-button press inside the content area and owns the whole gesture |
| `context_menu_policy` | `TerminalContextMenuPolicy` | Right-button routing on `Terminal` and `ManagedTerminal`. Defaults to `MenuFirst` |
| `on_key` | `KeyHandler` | Low-level key handler |
| `encode_keys` | `bool` | Encode keyboard input for `on_input` (default `true`). Disable it when `on_key` forwards keys itself. |

Use `ApplicationFirst` to give a mouse-tracking child priority over terminal and ancestor menu
handlers. The framework checks the current mode on button press. An explicit modifier override
opens the terminal's menu even over a tracking child. Shift keeps the press local unless it matches
the configured menu override. Other modifiers captured by an ancestor `MouseRegion` remain available
for gestures such as pane resize.

```rust,ignore
Terminal::new()
    .screen(screen)
    .on_mouse_forward_event(ctx.link().callback(Msg::ForwardToPty))
    .context_menu_policy(TerminalContextMenuPolicy::ApplicationFirst {
        override_mods: Some(KeyMods::CTRL),
        open_when_untracked: true,
    })
    .on_context_menu(ctx.link().callback(Msg::OpenPaneMenu))
```

Set `open_when_untracked` to `false` for a modifier-only menu that leaves unhandled right-clicks
available for local drag and clipboard behavior. A right-button gesture sent to the PTY stays
with its original terminal. Reports are clamped to that terminal's content when the pointer moves
outside it. With pixel-precise host input, each axis keeps its sub-cell offset until it crosses
an edge. Cell-precise host input stays cell-precise.
The framework drops a follow-up report if the target changes or its tracking mode cannot report
that event.

By default, a live terminal's screen handle identifies its input target. For a snapshot-only
terminal, tui-lipan compares the registered callback by identity. Cloning the same callback
keeps the gesture active across renders. If each render creates a fresh callback for the same
child, use `mouse_input_target(child_id)`. Change the ID when the widget starts forwarding
to a different child.

Calling `selection(...)` makes the selection controlled. Mouse clicks and drags
still emit `on_selection`, but they do not transiently overwrite the rendered
selection while the parent remains authoritative. A drag over a controlled
selection grows from the cell where the button went down, whatever the parent
rendered. Copy-on-select runs on release only when the drag or a double- or
triple-click selected something. It copies and flashes that selection rather
than the rendered one, and leaves the parent's selection in place even when
copy feedback clears selections, so a click that only moves a highlight copies
nothing. `TerminalSelectionEvent::pointer` holds the cell under the pointer for
a press or drag, and is `None` when the selection changed without the pointer,
such as a key clearing it.

Use `scrollbar_config` to configure layout variant, gap, and thumb for the vertical scrollbar.

`Terminal::on_resize` runs synchronously when reconciliation observes a changed viewport, before
the frame is drawn. The native runner may coalesce consecutive host resize events before the next
reconciliation, so the callback is not a one-for-one notification of every host event; it reports
the viewport that is actually reconciled.

### Live screens vs snapshots

`Terminal::snapshot` puts the screen's contents *in the element tree*, so every chunk of PTY output
produces a different element and the app must answer it with `Update::full()` — re-running `view()`
and layout for the whole window on each chunk. In an app hosting several terminals, one pane
streaming makes every other pane pay for it.

`Terminal::screen` avoids that by handing the widget the screen itself:

```rust
use tui_lipan::TerminalScreenHandle;

// The app owns the screen and feeds it output.
let screen: Rc<RefCell<TerminalScreen>> = self.screen.clone();

Terminal::new()
    .screen(TerminalScreenHandle::new(screen))
    // Overlays still come from the view, since they depend on app state, not on the child program.
    .decorations(search_highlights)
```

The element no longer changes when the child program draws, so output becomes a repaint:

```rust
fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
    match msg {
        Msg::PtyOutput(bytes) => {
            self.screen.borrow_mut().process_bytes(&bytes);
            Update::terminal_paint()
        }
        // Chrome outside the screen — a title from OSC 0/2, a tab's activity dot — still needs
        // `view()` to run.
        Msg::PtyTitle(title) => { self.title = title; Update::render() }
    }
}
```

`Update::terminal_paint()` claims more than `Update::paint()`: that live terminal content is the
*only* thing that looks different this frame. A frame that keeps the claim repaints only the
viewport rows the emulator reports as damaged, so a spinner rewriting one character costs one row
rather than the whole window. Return it wherever nothing but the screen moved, and `paint()`
wherever something else did — an indicator, a badge, a border colour. The claim is checked rather
than trusted: any generic paint, layout or full update anywhere in the same frame widens it back,
and cases a row repaint cannot serve (several terminals moving at once, full damage from a resize
or screen swap, a scrolled-back or bordered terminal, images, overlays, an inline surface) fall
back to an ordinary paint on their own.

The runtime pulls each live screen's current snapshot immediately before every draw, and skips
screens that have not moved. `snapshot` still wins when both are set, so a caller that needs to hand
over a doctored snapshot can; use `decorations` to overlay a live screen instead.

Cursor visibility is the intersection of both sides: the child program's request from the screen,
ANDed with `show_cursor`. A pane that has exited, or is wearing hint labels, sets `show_cursor(false)`
and shows no caret regardless of what the child asked for.

### Link activation

Install `on_link_activate` to opt into terminal-style Ctrl-click links:

```rust
use tui_lipan::TerminalScreenHandle;

Terminal::new()
    .screen(TerminalScreenHandle::new(screen))
    .on_link_activate(ctx.link().callback(Msg::OpenLink))
```

The default activation chord is Ctrl+left-click. `link_activation_mods(...)` changes the required
modifiers; extra held modifiers are allowed. The callback receives a `TerminalLinkEvent` with the
link target, its `TerminalLinkKind` (`Hyperlink`, `Url`, `Path`, or `Custom(u16)`), and the visible
viewport row/column.

Moving the pointer over an activatable link with those modifiers held applies `link_hover_style`
to the complete link; the default underlines it. The `link_hover_style`,
`extend_link_hover_style`, and `inherit_link_hover_style` builders customize that feedback. Install
`on_link_hover` to observe hover transitions: it fires with `Some(event)` when the hovered link
changes and `None` when the pointer leaves all links, releases the modifiers, leaves the surface,
or the hovered link disappears; moving within the same link does not re-fire it. Modifier state
also refreshes hover when modifier keys are pressed or released over a stationary pointer.

Explicit OSC 8 destinations win, including labels whose visible text is not a URL. Otherwise the
widget uses the built-in URL hint scanner, which recognizes allowed-scheme `http`, `https`, and
`mailto` text and rejoins soft-wrapped rows before matching. The framework reports the destination;
the application decides whether and how to open it. `tui_lipan::utils::open_url` is the
scheme-restricted system-opener helper.

Register application-specific plain-text links with `link_pattern(tag, scanner)` or
`link_patterns(...)`, using the same `HintScanner` shape (`Fn(&str, &mut Vec<Range<usize>>)`) as
`HintScan::custom`. Patterns run on the visible logical line under the pointer, rejoined across
soft wraps, and report `TerminalLinkKind::Custom(tag)` with the matched text in `uri`:

```rust
const TICKET_TAG: u16 = 1;

Terminal::new()
    .screen(TerminalScreenHandle::new(screen))
    .link_pattern(TICKET_TAG, scan_ticket_ids)
    .on_link_hover(ctx.link().callback(Msg::HoverLink))
    .on_link_activate(ctx.link().callback(Msg::OpenLink))
```

File paths are not links unless you install `link_paths`. The widget then also runs the path hint
scanner, which accepts `./`, `../`, `~/`, rooted, drive-letter, and bare relative paths with a file
extension, plus bare file names such as `README.md`, each with an optional `:line` or
`:line:column` suffix. A detected path is a link only when your `TerminalPathFilter` accepts it:

```rust
use tui_lipan::{TerminalPathFilter, TerminalScreenHandle};

let cwd = self.cwd.clone();
Terminal::new()
    .screen(TerminalScreenHandle::new(screen))
    .on_link_activate(ctx.link().callback(Msg::OpenLink))
    .link_paths(TerminalPathFilter::new(move |text| {
        cwd.join(tui_lipan::utils::hints::PathPosition::parse(text).path).exists()
    }))
```

The filter receives the path exactly as shown, suffix included;
`tui_lipan::utils::hints::PathPosition::parse` splits off the line and column. Only the application knows what a
relative path is relative to and whether it exists, so checking it there keeps text that merely
looks like a path, such as `docs/gone.md` in prose, from lighting up. The filter runs on pointer
movement while the activation modifiers are held, on the UI thread, so keep it fast and cache
anything slow. An activated path arrives with `TerminalLinkKind::Path` and the same text in `uri`.

A link press is resolved before terminal selection and PTY mouse forwarding. When its release lands
on the same destination without crossing the drag threshold, the callback fires and neither half of
the gesture reaches a mouse-tracking child. A drag cancels activation and remains consumed. A click
without the required modifiers, or with no link under it, keeps the existing selection/forwarding
behavior. An ancestor `MouseRegion::capture_requires_mods(...)` still takes precedence.

---

## Terminal key routing policy

Configure how keys are ordered when a terminal pane has focus:

```rust
use tui_lipan::TerminalKeyPolicy;

App::new()
    .terminal_key_policy(TerminalKeyPolicy::AppCommandsThenTerminal)
    .mount(MyMuxApp)
    .run()
```

| Policy | Typical use | Order (summary) |
|--------|-------------|-----------------|
| `FrameworkFirst` **(default)** | Simple apps, backward-compatible behavior | Framework shortcuts → terminal clipboard preflight → terminal `on_key` / `on_input` → bubble |
| `AppCommandsThenTerminal` | Multiplexer / terminal-host apps | Terminal performable copy/paste preflight → app command chords/shortcuts → terminal forwarding → bubble → framework fallback |
| `TerminalFirst` | PTY-first apps that still want optional app shortcuts | Terminal preflight → terminal forwarding → app commands (if terminal did not consume) → bubble → framework fallback |
| `TerminalOnly` | Full passthrough; no app command or framework fallback while terminal is focused | Terminal preflight → terminal forwarding only |

**Performable preflight** runs before app commands under mux-style policies so terminal copy/paste is never stolen:

- `Ctrl+C` with a non-empty selection in the focused terminal copies to the clipboard instead of running an app shortcut on the same key. A selection in some other widget or terminal is ignored: the preflight declines, and the key continues through the policy, to an app command bound to it and otherwise to the terminal's child.
- `Ctrl+Shift+C` / `Ctrl+Shift+V` paste paths run when the terminal can accept input.
- A terminal using `TerminalPasteShortcutBehavior::Performable` consumes direct `Ctrl+V` when the
  clipboard contains plain text, but forwards the key to the child for files, images, and unknown
  non-text formats. This lets terminal hosts keep a text-paste shortcut without blocking a nested
  clipboard-aware TUI from reading richer formats itself.

Register mux lifecycle shortcuts with executable command bindings (`CommandEntry::shortcut(...)`) rather than framework keymap entries. Pair `AppCommandsThenTerminal` with `KeyDispatchPolicy::AppCommandsFirst` when app shortcuts should win over non-terminal widgets too.

See [`focus.md`](../focus.md) for non-terminal dispatch order and [`keybindings.md`](../keybindings.md) for Rust/file keymap precedence.

---

## Key encoding

If you route keys to programs yourself, keep one `TerminalKeyEncoder` per program to track which keys it received before forwarding repeats or releases.

Once a key is routed to the terminal, `key_event_to_bytes(key, modes)` turns it into the bytes
written to the child's stdin, in the encoding the child asked for: the [Kitty keyboard protocol],
xterm's `modifyOtherKeys`, or the legacy encoding. `modes` is a `TerminalKeyModes`; see
[Input modes](#input-modes). A key's text, when the host reports one, is what a child gets for a
key that types, so composed, dead-key and AltGr characters arrive as typed. Releases, repeats as
repeats and modifiers on their own reach a child only under the Kitty flags that ask for them.

The encoder matches Ghostty's for the same keys, layouts and modes (a test compares the two), except
where noted below.

### Legacy encoding

Cursor, navigation and function keys carry modifiers as xterm's parameter
`1 + shift + 2·alt + 4·ctrl`, so `Shift` is `2`, `Alt` is `3`, `Ctrl` is `5`.

| Key | Unmodified | Modified |
|-----|-----------|----------|
| `Up` / `Down` / `Right` / `Left` | `CSI A` … `D` (`SS3` under DECCKM) | `CSI 1;<mod>A` … `D` |
| `Home` / `End` | `CSI H` / `CSI F` | `CSI 1;<mod>H` / `CSI 1;<mod>F` |
| `Insert` / `Delete` / `PageUp` / `PageDown` | `CSI 2~` / `3~` / `5~` / `6~` | `CSI 2;<mod>~` … |
| `F1`–`F4` | `SS3 P` … `SS3 S` | `CSI 1;<mod>P`, `Q`, `CSI 13;<mod>~`, `CSI 1;<mod>S` |
| `F5`–`F20` | `CSI 15~` … `CSI 34~` | `CSI 15;<mod>~` … |
| `Enter` / `Tab` / `Esc` | `CR` / `HT` / `ESC` | unchanged |

`Ctrl+<letter>` sends its C0 control code (`Ctrl+A` is `0x01`), on any layout: a key that types no
Latin letter takes the code of the key a US layout has in its place, so `Ctrl+C` interrupts on a
Russian layout too. `Ctrl` also maps `Space @ [ \ ] ^ _ / ?` and xterm's digit aliases `2`–`8`.
`Alt` with a character sends `ESC` before it. Keypad keys type what they type whatever `Ctrl` and
`Alt` are.

Deliberate exceptions, where Ghostty differs:

- A `Ctrl` chord with no control code (`Ctrl+1`, `Ctrl+;`) sends nothing and bubbles to the app.
  `Ctrl+Shift+C` sends `0x03` like `Ctrl+C`; the `Terminal` widget's clipboard preflight consumes it
  first, and direct callers must do the same.
- `Ctrl+Backspace` sends `ESC DEL`, readline's `backward-kill-word`.
- `Shift+Insert`, `Shift+PageUp` and `Shift+PageDown` keep their unmodified bytes, so the child still
  pastes and pages.
- `Ctrl`/`Shift` with `Enter`, `Tab` or `Esc` keep the legacy bytes every program reads.
- `Super`, `Hyper` and `Meta` chords send nothing and bubble to the app.

Under `modifyOtherKeys` (`CSI > 4 ; <level> m`), level 1 sends chords the legacy encoding loses
(`Ctrl+1`, `Ctrl+Shift+A`, `Ctrl+Enter`) as `CSI 27;<mod>;<codepoint>~`; level 2 sends every key that
types with `Ctrl` or `Alt` that way, as xterm does.

### Kitty keyboard protocol

A child turns on the [Kitty keyboard protocol] by pushing flags with `CSI > <flags> u`; tui-lipan's
own backend pushes `disambiguate | report event types`, so a tui-lipan app in a `Terminal` widget
negotiates it automatically. Every flag is honoured:

| Flag | What the child gets |
|------|--------------------|
| `disambiguate_escape_codes` | Keys with no unambiguous legacy form as `CSI <code>;<mod>u` (`Ctrl+1` is `CSI 49;5u`, `Esc` is `CSI 27u`). Text with at most Shift stays text; `Enter`, `Tab` and `Backspace` keep their bytes. |
| `report_event_types` | Repeats (`:2`) and releases (`:3`), as in `CSI 97;1:3u` |
| `report_alternate_keys` | The shifted key and the US-layout key: `CSI 97:65;2u`, `CSI 1092::97u` |
| `report_all_keys_as_escape_codes` | Every key, text, modifiers and lock keys included (`CSI 57441;2u` for left Shift) |
| `report_associated_text` | The typed text as code points: `CSI 97;2;65u` |

The code is the key without Shift (`Shift+A` is `97` with Shift in the modifiers); lock states add
`64` (Caps Lock) and `128` (Num Lock). Keypad keys report the protocol's `KP_*` codes. Differences
from Ghostty: a press's event type is omitted after letter keys too (`CSI A`, as Kitty sends it), a
release reports the same alternate keys as its press, and the context-menu key is `CSI 57363u`.

[Kitty keyboard protocol]: https://sw.kovidgoyal.net/kitty/keyboard-protocol/

### Input modes

`TerminalKeyModes` carries the modes that change what a key press or a paste must produce. `TerminalRenderSnapshot` publishes it, `Terminal::snapshot` picks it up automatically, and `TerminalScreen::key_modes()` exposes it for manual wiring.

| Field | Mode | Effect |
|-------|------|--------|
| `app_cursor` | DECCKM (`CSI ? 1 h`) | Unmodified cursor keys are introduced by `SS3` (`ESC O A`) instead of `CSI`. |
| `app_keypad` | DECKPAM (`ESC =`) | With Num Lock off, the keypad's `Enter` and operators send `SS3` sequences. |
| `bracketed_paste` | `CSI ? 2004 h` | `encode_paste` wraps pasted text in `CSI 200~` / `CSI 201~`. |
| `kitty_keyboard` | `CSI > <flags> u` | The negotiated [Kitty keyboard protocol](#kitty-keyboard-protocol) flags. |
| `modify_other_keys` | `CSI > 4 ; <level> m` | xterm's `modifyOtherKeys` level (`ModifyOtherKeys`). |

The screen reads these modes from the program's output as it parses it, so `RIS` (`ESC c`) and resets clear them. An `ESC` inside an OSC string ends that string, as it does for the screen itself.

```rust
// Manual wiring: take the modes from the screen, hand them to the encoder.
Msg::Key(key) => {
    let modes = ctx.state.screen.key_modes();
    ctx.state.pty.send_key(key, modes).ok();
    Update::none()
}
```

---

## TerminalPty

`ManagedTerminal` uses `TerminalPty` to launch a process and stream its output.
[lipan-pty](https://github.com/tui-lipan/lipan-pty) provides Unix terminal
pairs and Windows ConPTY sessions through the same configuration and events.
On Windows a session owns a job object, so stopping the pane also stops
the processes it launched. Unix sessions request a hangup on close.

```rust
use tui_lipan::prelude::*;

let config = TerminalPtyConfig::new("/bin/zsh")
    .cwd("/home/user")
    .term("xterm-256color");
```

### The child environment

The child inherits this process's environment, then `TerminalPtyConfig` adjusts
it: removals first, then explicit values, so a variable you both remove and set
keeps the value you set.

`TERM` and `COLORTERM` are set for you, because this widget - not whatever
launched the host - is the terminal the child talks to. For the same reason the
multiplexer markers `TMUX`, `TMUX_PANE`, `STY`, and `WINDOW` are **removed by
default**. A host started inside tmux would otherwise hand every pane child a
`$TMUX` that describes a multiplexer the child is no longer talking to, and the
child would act on it: wrapping its `OSC 52` clipboard writes in tmux's DCS
passthrough, which this widget's parser does not unwrap, and suppressing
inline-image protocols that it assumes tmux will eat.

```rust
let config = TerminalPtyConfig::new("/bin/zsh")
    .env_remove("SECRET_TOKEN")        // drop one more inherited variable
    .inherit_multiplexer_env(true);    // opt out: let the outer multiplexer handle it
```

Pass `inherit_multiplexer_env(true)` only when the host genuinely wants the
enclosing multiplexer to own clipboard and image passthrough for its children.

### Flow control

A new PTY honours XON/XOFF flow control: `Ctrl+S` pauses everything the child
writes until `Ctrl+Q` resumes it. With the legacy key encoding, `Ctrl+Shift+S`
sends the same byte. To a user, a paused pane looks frozen. A host that embeds
interactive shells can turn flow control off:

```rust
let config = TerminalPtyConfig::new("/bin/bash").flow_control(false);
```

The child then receives `Ctrl+S` as an ordinary key, which readline uses for
forward history search. A child can turn flow control back on with `stty ixon`.
The setting has no effect on Windows.

```rust

// Spawn the PTY with an event callback
let pty = TerminalPty::spawn(config, move |event| {
    match event {
        TerminalPtyEvent::Output(bytes) => link.send(Msg::Output(bytes)),
        TerminalPtyEvent::Exited(code) => link.send(Msg::Exited(code)),
        TerminalPtyEvent::Error(msg) => link.send(Msg::Error(msg)),
    }
})?;

// Send input to the PTY
pty.write(b"ls -la\r")?;

// Read the spawned child pid when available
let pid = pty.pid();

// Resize the PTY
pty.resize(cols, rows)?;
```

**Event ordering**: `Exited` is delivered *after* every `Output` the child produced, so it is safe
to treat it as "this PTY is finished" and drop the handle — nothing the command wrote is still in
flight. An explicit `kill()` is the exception: it stops the reader deliberately, so output in the
buffer at that moment is discarded and the exit is reported as soon as the child is reaped.

**PTY env defaults**: `TERM=xterm-256color`, `COLORTERM=truecolor` (overridable via `.env(...)`).

`TerminalPty::pid()` returns the OS process id reported by the platform at spawn time, or `None` when unavailable.

`TerminalPty::foreground_process_group_id()` (Unix-only) returns the PTY's foreground process-group
id (`tcgetpgrp(3)`) without exposing the underlying master file descriptor - a building block for a
native foreground-process fallback when no shell integration/OSC 133 metadata is available.

### Shutdown

`TerminalPty` clones share a child. Dropping the last handle requests
shutdown. To stop explicitly while other clones exist, call `pty.kill()?`.
Unix requests a hangup, which a program may ignore. Windows terminates the
session job. Shutdown is asynchronous. Observe `Exited` if you need to know
when the child was reaped. For graceful completion, use the program's normal
quit protocol and drain through `Exited` before dropping the handle.

If a bounded channel holds the reader in a blocking send, **drop its
receiver first** or otherwise wake the callback. Killing a PTY cannot
interrupt app code already running inside a callback. For example, in
an app-owned session that intentionally discards pending output on close:

```rust,no_run
use tui_lipan::{TerminalPty, TerminalPtyConfig, TerminalPtyEvent};

fn session() -> Result<(), Box<dyn std::error::Error>> {
    let (tx, rx) = std::sync::mpsc::sync_channel(4);
    let pty = TerminalPty::spawn(TerminalPtyConfig::default(), move |event| {
        if let TerminalPtyEvent::Output(bytes) = event {
            let _ = tx.send(bytes);
        }
    })?;
    // The app consumes rx while mounted. On close, unblock any pending send.
    drop(rx);
    pty.kill()?;
    Ok(())
}
```

`ManagedTerminal` handles this ordering internally. A replacement can start
before the OS finishes reaping the previous child. Use an app-owned PTY if
two programs must never overlap while holding an exclusive resource.

### Unix PTY handoff

On Unix, advanced terminal-host apps that move a live PTY between processes can call `TerminalPty::handoff()` before transferring the master fd over their own IPC channel:

```rust
#[cfg(unix)]
let handoff = pty.handoff()?;
```

`TerminalPtyHandoff` contains the raw master fd and optional child pid. The token keeps the original PTY master alive until it is dropped; pass or duplicate the fd before dropping it. After handoff, the original `TerminalPty` stops forwarding output, rejects writes/resizes, and will not kill the child on drop. The receiving process is responsible for reading, writing, resizing, and terminating the adopted PTY.

`handoff()` waits for the local reader thread to stop before returning, so the receiving process can start reading without racing the old owner. Calling `kill()` after handoff is a no-op because ownership has moved to the receiver.

This is intentionally a low-level Unix-only escape hatch for multiplexers and session managers. Ordinary apps should keep using `ManagedTerminal` or `TerminalPty::spawn`.

---

## TerminalScreen

A VT100/VT220 screen emulator with scrollback. `TerminalScreen::new` and
`ManagedTerminal` use the [Native Rust engine](#native-engine). You can also
[select Alacritty explicitly](#migrating-from-alacritty) or enable the
[Ghostty engine](#ghostty-engine).

Native keeps live rows editable and stores scrollback as compact text
and style runs. Reads expand the requested rows on demand. A resize
that reflows history can temporarily use memory proportional to the
entire grid.

```rust
use tui_lipan::TerminalColorPalette;

// Create a screen with given dimensions and scrollback
let mut screen = TerminalScreen::new(rows, cols, scrollback_lines);
// Embedding terminals and multiplexers should identify themselves, not the outer terminal.
screen.set_terminal_identity("my-mux 1.4.0");

// Process PTY output
screen.process_bytes(&bytes);

// Drain terminal responses (e.g., device queries from TUI apps like fzf)
for response in screen.drain_responses() {
    pty.write(&response)?;
}

// Apply decoded OSC 52 stores according to the host application's clipboard policy.
for event in screen.drain_clipboard_events() {
    clipboard.store(event.target, &event.text)?;
}

// Get a render snapshot for the Terminal widget
let snapshot = screen.render_snapshot();

// Optional: resolve default/ANSI colors through an app-owned palette
screen.set_palette(TerminalColorPalette::new(fg, bg, ansi_16));

// Or preserve the host terminal's exact ANSI palette while choosing the pane background
let host = query_host_colors();
if let Some(colors) = host {
    screen.set_palette(TerminalColorPalette::from_host_colors(colors, pane_bg));
}

// Or derive semantic ANSI slots from a theme. Themes created with
// Theme::from_host_colors preserve the probed host ANSI slots automatically.
screen.set_palette(TerminalColorPalette::from_theme(&theme, pane_bg));

// Scrollback control
screen.set_scrollback(offset);    // 0 = live view, >0 = history
screen.scrollback_offset()        // Current offset
screen.total_scrollback_rows()    // Total scrollback rows available
screen.resize(new_rows, new_cols) // Resize the terminal

// Serialize the full state so a fresh same-sized screen can reproduce it
let replay = screen.export_replay_bytes();

// Or stream it to any std::io::Write sink without retaining the complete replay
screen.write_replay_bytes(&mut destination)?;

// For Native screens with large scrollback, see "Viewport-first replay and binary history
// snapshots" below for `write_viewport_replay_bytes`, `write_history_snapshot`, and
// `TerminalHistorySnapshot`.
```

Call `screen.set_prompt_redraw_on_resize(false)` when the child does not repaint its OSC 133
prompt and input after resize, as with Windows ConPTY. `ManagedTerminal` sets this automatically
for its local PTY.

`TerminalScreen` answers the XTVERSION query (`CSI > 0 q`) through `drain_responses()`. Its default
identity is `tui-lipan <crate version>`. An embedding terminal or multiplexer should call
`set_terminal_identity(...)` once when constructing each child-facing screen, using an identity
that remains stable when outer terminals detach or change. The supplied text is restricted to
printable ASCII and 256 bytes so it cannot terminate or inject into the DCS response. Reporting is
enabled by default; call `set_xtversion_enabled(false)` to leave the query unanswered.

Primary device attributes (`CSI c`) are answered as a VT220 with ANSI color, `CSI ? 62 ; 22 c`.
Tools such as Kitty's `icat` send this query after their graphics probes and reject a shorter reply.

`drain_clipboard_events()` returns `TerminalClipboardEvent` values for valid UTF-8 OSC 52 store
requests. Each event identifies the requested `TerminalClipboardTarget` (`Clipboard` or
`Selection`) and contains the decoded text. The parser deliberately leaves applying or relaying
the request to the host application. OSC 52 clipboard loads are disabled, so clipboard queries are
ignored and produce no PTY response.

**`TerminalRenderSnapshot` fields:**

| Field | Type | Description |
|-------|------|-------------|
| `text` | `Arc<str>` | Plain visible contents |
| `color_lines` | `Arc<[Vec<Span>]>` | Styled visible lines matching `text` logical lines |
| `cursor_row` / `cursor_col` | `u16` | Cursor position in the visible viewport |
| `cursor_visible` | `bool` | Whether cursor is shown |
| `cursor_shape` | `CaretShape` | Shape requested by the child via `DECSCUSR` |
| `cursor_blinking` | `bool` | Whether the child requested a blinking cursor |
| `sequence` | `u64` | Cache invalidation sequence |
| `scrollback_offset` | `usize` | Current scrollback offset |
| `total_scrollback_rows` | `usize` | Total history rows |
| `mouse_mode` | `MouseModeState` | PTY mouse/focus reporting mode |
| `key_modes` | `TerminalKeyModes` | PTY input modes (DECCKM, bracketed paste) |
| `wrapped_rows` | `Arc<[bool]>` | Whether each visible row soft-wraps into the next |
| `hyperlinks` | `Arc<[TerminalHyperlink]>` | Visible row-local OSC 8 destination spans |
| `underlines` | `Arc<[TerminalUnderline]>` | Visible row-local underlines with a shape or color of their own |

`TerminalRenderSnapshot::from_parts(...)` rebuilds a snapshot from owned parts. It is intended for
applications that define their own versioned external snapshot transport. `TerminalRenderSnapshot`
itself is not a stable wire protocol. Such a transport attaches wrap flags with
`with_wrapped_rows(...)`, explicit links with `with_hyperlinks(...)` and underline shapes and colors
with `with_underlines(...)`; a transport that cannot carry them omits them, and callers see a viewport
where nothing wraps, no OSC 8 metadata exists and every underline is one plain line.
Plain-text URL activation still works from `text`.

`wrapped_rows` is what turns visible rows back into logical lines. A row is one grid row, not one
line of output: a program that printed something longer than the terminal is wide occupies several
of them, and only this flag says which breaks were the terminal's rather than the program's.
Anything scanning `text` for something that can outrun the width - a URL, a path - has to rejoin
those rows first. `HintScan::scan_snapshot` does that and also hints the snapshot's OSC 8
hyperlinks:

```rust
let snapshot = screen.render_snapshot();
let hints = HintScan::new().scan_snapshot(&snapshot);
```

A hyperlink becomes a `HintKind::Url` hint whose text is its destination, not its visible label, so
`PR #200` linked to a pull request copies the pull request URL. Links with a scheme `open_url`
refuses are skipped, and a link replaces any text hint it overlaps. With the URL scanner disabled,
hyperlinks are not hinted either. `HintScan::scan_wrapped(text, wrapped_rows)` scans text alone.

The built-in scanners find:

- **URLs** with a scheme `open_url` allows. A URL ends at whitespace, `<`, `>`, `"`, or a backtick,
  and at an apostrophe when one opened it. Trailing sentence punctuation and closing brackets are
  dropped.
- **Paths** starting with `./`, `../`, `~/`, or a drive letter; rooted paths with a second separator
  or a file extension, such as `/etc/hosts` or `/README.md`; and bare relative paths whose last
  component has a file extension, such as `src/main.rs`. A `:line` suffix is kept. A lone `/status`
  and a bare `and/or` or `feature/branch` are not paths. Slash and backslash separators are both
  accepted: Windows drive-relative, rooted, UNC, and verbatim paths are recognized, and quoting
  allows a path to contain spaces.
- **Git SHAs** of 7 to 40 hex digits containing both a digit and a letter, so decimal numbers and
  hex-spelled words such as `defaced` are skipped.

A URL or path containing an ellipsis (`…`) is skipped: it is what remains after a program shortened
the text, and copying it would give neither the real URL nor the real path.

A hint crossing a wrap is one `HintMatch` carrying one `HintSpan` per row it covers, in row order;
`row()` / `start_col()` and `end_row()` / `end_col()` read the first and last of them. `HintScan::scan`
still treats every row as a line of its own and always returns single-span matches.

### Capturing the visible screen

`screen.capture_frame()` returns the visible viewport as a `CapturedFrame`, the same
representation a headless UI capture produces, so every frame serializer applies to it:

```rust
use tui_lipan::PngOptions;

let frame = screen.capture_frame();
let text = frame.plain_text();
let ansi = frame.to_ansi_text();
let png = frame.to_png(&PngOptions::default())?; // feature `ui-snapshot-png`
```

The frame holds the emulator's cells, not what a `Terminal` widget paints: no selection,
decorations, or focus styling. Colors keep their terminal meaning and ignore `set_palette`. Default
foreground and background stay `Color::Reset`, the 16 named ANSI colors stay named, and indexed and
truecolor values pass through as written: `SGR 38;5;1` captures as `Color::Indexed(1)`, not red. A PNG therefore takes its default colors from
`PngOptions::default_fg` and `default_bg`.

Print or save a capture with `to_ansi_text()`, not `to_ansi()`. `to_ansi()` is a repaint stream
for a terminal backend: it clears the screen and scrollback and moves the cursor. `to_ansi_text()`
emits SGR only, keeps every row at the frame's width, and does not draw the cursor.

A wide glyph sits in its first cell and the column it covers holds an empty symbol, so a row's
symbols join to text at its true display width. A row that wrapped a wide glyph early keeps the
blank column it left. Hidden text captures as spaces. `cursor` is set while the cursor lies in
the viewport, and is visible when the program shows it.
Its `shape` and `blinking` follow the program's `DECSCUSR` request (`CSI Ps SP q`), and until it
makes one they are the screen's configured default. Live screens inherit the host cursor style;
standalone headless screens default to a blinking block. Its `color` is the one the program set
with `OSC 12`, or `None` after `OSC 112` or when it never set one.

With `terminal-images`, the images the program displayed are in `frame.images`, cropped to the
viewport, and the cells under them hold a half-block stand-in; `to_png()` draws the pixels. See
[Captures](terminal-images.md#captures).

### Selection, decoration, and copy mode

`TerminalSelection` uses absolute retained-line indices from the oldest available line, while its
columns are display columns. It therefore remains attached to the same text as the viewport scrolls.
If you store a selection, record `screen.scrollback_lineage()` alongside it. Use
`rebase_selection(Some(selection), saved_lineage, screen.scrollback_lineage())` before reading
the text. This shifts the selection after older rows are evicted and drops it if either endpoint
or the original history is gone.
Use `screen.selection_display_text(&selection, end_kind, trim_row_end)` to extract a selection
across scrollback, including rows containing CJK or emoji. Snapshot-only hosts can project with
`to_viewport` and use `snapshot.selection_text`, which is limited to visible rows.
`TerminalScreen::export_selection_text` is intentionally different: it reads
pre-trimmed scrollback text and therefore takes character-indexed positions.

A copy from the terminal, with a copy shortcut or `copy_on_mouse_select`, leaves out blank lines at
the start and end of the selection and keeps the ones in between. A selection of only blank lines
copies nothing and leaves the clipboard as it was. `utils::trim_blank_edge_lines` applies the same
rule to text an app copies itself, such as a copy mode's selection.

`snapshot.decorated(&decorations)` applies batched `TerminalDecoration::highlight`,
`TerminalDecoration::label`, and `TerminalDecoration::overlay` values to
`color_lines`. It deliberately leaves the snapshot's plain `text` untouched, so
search/hint scanning and selection extraction continue to see undecorated
terminal output. Decorations are applied before the renderer's selection style,
so selection remains the final overlay.

`label(row, col, span)` *inserts* the span, moving every later column right;
`overlay(row, col, span)` paints it over the columns it covers and moves nothing.
Prefer `overlay` for anything anchored to content: a terminal row is exactly as
wide as the terminal, so a label inserted at or near the end of a row - which is
where a wrapped URL's `end_col` lands - is pushed off the edge and clipped away.
Overlays are applied before inserts, so their columns are the plain ones the
caller passed. `utils::spans::overwrite_at_column` is the same operation on a
styled line.

`TerminalCopyMode` is navigation state, not a widget. An app owns clipboard and
screen integration:

```rust
use tui_lipan::{CopyModeAction, SelectionEnd};

match mode.handle_key(key, grid) {
    CopyModeAction::Moved | CopyModeAction::SelectionChanged =>
        screen.set_scrollback(mode.scrollback_offset()),
    CopyModeAction::RequestCopy => {
        if let Some(selection) = mode.selection(screen.total_scrollback_rows()) {
            let text = screen.selection_display_text(
                &selection,
                SelectionEnd::Inclusive,
                true,
            );
            ctx.clipboard().copy(&text)?;
            // Leaving copy mode here clears the selection, so hand the flash its
            // own range rather than keeping the selection alive to be painted.
            ctx.flash_copy_feedback_range(terminal_node_id, selection);
        }
    }
    CopyModeAction::Cancel | CopyModeAction::Ignored => {}
}
```

Pass the widget's `on_selection` events and its viewport to `handle_selection`
to support the mouse and host accessibility actions in copy mode. A press
moves the copy cursor and drops the anchor. A drag or a host selection range
sets the anchor and cursor to cover the selected cells. A host caret move
clears the anchor and places the cursor at the requested cell. A key clearing
the widget's selection leaves copy mode alone. Leave `on_mouse_forward`
unset during copy mode so the widget can handle a mouse press.

```rust
use tui_lipan::{CopyModeAction, CopyModeViewport};

// `size` is the `TerminalViewport` the widget last reported through `on_resize`.
let viewport = CopyModeViewport {
    rows: usize::from(size.rows),
    cols: usize::from(size.cols),
    total_scrollback_rows: screen.total_scrollback_rows(),
    scrollback_offset: screen.scrollback_offset(),
};
if mode.handle_selection(&event, viewport) != CopyModeAction::Ignored {
    screen.set_scrollback(mode.scrollback_offset());
}
```

### Cursor shape and blinking

The focused `Terminal` renders the real hardware cursor. It follows the cursor shape the child
program requests through `DECSCUSR` (`CSI Ps SP q`): a block (`1`/`2`), underline (`3`/`4`), or bar
(`5`/`6`), mapped to `CaretShape`. Odd codes request blinking and even codes request a steady
cursor; the widget honors that preference (blinking is driven by the framework blink timer, so a
steady cursor stays lit).

On Unix, startup queries the host's current shape and blink through `DECRQSS`, before changing the
cursor or entering the alternate screen. Live `Terminal::screen(handle)` widgets use that style as
their screen default, including screens attached later. Explicit child requests through `DECSCUSR`
or DEC mode 12 take precedence; `CSI 0 SP q` and hard resets return to the inherited default. This is a
startup snapshot, so terminal configuration changes during a run are not re-queried. Unsupported
hosts and Windows keep the blinking-block fallback. Text inputs continue to use their theme's caret
preferences.

Applications can override a screen's default with
`screen.set_default_cursor_style(TerminalCursorStyle { shape: CaretShape::Bar, blinking: false })`.
That explicit default takes precedence over automatic inheritance and survives resets. Snapshot-only
widgets and standalone headless screens do not query a terminal; configure their screen explicitly
or keep the deterministic blinking-block default.

Inheritance happens when the widget is attached. Until then a screen answers cursor-mode queries
such as `CSI ? 12 $ p` from its own default, the blinking block unless configured. A screen that
parses child output before it is attached should seed itself from the startup probe first, so the
child sees the host preference from its first query:

```rust
if let Some(style) = ctx.host_cursor_style() {
    screen.set_default_cursor_style(style);
}
```

These fields flow through `TerminalRenderSnapshot` and can be overridden directly with
`Terminal::cursor_shape()` / `Terminal::cursor_blinking()`.

### Cursor color

`Terminal::caret_color(Color)` sets the focused hardware caret color through OSC 12. This is
independent of the terminal cell styles and palette; omit it to let the host terminal choose the
caret color. OSC 12 support can be disabled with `TUI_LIPAN_OSC12=0`.

### Semantic state (working directory & command lifecycle)

`TerminalScreen` runs a second, independent OSC observer beside the grid parser, fed the same raw
bytes `process_bytes()` receives. It never touches cell/cursor state and is not part of
`TerminalRenderSnapshot` - it is runtime metadata a host app polls separately:

```rust
use tui_lipan::TerminalSemanticEvent;

screen.process_bytes(&bytes);

// Current accumulated state (cwd, command phase, foreground executable).
let state = screen.semantic_state();

// Or react only to what changed since the last drain.
for event in screen.drain_semantic_events() {
    match event {
        TerminalSemanticEvent::WorkingDirectoryChanged(cwd) => { /* cwd.path, cwd.host */ }
        TerminalSemanticEvent::CommandPhaseChanged(phase) => { /* ... */ }
        TerminalSemanticEvent::ExecutableChanged(exe) => { /* ... */ }
    }
}

// Reapply previously captured state (e.g. after recreating a screen for session
// resurrection) without replaying the escape sequences that originally produced it.
screen.restore_semantic_state(state);
```

Recognized sequences:

- **`OSC 7 ; file://host/path`** (percent-encoded) reports the child's working directory.
  `TerminalWorkingDirectory::path` holds the percent-decoded path as raw bytes rather than a lossy
  UTF-8 string, since arbitrary filenames are valid `OsStr` data but not necessarily valid UTF-8;
  use `path_str()` for the common UTF-8 case. `host` is `Some(..)` when the child reported a
  non-empty host component (e.g. over SSH) - a caller must not treat that path as locally
  spawnable without first checking the host.
- **`OSC 9 ; 9 ; path`** reports a Windows-style working directory (ConEmu/Windows Terminal
  convention); the path is taken as-is (no percent-decoding, no host).
- **`OSC 133 ; A/B/C/D`** reports command lifecycle boundaries: `A` = prompt start, `B` = prompt
  end / input start, `C` = execution start, `D[;exit_code]` = command finished, surfaced as
  `TerminalCommandPhase::{Prompt, Input, Executing, Completed { exit_status }}`.
- Two `OSC 133` key/value forms report foreground-executable identity - never a full command line -
  as a normalized basename: a namespaced private `<vendor>_exe=<percent-encoded name>` parameter,
  and Fish/Kitty's `cmdline_url=<percent-encoded command line>` (only the first token's basename is
  kept). The private form requires a non-empty namespace and rejects control characters.

While a prompt marked by `A` is active (through `B`, until `C`), resizing clears that prompt region
before reflow. This gives the shell's `SIGWINCH` redraw a clean grid instead of duplicating wrapped
input. Shells without OSC 133 integration retain ordinary terminal reflow.

`TerminalScreen::reset()` clears in-flight parser state but preserves accumulated semantic state -
a child hard reset (RIS) does not imply its last-known working directory or command lifecycle
became invalid.

### Reading logical text lines

`try_for_each_text_line` visits physical terminal grid rows. For search, indexing, or other text
features that must not split a soft-wrapped command or output line, use
`try_for_each_logical_text_line` instead:

```rust
use std::ops::ControlFlow;

screen.try_for_each_logical_text_line(0, screen.total_text_lines(), |line| {
    index(line.text());
    let occupied_rows = line.absolute_lines();
    ControlFlow::Continue(())
});
```

The range is still expressed in absolute physical rows so callers can retain bounded-work cursors.
Only logical lines whose first row falls inside the range are visited. A line that starts in the
range is completed past its end; a continuation whose first row precedes the range is skipped. This
makes adjacent range scans lossless without returning a wrapped line twice.

Search matches use UTF-8 byte offsets into `line.text()`. Convert their inclusive start and
exclusive end with `start_position` and `end_position`; the two methods deliberately choose opposite
sides of an exact soft-wrap boundary. They similarly choose the start or end of an Alacritty cell
when a byte boundary falls inside a multi-scalar cell such as a combining sequence. The resulting
`TerminalTextPosition` reports the authoritative absolute grid row and column needed for scrolling
or decoration.

### Exporting replay bytes

`TerminalScreen::export_replay_bytes()` serializes the current screen state as a VT byte stream.
`write_replay_bytes()` produces the identical stream through a `std::io::Write` sink without first
retaining the complete replay in memory. Feeding either stream into a fresh, same-sized
`TerminalScreen` (via `process_bytes`) reproduces the state, because replay goes through the normal
VTE parser rather than a parallel snapshot format — so future parser fixes apply to exported state
automatically.

```rust
// On the source (e.g. a server-owned terminal):
let replay = source.export_replay_bytes();

// For a large screen, stream to a bounded sink instead:
source.write_replay_bytes(&mut destination)?;

// On a fresh receiver of the same size (`scrollback_lines` is the app's own capacity):
let mut screen = TerminalScreen::new(source.rows, source.cols, scrollback_lines);
screen.set_palette(source.palette());
screen.process_bytes(&replay);
let _ = screen.drain_responses(); // the source already answered device queries
```

Before seeding a client, wait until `source.replay_pending()` is false. An open
synchronized frame, an unfinished control string or image transfer, or a control
prefix longer than 32 bytes can require another read. If a synchronized frame
outlives the host's deadline, call `source.commit_synchronized_update()`, handle
damage and replies as for ordinary input, then check `replay_pending()` again.
The timeout applies to the frame only. Replay omits open string payloads.

A PTY read can end inside a UTF-8 character, an ESC sequence or a CSI command.
Replay carries the incomplete character or short control prefix. Keep the stream
as bytes and resume from the same byte offset so the receiver finishes it once.

The stream captures scrollback, primary/alternate screen contents, OSC 8 hyperlinks, the cursor
position and pen template, the title, and common terminal modes, including the effective Kitty
keyboard flags. Replay preserves G0/G1 line drawing designations and the active shift for both
the current cursor and the cursor saved with DECSC. A child can continue drawing a border after
the client reconnects or restores the saved cursor with DECRC.

When both ends use the updated Native engine, replay also preserves the last graphic
used by REP, saved private modes, the Kitty keyboard stack and retained mode 47
contents. This applies to both full and viewport replay. A private, bounded DCS
restores the REP register and origin flag after painting. Older receivers and
other engines may ignore it. Keep both ends on the same revision when the
first command after reconnect depends on this state.

When a wide glyph might still shrink, Native can repaint the displaced
cells and print the base character last. A text presentation selector
(U+FE0E) arriving after reconnect then restores the same cells as an
uninterrupted stream. If the glyph provisionally evicts a history row,
Native delays the eviction notice until more input or a resize confirms it.

The receiver lands on the live view. Cursor style, exact Kitty keyboard stack depth
across engines, and the display offset are outside the replay contract. Cross-engine restoration can lose tab stops or
custom scrolling regions (Native restores both). This is the seeding mechanism a terminal host uses
to bring a newly attached client up to date with a live terminal it does not own directly.

### Viewport-first replay and binary history snapshots

For large scrollback buffers, a host can paint the visible viewport immediately and hydrate
scrollback history asynchronously using two-phase seeding:

- `TerminalScreen::write_viewport_replay_bytes(&mut writer)` writes a VT replay of the visible
  primary/alternate screen state without emitting scrollback history. It returns `Ok(false)` (writing
  no bytes) when the screen retains Kitty graphics, even with empty scrollback, or a provisional
  glyph has scrolled a row into Native history. Use `write_replay_bytes()` in either case so the
  client receives the image placements and any row a later selector could restore.
- `TerminalScreen::write_history_snapshot(&mut writer)` exports the scrollback history of a
  `TerminalEngineKind::Native` screen in an opaque, versioned snapshot format, automatically
  choosing binary `TLNH` v1 when it is more than 10% smaller than plain VT history (dense SGR,
  repetitive wide, emoji) and compact VT history `TLVH` v1 otherwise (avoiding wire bloat on
  non-repetitive Latin/CJK). It returns `Ok(false)` (writing no bytes) on non-Native engines, when
  Kitty graphics are retained, when a provisional glyph has scrolled a row into history, or
  when a safety cap is exceeded. Callers fall back to
  `write_replay_bytes()`. Screens with empty scrollback can skip the history snapshot altogether.
- `TerminalHistorySnapshot::decode(bytes)` validates the entire binary payload atomically and
  returns an opaque `Send` value suitable for decoding off the UI thread. Builds compiled without
  the native engine still expose `TerminalHistorySnapshot`, and `decode` returns
  `io::ErrorKind::Unsupported`.
- `TerminalScreen::prepend_history_snapshot(&mut snapshot, max_work)` prepends validated rows
  (newest first) onto a Native screen's primary scrollback ring, shifting existing primary
  `semantic_marks`, `active_prompt_mark`, and retained graphics placement anchors down by the
  prepended row count and bumping `ScrollbackLineage::history_epoch`. Pass `None` to apply the
  whole snapshot in one call, or `Some(budget)` to hydrate in bounded slices across event-loop
  ticks; each packed or patch row counts as `1` work unit and a full styled row counts as
  `1 + runs / 8` work units (at least one row is applied per call while space remains). Query
  progress with `snapshot.remaining_rows()` and `snapshot.is_empty()`.
- Column width must match: if the destination screen is resized to a different column width before
  or during sliced hydration, `prepend_history_snapshot` returns `io::ErrorKind::InvalidData`
  without mutating the screen, and the caller should drop the snapshot.
- Use `TerminalScreen::history_clear_epoch()` to guard against in-flight `CSI 3 J` (`clear`) or
  `RIS` between Phase 1 and Phase 2: it bumps on every primary `CSI 3 J` (even when scrollback is
  still empty) and every full reset, so callers can drop stale snapshots instead of resurrecting
  cleared history.

```rust
use tui_lipan::{TerminalEngineKind, TerminalHistorySnapshot, TerminalScreen};

// Phase 1 (source): emit viewport-only VT replay and binary history snapshot.
let mut viewport = Vec::new();
let mut history = Vec::new();
if source.write_viewport_replay_bytes(&mut viewport)?
    && source.write_history_snapshot(&mut history)?
{
    // Phase 1 (receiver): paint the live viewport immediately.
    let mut receiver = TerminalScreen::with_engine(
        TerminalEngineKind::Native,
        source.rows,
        source.cols,
        scrollback_lines,
    );
    receiver.process_bytes(&viewport);

    // Phase 2 (worker thread): decode and validate off the UI thread.
    let mut decoded = TerminalHistorySnapshot::decode(&history)?;

    // Phase 2 (UI thread): hydrate in bounded work-unit slices between frames.
    while !decoded.is_empty() {
        receiver.prepend_history_snapshot(&mut decoded, Some(1_024))?;
    }
} else {
    // Fallback for non-Native engines, Kitty graphics, or safety caps.
    let mut replay = Vec::new();
    source.write_replay_bytes(&mut replay)?;
    receiver.process_bytes(&replay);
}
```

### Serializable terminal snapshot leaf types

The optional `terminal-serde` feature enables `serde` derives for the terminal snapshot leaf
style/mouse types that external transports commonly need to name: `Style`, `Paint`, `Color`,
`ColorTransform`, `ContrastPolicy`, `MouseModeState`, `MouseMode`, and `MouseEncoding`. It includes
the `terminal` feature.

Runtime-local animation state never crosses the wire: a `Paint::Animated` serializes as the solid
colour it resolves to, and a late-bound `EffectAmount` inside a `ColorTransform` as its resting
value. An older payload carrying an `Animated` paint still deserializes, as its fallback colour.

`terminal-serde` intentionally does **not** serialize `TerminalScreen`, `TerminalPty`, `Span`, or
`TerminalRenderSnapshot`. Types containing `Arc` should be mirrored by the application in an owned,
versioned wire format and converted back with `Span::new(...).style(...)` plus
`TerminalRenderSnapshot::from_parts(...)`.

`TerminalColorPalette` resolves SGR default foreground/background plus ANSI slots 0..15 for
render snapshots and OSC 4/10/11 color-query responses. Use
`TerminalColorPalette::from_host_colors(colors, pane_bg)` when embedding terminals that should
keep the user's real ANSI palette but still paint on an app-controlled pane background.
`TerminalColorPalette::from_theme(theme, pane_bg)` instead derives slots from semantic theme
colors; when the theme came from `Theme::from_host_colors`, its `HostTerminalColors` extension
preserves the probed foreground and ANSI slots while still using `pane_bg`.

---

## Manual Wiring Pattern

For advanced use cases (multiple terminals, custom input routing):

```rust
pub struct MyState {
    screen: TerminalScreen,
    snapshot: TerminalRenderSnapshot,
    pty: Option<TerminalPty>,
    cols: u16,
    rows: u16,
}

// In update():
Msg::PtyOutput(bytes) => {
    ctx.state.screen.process_bytes(&bytes);
    // Forward device query responses back to PTY
    if let Some(pty) = &ctx.state.pty {
        for response in ctx.state.screen.drain_responses() {
            let _ = pty.write(&response);
        }
    }
    ctx.state.snapshot = ctx.state.screen.render_snapshot();
    Update::full()
}
Msg::TerminalInput(input) => {
    if let Some(pty) = &ctx.state.pty {
        let _ = pty.write(&input.bytes);
        // Snap to live view when user types
        if ctx.state.screen.scrollback_offset() > 0 {
            ctx.state.screen.set_scrollback(0);
            ctx.state.snapshot = ctx.state.screen.render_snapshot();
            return Update::full();
        }
    }
    Update::none()
}
Msg::Resize { cols, rows } => {
    ctx.state.cols = cols;
    ctx.state.rows = rows;
    if let Some(pty) = &ctx.state.pty {
        let _ = pty.resize(cols, rows);
    }
    ctx.state.screen.resize(rows, cols);
    ctx.state.snapshot = ctx.state.screen.render_snapshot();
    Update::full()
}

// In view():
Terminal::new()
    .snapshot(ctx.state.snapshot.clone())
    .focusable(true)
    .scroll_wheel(true)
    .on_input(ctx.link().callback(Msg::TerminalInput))
    .on_resize(ctx.link().callback(|v: TerminalViewport| Msg::Resize {
        cols: v.cols, rows: v.rows
    }))
    .on_scroll_to(ctx.link().callback(Msg::ScrollTo))
    .on_mouse_forward(ctx.link().callback(Msg::MouseForward))
    .into()
```

---

## Scrollback

Mouse wheel scrolls through scrollback history when `scroll_wheel(true)` (default in `ManagedTerminal`).

`scroll_wheel_multiplier(n)`, on both `Terminal` and `ManagedTerminal`, sets how many scrollback rows
one wheel tick moves in this terminal, overriding the app-wide `App::scroll_wheel_multiplier`. Use it
to offer a terminal scroll speed without changing the wheel step of every list and view in the app.

Use `on_scroll_to` to receive the new offset and call `screen.set_scrollback(offset)`.

```rust
Msg::ScrollTo(offset) => {
    ctx.state.screen.set_scrollback(offset);
    ctx.state.snapshot = ctx.state.screen.render_snapshot();
    Update::full()
}
```

While scrolled into history, the cursor shows as long as its row is still in view. Typing input snaps back to live view (set scrollback to 0).

`TerminalScreen::process_bytes()` automatically preserves the user's scrollback position when new output arrives while scrolled up - the offset is adjusted for newly added rows.

### Wheel forwarding under mouse tracking

Once the child enables mouse tracking (`mouse_mode.mode` is not `MouseMode::None`), the wheel stops
driving local scrollback and is reported to the child through `on_mouse_forward` instead. Hold
`Shift` to keep scrolling the widget's own scrollback over a tracking child.

The runner coalesces a burst of same-direction wheel events into one dispatch, so a single
`on_mouse_forward` payload may carry **several** mouse reports back to back - one per raw wheel
event the host sent. Write the payload to the PTY as-is; do not deduplicate it. Many terminals emit
more than one wheel event per physical notch, and collapsing them makes the child scroll less than
the user asked for.

Forwarding is a passthrough: the app-level `scroll_wheel_multiplier` scales local scrolling only and
is never applied to reports sent to a child, which applies its own scroll step.

### Structured mouse forwarding

Use `on_mouse_forward_event` when forwarding policy needs the mouse event's meaning:

```rust,ignore
use tui_lipan::ForwardedMouseEvent;

Terminal::new().on_mouse_forward_event(Callback::new(|event: ForwardedMouseEvent| {
    inspect(event.kind, event.cell, event.mods);
    write_to_child(event.bytes);
}))
```

`ForwardedMouseEvent` carries `kind` with its button or wheel direction, `mods`, zero-based
terminal-local `cell` coordinates, optional zero-based `pixel` coordinates, and the child's
`mouse_mode` including tracking and wire encoding. `pixel` is present when the host supplied
sub-cell precision and uses the child terminal's cell geometry. `repeat_count` records raw
wheel ticks coalesced into one callback. `bytes` contains the authoritative encoding with
all repetitions already applied; forward it unchanged rather than encoding it again.
Legacy X10 and UTF-8 release reports use the no-button release code; SGR reports identify
the released button.

`on_mouse_forward` remains available for byte-only consumers. Both setters select the same
callback; the last setter wins. They share tracking-mode filtering, Shift selection, focus-only
press consumption, and protocol coordinate limits. Semantic consumers can switch the setter
to `on_mouse_forward_event`, inspect the fields, and forward `event.bytes` to their existing
PTY writer. No terminal-byte decoder is needed.

Each tracking mode reports only what the child asked for: `MouseMode::X10` (DEC mode 9) presses
without modifiers, `Normal` (1000) adds releases and the wheel, `ButtonEvent` (1002) adds drags,
and `AnyEvent` (1003) adds motion with no button held. `MouseMode::allows(kind)` gives the same
answer. Setting one tracking mode replaces the one in effect, and resetting any of them turns
tracking off, as in xterm.

To send a child synthetic mouse input, `encode_mouse_event(event, screen.mouse_mode(), geometry)`
returns the `ForwardedMouseEvent` a terminal would send, with its `bytes`. It skips the widget's
interactive rules, so Shift reaches the child. It returns a `MouseReportError` when the child would
get no report: reporting off, an event its tracking mode does not report, a position left of or
above `geometry.content_origin` or past what the encoding can express, or pixel reports without a
cell size. Checking the position against the terminal's size is up to the caller.

### Pixel-precise reports

A child that wants to know where the pointer is more finely than which cell it is over - one dragging
a scrollbar or panning a canvas - enables SGR-pixels reporting (DEC private mode 1016) and probes
whether it took. `TerminalScreen` holds that request and answers the probe, and `mouse_mode.encoding`
becomes `MouseEncoding::SgrPixels`; the encoding is the only thing that changes, so a host writing
`on_mouse_forward` payloads to the PTY needs no special handling.

How much precision those reports actually carry depends on the host the app itself runs under. The
runner asks it for the same mode while a forwarding terminal on screen uses that encoding, the host
answers the probe, and the host reports a cell size that a pixel position can be divided by. It then
passes the sub-cell offset through to the report. The mode is withdrawn again once no terminal uses
the encoding: a pixel-reporting host sends a report for every pixel the pointer crosses rather than
every cell, which the whole input path would otherwise pay for with nothing reading it. Withdrawing
the mode also asks the host for SGR reports again, because some hosts fall back to the X10 encoding
instead, which cannot report a position past column or row 223. These facts
can settle at different times - a host that pads its window only reveals its cell size on a resize
that happens to divide evenly - so the request may come mid-run rather than at startup. The cell
size can also change mid-run, with a font zoom, so whenever the host's size changes the runner asks
the host for its cell size again, and reports after its answer are divided by the new size. Each switch
is followed by a query of the mode, and reports change meaning exactly where the host's answer
arrives: one the host sent before acting on the switch is still read the old way, so a click in the
transition lands on the cell it was made on. A host that only says which cell was
clicked leaves reports on that cell's first pixel - correct, one cell granular, and exactly what the
child would have got from cell coordinates.

---

## Plain-text export

`TerminalScreen` can read out its contents as plain text without touching the display
offset or running the render pipeline, so exporting never disturbs what the user is
looking at.

Lines are addressed by **absolute index**, counting from the oldest line still retained
(`0`) through the live bottom (`total_text_lines() - 1`):

| Method | Returns |
|--------|---------|
| `total_text_lines()` | Retained line count (scrollback history + visible screen) |
| `try_for_each_text_line(start, end, visitor)` | Streams `(absolute_line_index, &str)` until the range ends or the visitor breaks |
| `text_lines(start, end)` | `Vec<String>` for the half-open range `[start, end)` |
| `export_text(start, end)` | The same range joined with `\n` |
| `absolute_line_to_viewport(abs)` | `Option<(scrollback_offset, viewport_row)>` |
| `absolute_line_to_offset(abs)` | `Option<usize>` scrollback offset alone |

Out-of-range bounds are clamped and empty ranges yield empty output. Trailing blanks
are trimmed per line, and wide-character spacer cells are skipped, so exported text
matches what is on screen rather than the raw cell grid.

`try_for_each_text_line` passes each line's absolute retained-line index, reuses one scratch string
for the whole range, and stops immediately when the visitor returns `ControlFlow::Break(())`. The
callback's `&str` is valid only for that callback invocation; copy it only when it must outlive the
visit.

```rust
use std::ops::ControlFlow;

// Copy the whole buffer.
let all = screen.export_text(0, screen.total_text_lines());

// Copy just the last 20 lines.
let total = screen.total_text_lines();
let tail = screen.export_text(total.saturating_sub(20), total);

// Scan without allocating one String per line.
let _ = screen.try_for_each_text_line(0, total, |absolute, line| {
    if line.contains("needle") {
        println!("found on retained line {absolute}");
        return ControlFlow::Break(());
    }
    ControlFlow::Continue(())
});
```

> **Absolute indices are not stable across output.** They are relative to the oldest
> *retained* line, so once scrollback is full every new line shifts existing indices
> down by one. Resolve a range and use it promptly rather than storing indices across
> reads.

## Semantic marks (OSC 133)

When the shell emits [OSC 133](https://gitlab.freedesktop.org/Per_Bothner/specifications/blob/master/proposals/prompts-data-model.md)
prompt markers, `TerminalScreen` records each one at the line the cursor was on when the marker
arrived, in the primary screen's absolute line space:

```rust
pub struct SemanticMark {
    pub kind: SemanticMarkKind,   // Prompt | OutputStart | OutputEnd
    pub absolute_line: usize,
    pub exit_status: Option<i32>, // from OSC 133;D
}
```

| Method | Returns |
|--------|---------|
| `semantic_marks()` | Retained marks, oldest first |
| `last_command_output_range()` | `Option<(start, end)>` for the last command's output |
| `export_last_command_output()` | That range as text, read from the primary screen (`&mut self`) |

While a command is still running (an `OutputStart` with no matching `OutputEnd`), the
range extends to the live bottom.

While a full-screen program holds the alternate screen, the running command is that program,
and none of what it draws reaches the primary screen. The range is then the most recent command
that completed before it, and `export_last_command_output()` reads it from the primary screen
without disturbing the alternate one. `export_text()` reads whichever screen is active, so use
`export_last_command_output()` rather than pairing it with the range yourself.

```rust
if let Some(output) = screen.export_last_command_output() {
    ctx.copy_to_clipboard(&output);
}
```

Behaviour worth knowing:

- **Marks are bounded** (256 retained); the oldest are discarded first.
- **Evicted marks are dropped.** When a marked line falls out of scrollback the mark
  goes with it, so `last_command_output_range()` returns `None` rather than a range
  pointing at whatever text now occupies those indices. A command whose output is
  longer than the scrollback depth is therefore not recoverable - size scrollback for
  the output you intend to export.
- **Alt-screen marks are ignored.** Full-screen programs (`vim`, `less`) emitting
  OSC 133 do not contribute marks, since the alt screen has no scrollback of its own.
- `reset()` clears all marks.

---

## Image passthrough

Programs in a pane can draw pictures with the Kitty graphics protocol; enable the
`terminal-images` feature. The host terminal does not have to speak Kitty - the pane decodes the
child's escapes and re-encodes for whatever the host supports, down to half-blocks. See
[terminal-images.md](terminal-images.md). `TerminalScreen::has_images()` is whether any of those
pixels are still retained; `snapshot.images` is the visible set this frame.

## Drag and drop through OSC 72

`TerminalScreen` speaks the [drag-and-drop protocol](../drag-and-drop.md) with its program when
enabled with `screen.set_drag_and_drop_enabled(true)`. It is off by default. When on, the screen:

- answers the program's support query, in stream order, so the reply precedes a later device
  attributes reply;
- keeps what the program registered: `drag_and_drop_registration()` returns a
  `ChildRegistration`, and `drag_and_drop_generation()` changes whenever it does;
- queues every other command, in stream order, for `drain_drag_and_drop_commands()`.

Drain responses and commands after each `process_bytes` call. The embedder answers commands by
writing `TerminalEvent`s to the program's input, usually through a `dnd::Router`.

The registration is forgotten when the shell draws a prompt (OSC 133 `A`), on RIS or `reset()`,
when the protocol is turned off, and on `clear_drag_and_drop_registration()`. Call that when the
program exits, so drops never reach a shell as escape codes.

## Program status through OSC 7501

`TerminalScreen` supports OSC 7501 revision 0.4. Enable it on the authoritative
terminal with `screen.set_program_status_enabled(true)`. It is disabled by default,
so a passive parser does not store competing records or answer feature queries.
Drain terminal responses and write them to the child after each `process_bytes` call.
OSC queries and device attribute replies preserve their input order.
Changing enablement discards partial wire sequences. Disabling preserves existing
records, but prompts, process exit and resets still apply their usual lifecycle rules.
A disabled screen with no retained records skips status scanning. OSC 133 prompts
drop ignorable C0 bytes as the terminal parser does, independently of the OSC 7501
4096-byte sequence limit. Prompt expiry also follows the terminal parser when
CAN, SUB or ESC interrupts OSC 133. OSC 7501 reports and queries still require
BEL or a complete ST terminator.

`program_status_snapshot()` returns at most 256 independent records in stable ID
order, with a revision and report order. Use `snapshot.app_for(record)` to resolve
the nearest ancestor's application identifier.

`drain_program_status_events()` returns one `ProgramStatusEvent` per record change,
in the order the terminal applied them. Drain it after each output batch. The final
snapshot is enough for presentation, but only the events keep every transition a
batch contains: a program that writes `working` and then `done` in one batch yields
both. Each event carries:

- `id`, and `app`: the record's application when it changed, inherited from the
  nearest ancestor that names one.
- `previous`: the state before the change, or `None` for a new record.
- `record`: the record after the change, or `None` when it was removed.
- `cause`: `Report`, `Clear` for an explicit `state=clear`, `Lifecycle` for a prompt
  or process exit, `Reset` for RIS or `reset()`, or `Evicted` when a full store
  dropped its least recently updated record.

Changes made by one operation share its revision. A hierarchical clear produces an
event for each record it removes. A report that evicts a record produces the
eviction first, then the report. An operation that changes nothing produces no event.

Reports replace the addressed record completely. Hierarchical clear removes that
record and its descendants. Prompts emitted through OSC 133 A and the explicit
`program_status_process_exited()` hook remove working and blocked records. Call the
exit hook before replacing a child process that shares the same logical terminal.
Done, error and idle survive those events. RIS and `reset()` clear every record;
soft reset, screen switching and resizing preserve them. No heartbeat is required.

For repeated fields, the last value wins. Encoded size limits apply to every
occurrence; base64, UTF-8 and control character checks apply to the final title and
message values. Titles and messages are decoded UTF-8 plain text. They remain
untrusted text. Disarm bidirectional overrides and invisible formatting before
displaying them outside the terminal grid, and never interpret them as markup.
Feature replies contain no report-supplied data.

## Program resume through OSC 7577

`TerminalScreen` verifies OSC 7577 revision 0.6 reports, which tell a terminal how to start a
program again after the terminal restarts. To support it, generate a token for each child, give it
to the child and to the screen, and drain the reports after each output batch:

```rust
let token = ProgramResumeToken::generate()?;
let config = TerminalPtyConfig::new(shell).program_resume_token(&token);
screen.set_program_resume_token(Some(token));
// after process_bytes:
for event in screen.drain_program_resume_events() { /* ... */ }
```

A screen without a token ignores every report, so give one only to the authoritative screen of a
live child, after any replayed history. A new child gets a new token. A child never inherits
`OSC7577_TOKEN` from the host process, even with `inherit_multiplexer_env(true)`.

The screen checks each report's `mac` and its `time`, within 60 seconds. It ignores reports that
fail either check, that are cut short, or that are longer than 4096 bytes. The rest arrive as
`ProgramResumeEvent::Verified` or, when an authentic report breaks a rule,
`ProgramResumeEvent::Rejected`, on which the host removes every record of that `pid`. Paths follow
the host's rules (`PathStyle::HOST`), including Windows drive and share paths.

Everything after verification is the host's: checking that `pid` runs in this terminal, ignoring
a report older than the last one accepted for the same `pid`, storing records, and deciding what to
run. `pid` identifies the owner but proves nothing, since any holder of the token can name any
process. `tui_lipan::program_resume::verify_report` is the same check without a screen.

### Completed parser mutations

`TerminalScreen::process_bytes` returns `TerminalMutation`. `cells` reports the emulator's
changed rows or full-grid damage. `graphics` reports successful source and placement changes.
Cursor, title, modes, semantic metadata, clipboard requests, and responses have separate flags.
Queries and incomplete graphics commands do not cause visual mutations. Several calls accumulate
independently of snapshot and row-damage consumption; `take_mutation()` drains that accumulator.
`mutation_generation()` advances when a completed parser operation changes state or emits events.

Ignoring the return value remains valid. Code that used `process_bytes` as a unit-returning tail
expression should add a semicolon. This is the migration for its new return type.

Live `TerminalScreenHandle` nodes register a runner wakeup. Quiet screens with a registered wakeup
do not require frame-rate polling. Sources without a wakeup retain the compatibility cadence.
Managed terminal PTY output already enters through component messages and wakes the runtime.

With `terminal-images`, `TerminalImage::source_key()` identifies the screen lifetime, producer ID,
and incarnation. Retransmitting a retained producer ID increments `source_revision()` but deletes
all its previous direct and virtual placements, as Kitty requires. `a=t` stores the replacement
without displaying it; `a=T` creates only the placement requested by that command. Existing
placeholder cells remain text and display no image until a new virtual placement is declared.
The source key remains available for backend upload-ID reuse; it does not keep placements alive.
Deleting and reusing the ID creates a new source incarnation. An id-less transmission receives a
fresh assigned ID. `TerminalImagePlacement::placement_key()` survives viewport scrolling but a
recreated cursor placement receives a new key. Placeholder identities use their absolute retained
grid origins. Host resource IDs are presentation details, outside replay or capture semantics.

### Graphics-only updates and successful presentation

Return `Update::terminal_graphics()` when retained graphics are the only visual change. The runtime
uses the previous native plan without painting cells. Composition, changed geometry, overlays,
effects or host capabilities automatically widen to terminal paint. Queries and metadata without
visual changes can return `Update::none()`.

`TerminalRenderSnapshot::cell_generation` and `graphics_generation` let observers detect visual
changes even after another consumer reads `take_mutation()`. Graphics-only snapshots reuse the
retained cell content. **Migration:** exhaustive snapshot literals must supply the new generation
fields and `presentation`, or use `..TerminalRenderSnapshot::default()`.

Call `screen.set_presentation_token(sequence)` after processing application output. Subscribe using
`ctx.observe_terminal_presentations(ctx.link().callback(Msg::Presented))` and retain the returned
`TerminalPresentationSubscription` in component state. Each callback receives a batch of
`PresentedTerminal { stable_terminal_id, token }` for terminal state included in a successfully
written host frame. `screen.stable_terminal_id()` identifies the screen across mounted widgets.
Tokens do not trigger a frame. Failed writes and discarded frames do not report tokens, and
software captures and recording renders do not count as host presentation. A handler that only
forwards acknowledgements should return `Update::none()`.

### Lossless semantic output transactions

Session transports can call `screen.set_output_transaction_recording(true)` before feeding output,
then drain `screen.take_output_transactions()` after parsing. Recording is optional and disabled
by default. Each `TerminalOutputTransaction` contains the original bytes and a
`TerminalOutputClass` established by the same parser that changes the retained scene.
[Image relay](terminal-images.md#relay-out-of-band-frames) can replace an out-of-band
source with inline pixels or a reference to an immutable file. For file references,
keep the transaction's `media` handles until readers acquire or discard the output.

`Ordered` segments must retain their order and bytes. `Graphics` segments include the stable source
key, its revision, and `GraphicsDependency`. Only `Independent` transactions can supersede earlier
pending ones. The contract covers a *run*: consecutive `Independent` transactions with nothing else
between them. A run holds a single source, and a later transaction makes every earlier one in the
run redundant, so a consumer may keep only the newest. A replacement of a different source, or any
other transaction, ends the run. Replacements of different images are never reordered, because the
image budget evicts by recency and size, and moving one could evict an image that the original
order kept. For the same reason, a replacement whose execution evicted an image is reported as
`DependsOnPrevious`. A replacement that inline relay sent as edits of the previous frame is
`EditsPrevious`: keep it in order like `DependsOnPrevious`, though its producer is still streaming
whole frames. See [relay](terminal-images.md#relay-out-of-band-frames).

Two shapes qualify:

- A single command: a complete, accepted replacement of a nonzero image ID with unchanged displayed
  placement state, quiet responses and no cursor or grid effects. Its media is reusable (`t=d` or
  `t=f`), or consuming (`t=t` or `t=s`) under a relay policy that rewrites it.
- A whole synchronized update (`CSI ? 2026 h` to `CSI ? 2026 l`) that replaces one image, whose
  text is only absolute cursor positioning (`CSI row ; col H`). Its graphics must be complete,
  quiet transmissions of that image's explicit ID (retransmission retires the image's
  placements), an `a=d,d=I` delete of it, or `a=d,d=i` placement deletes of it alongside one of
  those. Placements must use `C=1` and come after the update has set the cursor. This is how
  terminal-browser's whole-frame presenter writes each frame.

The screen holds a candidate update until its end marker. Text, other controls, other graphics
actions, chunked or failed transmissions, or more than 1 MiB release the held bytes unchanged at
once. An update that touched a second image or caused an eviction is released unchanged at its
end. Partial patches, chunked uploads, queries, unknown controls, unrelayed consuming media and
id-less creations remain dependent or ordered. Patch streams such as terminal-browser's default presenter
are dependency chains: each frame layers new images over earlier ones, so they stay ordered.

A graphics escape spanning several parser calls is emitted only when complete. Additional recording
buffers and ordered transactions are bounded to 1 MiB; larger commands stream as ordered fragments. Before an
external resize, reset or exit boundary, call `flush_output_transaction_boundary()` and drain the
transactions. This forwards unfinished bytes, including a held synchronized update, as ordered
without resetting the parser; continuation bytes remain ordered. `output_transaction_pending()`
reports a held update as pending. Concatenating transactions reproduces the original byte stream exactly.

Mode changes without visual effects update live input handling without painting cells. Live screens
supply current keyboard, paste, mouse and focus modes directly rather than waiting for an app view
rebuild. An unchanged native scene writes no synchronized-output wrapper and reports no presentation.

### Output faster than it is shown

`ManagedTerminal` reads ahead by about 64 KiB. Then its reader waits, the PTY fills, and the program
is held back until the app has taken what was read. Panes take turns.

`TerminalPty::spawn` calls `on_event` on the reader's thread. A callback that waits for its consumer
holds the program back the same way; one that sends to an unbounded channel does not, and what is
queued grows as long as the program is faster than the app. `Exited` still comes after the output.

### Per-PTY read credits

`TerminalPty::read_gate()` returns a cloneable `TerminalReadGate`. Reads start unrestricted. A session
transport can call `set_credit(bytes, available, maximum_hold)` to admit one drain or hold only that
PTY's reader. A drain keeps reading while the PTY has bytes immediately pending, up to the budget,
and delivers them as one `Output` event. Budgets clamp to 1 byte through 64 KiB, and safety holds to
1 through 250 ms.

Unix readers poll and drain the kernel PTY directly. Windows ConPTY uses a byte-mode pipe: the
first read has a buffer large enough for the full credit and returns when it has read the queued
bytes or filled the budget. It does not wait for future writes to fill a short read. Unrestricted
reads remain capped at 8 KiB on both platforms.

While the reader is held, the producer's output queues in the kernel, oldest first. A release must
take that whole backlog for the consumer to coalesce it to current state. A one-frame budget
delivers the oldest queued frame instead: with small file-backed graphics commands the kernel holds
dozens of frames, and a 240 fps producer paced to a 60 Hz presenter then trailed it by about a
second. Use the largest budget whose parsing cost is acceptable, and coalesce replaceable
transactions within each delivered event.

Call `resume()` for ordinary output, input answer windows or policy resets. Child exit permanently
releases the gate, so late policy changes cannot hold its final output ahead of the exit event.
`stats()` reports actual holds, total hold duration and forced safety releases. This API controls
producer reads; it does not block the UI thread or share credits with other PTYs.

Native host IDs are reserved for each logical source incarnation while the retained source or a
snapshot still owns it. Hiding an image or switching to composition frees host pixel data while
keeping that lightweight reservation; returning to native rendering reuploads with the same ID.
Cursor and placeholder placement IDs survive the same transition. Backend retry pixels and encoder caches do not
keep producer identities alive. Unchanged clipped rectangles retain their placement IDs when a
neighboring region is added or removed. Placeholder identities include the producer placement ID
from underline colour and absolute retained-grid origin. Their lightweight lifetime records are
pruned with overwritten visible rows, evicted scrollback and retired alternate grids.
When matching `ImagePlacementIdentity::Placeholder`, include the new `grid_lifetime` and
`producer_placement_id` fields or use `..`; the framework supplies their values.

Native scene and upload acknowledgement commit after the complete successful host frame, including
the synchronized-output closure and cursor writes. A failure after the cell flush still retries
from the previous committed graphics scene.

An explicit `Context::request_full_repaint()` or return from terminal handoff also invalidates host
resource acknowledgements. The next frame restores retained sources and placements using their
reserved IDs. Ordinary UI rebuilds keep unchanged native scenes intact. Dropping a backend deletes
its owned native resources, including resources staged by an interrupted frame.

## Receive paste content before PTY encoding

Set `Terminal::on_paste(Callback<TerminalPasteEvent>)` to handle local clipboard
attachments, for example when a terminal host must upload them to a remote
machine. Use `TerminalKeyPolicy::AppCommandsThenTerminal`, `TerminalFirst`, or
`TerminalOnly` to enable terminal clipboard preflight. With
`TerminalPasteShortcutBehavior::Performable`, `Ctrl+V` delivers
`ClipboardContent::Text`, `Image`, or `Files`, preferring file lists and images
over accompanying text. `Ctrl+Shift+V` also uses this callback. Empty clipboards
keep forwarding the key to the child.

The callback owns delivery. The same paste does not also reach `on_input`.
The event carries `content: ClipboardContent` and `origin: PasteOrigin`.
`PasteOrigin::Clipboard` identifies framework clipboard shortcuts, mouse paste,
and application clipboard commands. `PasteOrigin::Terminal` identifies text
received from the outer terminal. An empty terminal paste reads the local
clipboard while preserving the `Terminal` origin.

Apply file-drop path recognition only to terminal-origin text. A copied literal
path from a framework clipboard gesture should remain text. Outer terminals
can emit the same text for both their own paste gestures and file drops, so
`Terminal` origin alone does not establish a native OS drag event. Terminals
without `on_paste` retain their existing behavior, including rich-content key
forwarding.

Use `ctx.clipboard().read_content()` for an explicit application paste command.
It returns `Option<ClipboardContent>` and enforces `paste_max_image_bytes` for
images. File-list entries are local paths; opening, limiting, transferring, and
retaining their files remain the application host's responsibility.

### Mouse pointer requests

`TerminalScreen` handles OSC 22 mouse pointer requests, including set, push, pop, and support
queries. Each main and alternate screen retains a separate stack of up to 16 shapes. Resetting
the screen clears both stacks. Replay exports preserve them, including entries restored by a later
pop. Unknown shape names are ignored.

`TerminalScreen::pointer_shape()` and `TerminalScreenHandle::pointer_shape()` read the current
request without taking a snapshot. `TerminalRenderSnapshot::pointer_shape` carries the request
for snapshot-based widgets. A live `Terminal` uses the request of the pane under the pointer,
independently of keyboard focus. An explicit `.pointer_shape(...)` on an element overrides the
automatic terminal shape. See [mouse pointer shapes](../styling.md#mouse-pointer-shapes).

When constructing `TerminalRenderSnapshot` with a struct literal, set `pointer_shape: None` to
leave mouse pointer choice to the terminal widget, or include `..Default::default()` for fields
you do not set explicitly.

## Read an alternate-screen application's history

`AltScreenHistoryReader` reconstructs rendered history by requesting wheel ticks and comparing
settled, overlapping pages. It returns a `HistoryRead` only after the original viewport has been
restored. Its `text` preserves soft wraps. It is rendered terminal content, including any displayed
formatting, not an application's original Markdown or semantic messages.

Pages are compared without scrollbars: a track or thumb glyph at the right edge of a row is
dropped from comparisons and from the text, whether it stands alone or is drawn over text that
reaches the last column. A run of the same glyph, such as a full-width rule, is kept. Pages are aligned on the rows that moved, so a scrolled
view may cover a row with a notice or change a status line. Rows the scroll did not move are chrome:
those above the transcript are left out, and the text ends at the first row below it that stayed in
place where a transcript row should have arrived. Rows between the transcript and that footer may
remain. Repeated transcript that happens to stay in place is kept. When a row above the transcript
could be either chrome or transcript and no earlier page settles it, the pages are refused.

Start only for a recognized idle application, with mouse reporting enabled, no manual scrollback,
and no direct terminal attachment. Hold an exclusive input lease until the reader returns
`HistoryReadStep::Finished`. Feed observations from `TerminalScreen::history_read_frame()` to
`observe` on each event-loop tick and after output. Execute each returned `ScrollUp(ticks)` or
`ScrollDown(ticks)` exactly once, as that many wheel ticks in the application's active mouse
protocol. Keep pumping the application while waiting. The first scroll is a single tick; later
scrolls are sized from how far one tick moved the transcript.

Call `interrupt` on human input, resize, application activity, or unexpected output. Queue the input
and resize until restoration finishes, then release the lease. Never resize the application to
collect history. A `RestoreUnproven` error contains no reconstructed text.

`HistoryRead::complete` is `true` when scrolling reached the top of the transcript. A traversal
bound, or a later page that cannot be aligned, ends the read early with `complete: false` and the
newest rows that were read. When the first scrolled page cannot be aligned, the read fails with
`AmbiguousOverlap`.

Use `TerminalScreen::is_alternate_screen()` to choose this reader instead of ordinary scrollback
export. The reader enforces traversal and restoration deadlines and bounds retained pages and text.

## Native engine

The Native parser and grid live in [lipan-vt](https://github.com/tui-lipan/lipan-vt).
Use it directly when you already own the byte stream and need a headless
emulator. A standalone application needs no tui-lipan, PTY backend, Zig
or other emulator. For the pre-release 0.2 API use the same Git revision
as the [framework manifest](../../Cargo.toml).

```rust
use lipan_vt::Terminal;

let mut vt = Terminal::new(24, 80, 50_000);
vt.feed(b"building\r\n");
assert_eq!(vt.row(0).unwrap().cells()[0].character(), 'b');
```

For interactive programs, `Terminal::feed_with` delivers device replies to
the host. The host owns the PTY and chooses when to flush synchronized
output. Use `TerminalScreen` for framework snapshots, semantic marks,
graphics and session replay.

`TerminalEngineKind::default()`, `TerminalScreen::new` and `ManagedTerminal`
use Native across terminal feature combinations. The `terminal` feature
includes Alacritty for explicit selection. The former `terminal-native`
feature remains a compatibility alias for `terminal`. To omit Alacritty,
use `features = ["terminal-rust"]` instead.

To use Kitty images and serialize terminal data in a Native-only application,
enable the shared capabilities directly. Each is optional.

```toml
tui-lipan = { path = "../tui-lipan", features = ["terminal-rust", "terminal-core-images", "terminal-core-serde"] }
```

These capabilities expose the same graphics and serialization APIs as
`terminal-images` and `terminal-serde`. Cargo combines features across
the dependency graph. Any dependency enabling `terminal` directly or
through `terminal-images`, `terminal-serde`, `terminal-ghostty` or
`terminal-native` also builds Alacritty. Use
`cargo tree -e features -i alacritty_terminal` to identify it.

### Migrating from Alacritty

Existing calls to `TerminalScreen::new` now select Native. Applications
that rely on Alacritty's exact device replies, cursor behavior or replay
semantics can keep the `terminal` feature and choose Alacritty per screen.
For managed sessions, the builder sets the engine for the next launch.
Changing it leaves a running PTY alone.

```rust
use tui_lipan::{ManagedTerminal, TerminalEngineKind, TerminalScreen};

let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Alacritty, 24, 80, 50_000);
screen.process_bytes(b"building\r\n");
let managed = ManagedTerminal::new().engine(TerminalEngineKind::Alacritty);
```

### Native behavior and limits

Native and the shared semantic parser use `vte`.
One pass dispatches VT commands, replies and semantic marks in order. The
engine owns both screens, cursor state, styles and scrollback. Rendering can
borrow live rows directly. A snapshot still owns its output. Edits track
column spans and the previous and current cursor positions. Screen changes,
scrolls and resizes can invalidate the whole view.

History is compact as soon as a row leaves the live screen. It stores text
and style runs, and rows that differ in a few characters can share a base
record. A read expands only the requested rows. `compress_idle()` returns
`false`. A width change scans history but can move unwrapped records that
still fit without decoding them. Reflow runs synchronously and can still be
expensive on heavily styled wrapped lines.

Native drops OSC payloads above 4 MiB. On CAN or SUB it keeps the shared
OSC 133 prompt lifecycle and ignores all other cancelled OSC commands, even
across reads. Each cell retains at most 1,024 suffix characters. These
limits bound memory when a child never terminates a command or keeps adding
combining marks without advancing the cursor.

Native uses scalar widths by default. Enable grapheme clustering with
`TerminalScreen::with_grapheme_clustering(true)` or let a child program
set DEC mode 2027. Flags, emoji ZWJ sequences and keycaps then share one
cell of up to two columns. A variation selector can change its width even
in a later write. Native retains combining marks in the cell and examines
the base and up to 32 recent suffix characters to bound the work per input
character. For longer clusters the column width stays fixed.

When an application switches between scalar and grapheme widths, Native
replay uses DEC mode 2027 to reconstruct cell widths and restores the
active mode for subsequent input. The stream describes the saved cells
and current mode, so it need not reproduce each historical mode change.
For compatibility across engines, sessions using the default scalar mode
omit mode 2027 when no cell needs an explicit width choice. Use the same
clustering default on both screens for these streams and for consistent
behavior after resets.

Native supports soft reset (DECSTR), saving and restoring selected private
modes, window and cell size queries, and bounded DCS queries terminated by
ESC followed by a backslash. DECRQSS reports rendition, cursor style and
scrolling margins. XTGETTCAP answers a fixed set of capabilities.
Native accepts a limited [DEC cursor restore](https://vt100.net/docs/vt510-rm/DECRSPS.html)
for session replay. It supports the page-one [cursor report](https://vt100.net/docs/vt510-rm/DECCIR.html)
with default rendition and protection, ASCII G sets, GL 0, GR 2 and no
single shifts. It restores position, origin mode and pending autowrap.
Native also accepts the private replay sequence
`DCS =1p LIPAN;<hex>;<origin> ST` (omit the spaces). The hexadecimal
Unicode scalar is the last graphic before character-set mapping. Zero
clears the register. The final digit is 0 or 1. This restores origin mode
without moving a cursor that DECRC left outside the margins.
Character sets beyond ASCII and DEC line drawing remain unsupported.
Clearing an already blank primary screen with ED 2 adds no history row. When a wide
glyph wraps during resize, the cursor follows the glyph past its spacer.
These details can change line counts or cursor positions relative to
Alacritty. Use the same engine throughout a session when exact replay matters.

## Ghostty engine

The `terminal-ghostty` feature adds [libghostty-vt](https://lib.ghostty.org/vt/)
1.0.2, the VT core of the Ghostty terminal. `TerminalScreen::new` still uses
Native. Select Ghostty explicitly when constructing a screen.

```rust
use tui_lipan::{TerminalEngineKind, TerminalScreen};

let screen = TerminalScreen::with_engine(TerminalEngineKind::Ghostty, rows, cols, scrollback)
    .with_grapheme_clustering(false);
```

All three engines implement the same screen API. The resulting state
depends on the bytes and host operations. Splitting input between
`process_bytes` calls or reading the screen must preserve that state.

Alacritty ignores the following options.

- `with_grapheme_clustering(bool)` sets the initial and reset value of DEC mode
  2027 for Ghostty and Native. It is off by default because legacy shell cursor
  arithmetic can disagree with cluster widths. Child programs can still toggle
  the mode.
- `compress_idle()` compresses Ghostty scrollback a bounded step at a time. Call it
  after output has been quiet for a while, again while it returns `true`, and stop
  when output resumes. Contents never change.

### Ghostty differences from Alacritty

- At OSC 133;A (prompt start) with the cursor past column 0, Ghostty starts a new
  line, as FinalTerm prompts do; Alacritty keeps writing on the same line.
- ED 2 erases the screen in place; Alacritty scrolls it into history first.
- Secondary device attributes identify the emulator (`CSI > 1;0;0 c`), and Ghostty
  answers more DECRQM, DECRQSS and XTGETTCAP queries.
- After a reflowing resize, a viewport scrolled into history stays on the line it
  showed.
- When a narrowing resize wraps the cursor's line and everything still fits on the
  screen, Ghostty keeps the lines above it visible; Alacritty scrolls them into
  history.
- A cell a tab skipped holds a space, not the tab, so copied text has spaces.
- SGR 31 and SGR 38;5;1 are stored alike, as palette index 1.
- A replay export does not reopen the OSC 8 hyperlink of the cursor's pen.
- libghostty-vt implements mode 2048 (in-band resize reports), but the engine
  reports it as unsupported, as Alacritty does, and drops its size reports: hosts
  deliver replies after child output, so a child waiting for one could stop
  redrawing. Applications use SIGWINCH with either engine.
- Reading the primary screen while the alternate screen is active
  (`export_last_command_output`, `write_replay_bytes` and the other history reads)
  works on a copy restored from a snapshot, so the running application is never
  touched. It costs more: about 25 ms for 9,000 lines of 200 columns, against 4 ms
  with Alacritty. If the application has left an escape sequence longer than 4 MiB
  unfinished at that moment, the read sees an empty primary screen.

`tui-lipan-ghostty-vt-src` patches libghostty-vt 1.0.2 to match Alacritty where
upstream differs: shrinking the alternate screen keeps the rows at the cursor; in
the default (mode 2027 off) mode, a combining mark that arrives in a later write
still reaches the screen, and keycaps keep their VS16; and the patch adds the
direct grid calls the engine uses instead of writing VT through the child's parser.

The terminal corpus (see [testing](../testing.md#terminal-byte-stream-corpus))
runs every fixture through both engines and lists each reviewed difference.

### Building

`terminal-ghostty` builds libghostty-vt with Zig through
[`tui-lipan-ghostty-vt-sys`](https://crates.io/crates/tui-lipan-ghostty-vt-sys),
from the patched release source that
[`tui-lipan-ghostty-vt-src`](https://crates.io/crates/tui-lipan-ghostty-vt-src)
vendors. A build needs:

- **Zig 0.17.x** on `PATH`, or `ZIG=/path/to/zig`. The build checks the version
  first and explains how to install it.
- On Windows MSVC, the Visual Studio C++ tools and Windows SDK, as for any MSVC
  Rust build.

No network access is needed. The first build takes about 1.5 minutes (about 10
on Windows) and is cached in `target/ghostty-vt/` (or `GHOSTTY_VT_CACHE_DIR`) for
every profile. docs.rs builds skip it.

A native build targets the build machine, including its glibc. For binaries
shipped to older Linux systems, set `GHOSTTY_VT_GLIBC=2.28`; on macOS,
`MACOSX_DEPLOYMENT_TARGET` sets the floor (default 13.0). The
`tui-lipan-ghostty-vt-sys` build script documents every variable, including
linking a system or prebuilt library, which it refuses unless that library
carries tui-lipan's patch. `GHOSTTY_VT_ALLOW_UNPATCHED=1` overrides the check, but
the engine calls functions the patch adds, so an unpatched library does not link.
