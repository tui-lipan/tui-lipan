# Snapshot / Visual Testing

The [widget coverage inventory](https://github.com/tui-lipan/tui-lipan/blob/main/tests/widget-coverage.md)
lists reviewed update, interaction, accessibility, cost and documentation checks
for every widget in the [index](widgets/index.md). Each link describes one scenario. A cost check might bound the number of
callbacks or verify that a layout is reused. See the [performance gate](perf.md#regression-gate)
for allocation and frame budgets.
Run `python3 scripts/check-widget-coverage.py Grid` to locate the exact tests
for a widget. Omit the name to check all references without running Cargo.

`TestBackend` supports headless snapshot testing via `capture_frame()`. After a `render()` (or `dispatch()` / `send_key()` which implicitly re-render), call `capture_frame()` to get a `CapturedFrame` containing the full rendered buffer as crate-owned types.

For repeated captures, keep the first frame and call `backend.capture_frame_into(&mut frame)`.
It replaces the frame, including its cursor and images, and reuses cell strings across paints
and viewport changes.

`present()` hands the same frame to a host instead, as one outside a terminal gets it: cells, damage, and images to draw rather than half blocks. See [Hosting](hosting.md).

### Plain-text snapshot with `insta`

```rust
use tui_lipan::TestBackend;
use tui_lipan::prelude::*;

struct MyWidget;

impl Component for MyWidget {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) -> () { () }
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update { Update::none() }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        Frame::new()
            .title("Panel")
            .child(Text::new("hello"))
            .into()
    }
}

#[test]
fn snapshot_my_widget() {
    let mut backend = TestBackend::new_with_viewport(
        MyWidget, Rect { x: 0, y: 0, w: 30, h: 5 },
    );
    backend.render();

    let frame = backend.capture_frame();
    insta::assert_snapshot!(frame.plain_text());
}
```

`plain_text()` returns newline-joined rows with trailing spaces trimmed - the output is stable and deterministic across runs.

`TestBackend::new` mounts and renders at 80×24. Use
`TestBackend::new_with_viewport(component, rect)` when the first render must use
another viewport. This preserves authored scroll offsets that a larger initial
viewport would clamp and gives viewport callbacks the intended initial geometry.
For explicit properties and app configuration, use
`TestBackend::new_with_app_and_viewport(app, component, props, rect)`.
`set_viewport` remains available for testing resize behavior after mounting.

### Entered text

`send_text(text)` enters text that is not a key's, as an input method commits it. See
[Hosting](hosting.md#events) for what takes it.

### Host window focus

`TestBackend` starts with host-window focus set to `true`. Use
`set_window_focused(bool) -> Result<bool>` to simulate a transition without crossterm; it returns
`false` for an unchanged value, invokes the root component's
`on_window_focus_changed`, runs its returned command, drains messages already available, and
renders when the returned update is dirty. Losing host focus also clears pointer hover (and forgets
the last pointer position) so hover styles do not stick after the cursor leaves the terminal.
Background commands remain asynchronous; call `pump()`
later to process messages they produce. `window_focused()` exposes the current simulated value.
This is independent of widget focus and `focused_key()`.

Use `has_visible_focus_within_key(key)` to check the keyboard highlight after a
click. `hovered_key()` returns the nearest key on the hovered node or its ancestors.

### Host theme and colors

`theme() -> &Theme` returns the active app-wide theme (including any `Context::set_theme` called
from `init()`). `set_host_terminal_colors(HostTerminalColors) -> Result<bool>` and
`set_host_color_scheme(ColorScheme) -> Result<bool>` simulate runtime host palette and DEC mode
2031 reports: they return `false` when unchanged, otherwise update the cache (and the app theme
when following the system theme), call `on_host_theme_changed` on mounted components, drain
messages, and re-render.

### Host window title

`host_title() -> Option<&str>` is the window title the runner would write with the last rendered
frame: the latest `Context::set_title` a render picked up, else `App::title`, else `None`. The
mount's own first render counts, so a title set from `init()` is visible as soon as construction
returns. A title set from a message handler shows up after the next `render()`.

### Host requests

`take_host_calls()` is what the app asked its [host](hosting.md#services) for since the last call,
such as a URL to open.

### Cursor trail

`cursor_trail() -> Option<CursorTrail>` is the trail the runner would draw: `App::cursor_trail`, as
changed since by `Context::set_cursor_trail`. A change made in a message handler shows up as soon as
the handler returns. Headless rendering never draws the trail itself.

`take_cursor_trail_skip() -> bool` reports whether the app called `Context::skip_cursor_trail` since
it was last asked, and clears the request, so each check sees only the requests made since the one
before.

### Per-cell style assertions

For a [custom leaf](widgets/custom.md), use `capture_frame()` to check the cells
and `capture_ui_snapshot()` to check the label and redacted value separately.

```rust
let frame = backend.capture_frame();
let cell = frame.cell(0, 0);

assert_eq!(cell.symbol, "A");
assert_eq!(cell.fg, Color::Rgb(12, 34, 56));
assert_eq!(cell.bg, Color::Rgb(90, 80, 70));
assert!(cell.modifiers.bold);
```

### Styled runs

`styled_lines()` groups each row into `Vec<(String, Style)>` runs by identical style, useful for asserting that specific text is rendered with a certain color:

```rust
let runs = &frame.styled_lines()[0];
assert_eq!(runs[0].0, "error:");
assert_eq!(runs[0].1.fg, Some(Color::Red));
```

`row_runs(y)` and `runs()` give the same grouping as `CellRun` values, for a serializer that has
to map runs back to columns. Each run carries its first column `x`, the `width` in columns it
covers, its `text`, and the cells' `fg`, `bg`, `underline_color`, and `modifiers`, underline shape
included. The runs of a row tile it exactly: a wide glyph counts two columns in its own run, and
the column it covers adds nothing, whatever that placeholder cell holds.

```rust
let runs = frame.row_runs(0);
assert_eq!(runs[0].x, 0);
assert_eq!(runs.iter().map(|run| run.width).sum::<u16>(), frame.width);
```

### Cursor capture

When a focused input widget requests cursor placement, `frame.cursor` is populated:

```rust
backend.focus_next();
backend.render();
let frame = backend.capture_frame();

let cursor = frame.cursor.expect("input should place cursor");
assert!(cursor.visible);
assert_eq!(cursor.y, 0);
```

`CursorState` also carries the cursor's `shape` (`CursorShape::Block`, `HollowBlock`,
`Underline`, or `Bar`), its own `color` if it has one, and whether it is `blinking`. A UI capture
takes them from the focused widget's caret settings and its theme, the same way the runtime sets
the hardware cursor; a `CaretShape::TerminalDefault` caret, which defers to a terminal the capture
does not have, captures as a steady block. A terminal capture takes them from the program (see
[Capturing the visible screen](widgets/terminal.md#capturing-the-visible-screen)). `to_png()`
draws the shape in the cursor's color, or in the text color under it when it has none; a block
redraws that text in the cell's background color. The ANSI serializers ignore shape, color, and
blink.

`CursorState` is `#[non_exhaustive]`: build one with `CursorState::new(x, y)`, which gives a
visible, steady block with no color, and the `visible`, `shape`, `color`, and `blinking` setters.

### Animations

`render()` recomputes the tree but does not advance time, so anything time-based
renders at its starting value. `advance(dt)` shifts the virtual clock by `dt`
and ticks animations in runner-sized steps (50 ms), which lets a test settle
time-gated UI without `thread::sleep`. It covers `Animated` transitions, smooth
scrolls, the property transitions behind `Context::transition`, overlay
`tick_at`, copy-feedback, and command-chord reveal.

`TestBackend` uses `ClockMode::Controlled`: wall sleep alone does not move this
clock or fire `Link::command_after`. Background command output can still
arrive while logical time is frozen.

```rust
backend.render();
let start = width_of(&backend, "panel");

backend.advance_frame(Duration::from_millis(25));
assert!(width_of(&backend, "panel") < start, "the panel should be shrinking");

backend.advance(Duration::from_millis(200));
assert_eq!(width_of(&backend, "panel"), 0);
```

`advance_frame(dt)` is the one-frame clamp: a single large `dt` still behaves
like one long frame, the same clamp the live runner applies. Use it to step
through intermediate states. `advance(dt)` consumes the full duration — the
equivalent of `TUI_LIPAN_SNAPSHOT_ADVANCE_MS`:

```rust
backend.send_key(ctrl_x)?;
backend.advance(Duration::from_millis(400));
let snapshot = backend.capture_ui_snapshot();
assert!(snapshot.to_markdown().contains("which-key"));
```

That is what makes a which-key panel behind `App::command_chord_reveal_delay`
visible in a capture. `Sketch::advance(dt)` is the same hook for a kept sketch.

**Virtual advancement affects tui-lipan-managed time and animation state.
Application-owned wall-clock timers and `Instant::now()` are not advanced.**

The three virtual-advance surfaces share the `RuntimeEnv` clock, but they do
not share ticker fidelity:

| Surface | API | What ticks |
|---------|-----|------------|
| Headless capture | `TUI_LIPAN_SNAPSHOT_ADVANCE_MS`, script `wait:` | The live runner's animation cycle (16 ms steps): chord reveal, tree animations, blink, spinner frames, image frames, effect scopes, overlays, message drain |
| `TestBackend` | `advance(dt)` / `advance_frame(dt)`, script `wait:` | Tree animations, ASCII sequence playback, property transitions, overlays, copy-feedback, chord reveal. Not blink, spinner frames, or image frames. Captures force the cursor visible |
| `Sketch` | `.advance(dt)` | The `TestBackend` path |

Use `TestBackend::new_with_app(App::new().motion(MotionPreference::Off), component, props)`
to assert the settled state in the first frame. In reduced and off modes, advancing
an idle clock leaves the view untouched. Call `render()` to explicitly rebuild a view
after changing shared data outside the runtime. For scheduling tests, use a controlled
`HostedApp` and check its next `Wait` after presenting a frame.

Sharing the runner ticker with `TestBackend` is not a small change: that cycle
is coupled to `AppRunner` (animation state, drag autoscroll, DevTools, image
suspension). Photographing a specific spinner or blink phase belongs on the
env-var / headless path until a later deterministic-time project.

`TestBackend::render()` does share the runner's post-reconcile cleanup: both
drop a hover on a node that is gone and prune the per-node widget caches
(read-only selections, undo history, Vim and hex state) whose node left the tree
or changed kind. A test therefore sees the same state after a rerender as the
live runner would, and a stale `NodeId` never survives into a later dispatch.

### Table coordinates

Check a cell with `Selector::point(x, y)` against the corresponding captured
frame. The [windowed table projection](automation.md#large-tables) is useful
for asserting a bounded number of nodes while scrolling large tables.

### Accessibility auditing

`TestBackend` exposes the current [`SemanticTree`](automation.md#semantic-tree)
via `semantics()` and runs an opt-in accessibility audit via
`audit_accessibility()` or `audit_accessibility_with(&AccessibilityAuditOptions)`:

```rust
use tui_lipan::{AccessibilityAuditOptions, AccessibilityFindingCode, TestBackend};

let mut backend = TestBackend::new(my_app);
backend.render();

let report = backend.audit_accessibility();
assert!(report.is_clean(), "{report}");

// Opt out of a single rule or keep only errors when needed:
let strict = backend.audit_accessibility_with(
    &AccessibilityAuditOptions::new()
        .errors_only()
        .ignore_code(AccessibilityFindingCode::UnnamedDialog),
);
assert!(!strict.has_errors(), "{strict}");
```

Each `AccessibilityFinding` identifies the node by its stable `SemanticNodeId`,
optional `AutomationId`, `SemanticRole`, and bounds. Reports never include node
values, text content, descriptions, numeric ranges, or accessible names. See
[Accessibility auditing](automation.md#accessibility-auditing) and
[Diagnostic rules](diagnostic-rules.md#accessibility-audit-rules) for the full
rule list and CLI flags (`lipan diagnose --accessibility`,
`lipan verify --accessibility`).

### Viewport resize

```rust
backend.set_viewport(Rect { x: 0, y: 0, w: 40, h: 10 });
backend.render();
let frame = backend.capture_frame();
assert_eq!(frame.width, 40);
assert_eq!(frame.height, 10);
```

### `CapturedFrame` API summary

| Method | Returns | Description |
|--------|---------|-------------|
| `plain_text()` | `String` | Full frame as trimmed plain text, `\n`-separated |
| `to_lines()` | `Vec<String>` | Same as `plain_text()` but per-row |
| `row(y)` | `&[CapturedCell]` | All cells for row `y` |
| `cell(x, y)` | `&CapturedCell` | Single cell at `(x, y)` |
| `styled_lines()` | `Vec<Vec<(String, Style)>>` | Rows grouped into style runs |
| `row_runs(y)` / `runs()` | `Vec<CellRun>` / `Vec<Vec<CellRun>>` | Style runs with their columns, tiling each row |
| `to_fixed_grid()` | `String` | Full-width rows without trailing trim (layout-faithful) |
| `to_ansi()` | `String` | ANSI styled frame (full terminal repaint prelude) |
| `to_ansi_text()` | `String` | Static ANSI document: SGR only, full-width rows, each ending in a reset and a newline |
| `to_ansi_diff(prev)` | `String` | Incremental ANSI update from a previous frame |
| `to_png(&PngOptions)` | `Result<Vec<u8>>` | PNG bytes with font-backed or bitmap rendering (`ui-snapshot-png`) |
| `visible_image_underlays()` | `Vec<Vec<Option<CapturedCell>>>` | PNG-required original cells, one row-major array per image (`ui-snapshot-png`) |

ANSI exports, row runs and PNG rendering follow the captured columns. An empty
symbol marks a continuation. UI captures also use a space after fixed-width CJK
characters. A real space after a one-column emoji keeps its own style, even when
a variation selector makes the emoji look two columns wide to Unicode width
calculations. Full and incremental ANSI repaints apply the glyph's background
to both captured columns even when the receiving terminal draws it in one.

`CapturedFrame::images` holds the pixel images drawn with the cells, such as a terminal pane's Kitty
graphics. Each `CapturedImage` has its RGBA pixels, the `area` it covers, `z_index`, and per-cell
`visible` flags (`shows(x, y)`). An opaque image or later UI surface hides lower images; translucent
images keep contributing layers visible. Image cells carry a `▀` half-block stand-in, while text
above negative-z images keeps its glyphs. `underlying_cells` preserves the original glyphs and
styles for `to_png()`, which draws negative planes beneath glyph pixels and other images above
them. `CapturedImage::new()` defaults to `z_index = 0`; frame captures fill the cell metadata.
Serializers can use `visible_image_underlays()` to omit fully occluded text while preserving PNG
replay. It uses the renderer's glyph spans, private-use icon room, image stack, and final cursor
layer. Non-block cursors keep anonymous whitespace with the original span and styles when only
those affect the output. Aspect-fitted images conservatively keep underlays because font changes
can uncover text. Image pixel buffers are unchanged; this method does not redact pixel content.
`CapturedImage::to_png()` encodes one image's own pixels, at their own size and with alpha, for a
serializer that carries images beside the cells (`ui-snapshot-png`). See
[terminal-images.md](widgets/terminal-images.md#captures).

`CapturedCell` fields: `symbol`, `fg`, `bg`, `underline_color`, `modifiers` (`CellModifiers` with bool fields `bold`, `dim`, `italic`, `reverse`, `strikethrough`, `hidden`, and `underline: Option<UnderlineStyle>`: `Single`, `Double`, `Curly`, `Dotted`, or `Dashed`). Widgets draw `Single`; a terminal pane keeps the shape its program asked for.

### Agent / design-review snapshots

`TestBackend::capture_ui_snapshot()` returns a `UiSnapshot`: rendered
`CapturedFrame` plus semantic `UiWidgetDesc` entries (widget kind, keys, rects,
focus/hover, selection, values). Use `to_markdown()` for agent-readable reports.
Enable the `ui-snapshot-json` feature for `to_json()` / `to_json_pretty()`.
Enable `ui-snapshot-png` for `to_png()` / `to_png_default()` when layout, color,
focus chrome, and visual hierarchy matter; PNG complements markdown/JSON rather
than replacing them. Both return `Result`, so an encoder failure surfaces at the
call rather than as a zero-byte file.

The PNG renderer uses antialiased real-font text by default when a system font is
available, falling back to any installed font for characters such as CJK and
emoji, with font8x8 bitmap rendering as the last resort. Glyph outlines that are
too wide for their terminal cells are fitted to the available width. See
[`PngTextRenderer`](enums.md#pngtextrenderer-ui-snapshot-png) for coverage and cost. `PngOptions` is a
crate-root import (not prelude) and can select `PngTextRenderer::Auto`, `Font`,
or `Bitmap`; `font_family` / `font_path` let captures use system or Nerd Fonts.
Force `Bitmap` for deterministic coarse cell output and fallback-style reviews.

```rust
use tui_lipan::TestBackend;

let mut backend = TestBackend::new(MyApp);
backend.set_viewport(Rect { x: 0, y: 0, w: 80, h: 24 });
backend.render();

let snapshot = backend.capture_ui_snapshot();
println!("{}", snapshot.to_markdown());

#[cfg(feature = "ui-snapshot-png")]
std::fs::write("/tmp/ui-snapshot.png", snapshot.to_png_default()?)?;
```

For design review captures, prefer fit-to-content margin helpers so flex space is visible without hand-tuning a viewport. The recommended default margin is `(20, 8)`:

```rust
use tui_lipan::UiSnapshotOptions;

let snapshot = backend.capture_ui_snapshot_with_margin(
    20,
    8,
    &UiSnapshotOptions::default(),
);
```

`capture_frame_with_margin(20, 8)` provides the same fit-to-content viewport behavior when you only need the rendered `CapturedFrame`.

**Live apps:** snapshot export is **queued until after the next paint** (not synchronous from `update()`). A file or slot request replaces any earlier pending one; `request_ui_snapshot(callback)` callbacks accumulate instead, and every one registered before the paint receives that paint's snapshot. Requests schedule a repaint so idle apps still deliver. File routing follows the path extension: `.md` writes markdown, `.json` writes JSON with `ui-snapshot-json`, and `.png` writes the current viewport as PNG with `ui-snapshot-png`.

```rust
use tui_lipan::UiSnapshotSlot;

// Store the slot in component state:
struct State {
    slot: UiSnapshotSlot,
}

// In update():
ctx.request_ui_snapshot_to("ui-snapshot.md");
ctx.request_ui_snapshot_to_slot(&ctx.state.slot);

// Later (next tick / handler):
if let Some(snap) = ctx.state.slot.take() {
    // use snap
}
```

To act on the snapshot as soon as it exists, pass a callback instead of polling a slot. It runs after the paint, and the message it sends is handled without waiting for further input:

```rust
// In update():
ctx.request_ui_snapshot(ctx.link().callback(Msg::Captured));

// Msg::Captured(snapshot) then arrives through update() like any other message.
```

`TestBackend` serves pending requests the same way: `render()` delivers them, and `pump()` renders when one is pending and then handles the messages its callbacks sent.

See `examples/ui_snapshot.rs`.

### Observing every painted frame

A snapshot request forces a paint, which is wrong for a screen recorder: the recorder would
cause the frames it records. `ctx.observe_painted_frames(callback)` is the passive
counterpart. It calls `callback` with a `PaintedFrame` after every paint the app makes anyway,
until the returned `PaintSubscription` is dropped (or `unsubscribe()` is called):

```rust
use tui_lipan::{PaintSubscription, PaintedFrame};

struct State {
    recorder: Option<PaintSubscription>,
}

// In update(), to start:
ctx.state.recorder = Some(ctx.observe_painted_frames(ctx.link().callback(Msg::Painted)));

// Handling Msg::Painted(painted): hand `painted.frame` to a writer, and change no view state.
Msg::Painted(painted) => {
    let _ = writer_tx.send((painted.painted_at, painted.frame));
    Update::none()
}

// To stop:
ctx.state.recorder = None;
```

- **Passive.** Subscribing requests no render, and an idle app delivers nothing. Consecutive
  frames can be identical, because a paint does not always change what is visible; compare
  frames (`CapturedFrame` implements `PartialEq`) if you only want changes.
- **What was on screen.** The frame is drawn again off-screen from the render state of the
  paint itself: cursor blink phase, effect phase, contrast policy, read-only selections, copy
  feedback, hover suppression, and drag previews all match. Images follow the usual capture
  rule: pixels in `CapturedFrame::images`, with half-block stand-ins in the cells, since a
  terminal image protocol has no cell form.
- **One capture per paint.** Every subscriber of a paint shares one `Arc<CapturedFrame>`. The
  frame is `Send`, so it can move to a writer thread without a copy. With no subscriber the
  runtime captures and allocates nothing.
- **Unsubscribing is immediate.** A subscription dropped by another subscriber's callback
  during a delivery does not receive that frame.
- **Throttle on your side.** Each delivered paint costs one headless render. A recorder that
  keeps at most N frames per second still receives every paint and drops the rest.
- **No feedback loop.** The callback's message is handled without waiting for input. Return
  `Update::none()` from that handler unless the view really changed, or every frame will paint
  the next one.
- **Frames only.** `PaintedFrame` has the frame, the runtime-clock `painted_at` (which follows
  `TestBackend::advance` and automation's controlled clock), and a `sequence` number counting
  delivered paints. For the semantic widget tree, ask for it with `request_ui_snapshot`.

Served by the native runner and `TestBackend`, where every `render()` counts as a paint.

### Headless snapshots from the environment

To compare focus, content and geometry across interactions, use
[semantic snapshots](semantic-diff.md) from the debugger. The environment
capture below writes a different JSON format.

Set `TUI_LIPAN_SNAPSHOT` and `AppRunner::run()` renders one frame off-screen,
writes the artifact, and returns - without entering raw mode or opening a
terminal. This captures an existing app or example without editing its source,
and works where there is no tty (CI runners, agent sessions).

```sh
TUI_LIPAN_SNAPSHOT=/tmp/app.png cargo run --example todo --features ui-snapshot-png
```

| Variable | Default | Effect |
|----------|---------|--------|
| `TUI_LIPAN_SNAPSHOT` | unset | Output path; setting it enables headless mode. Format routed by extension |
| `TUI_LIPAN_SNAPSHOT_VIEWPORT` | `100x30` | Layout viewport, `WIDTHxHEIGHT` |
| `TUI_LIPAN_SNAPSHOT_VIEWPORTS` | unset | Comma-separated viewport list, e.g. `80x24,120x30`. Writes suffixed files (`app-80x24.png`, …). Wins over `_VIEWPORT`. A malformed entry fails the run |
| `TUI_LIPAN_SNAPSHOT_FRAMES` | `1` | Render/message passes before capture; raise when `init()` starts work |
| `TUI_LIPAN_SNAPSHOT_FOCUS` | `0` | Focus advances before capture, for visible focus chrome |
| `TUI_LIPAN_SNAPSHOT_KEYS` | unset | Comma-separated key script dispatched before capture, e.g. `tab,tab,enter` |
| `TUI_LIPAN_SNAPSHOT_SCRIPT` | unset | Full action script (see below); takes precedence over `_KEYS` |
| `TUI_LIPAN_SNAPSHOT_ADVANCE_MS` | `0` | Virtual-clock advance before capture, ticking animations to quiescence and firing `Link::command_after` timers. Use this for a which-key panel behind `command_chord_reveal_delay`, a settled transition, or a spinner mid-spin |
| `TUI_LIPAN_SNAPSHOT_SETTLE_MS` | `0` | **Real** time to wait before the action script, pumping messages, so asynchronous work can land. Use this when content arrives from a spawned process, a socket, or a background thread — a virtual clock cannot make another thread finish |
| `TUI_LIPAN_SNAPSHOT_DIAGNOSTIC` | unset | `1` captures with `UiSnapshotOptions::diagnostic()` |

`TUI_LIPAN_SNAPSHOT_KEYS` uses ordinary keybinding syntax (`ctrl+n`, `esc`,
`f12`), the same spelling as keymaps. Each key is dispatched, its messages
drained, and the tree re-rendered before the next one - the same sequence as the
event loop - so typed text accumulates instead of collapsing to its last
character. This is how states behind a keystroke are captured without a harness:

```sh
TUI_LIPAN_SNAPSHOT=/tmp/modal.png TUI_LIPAN_SNAPSHOT_KEYS="tab,enter" cargo snap myapp
```

Framework-level bindings work too, so with the `devtools` feature the panel can
be captured over any app without touching its source:

```sh
TUI_LIPAN_SNAPSHOT=/tmp/devtools.png TUI_LIPAN_SNAPSHOT_KEYS="f12" cargo snap myapp
```

Time-gated chrome needs a clock, not more frames. `TUI_LIPAN_SNAPSHOT_FRAMES`
renders back to back with no wall clock, so a which-key panel behind
`App::command_chord_reveal_delay(300ms)` never appears. Advance virtual time
instead:

```sh
TUI_LIPAN_SNAPSHOT=/tmp/which-key.png \
TUI_LIPAN_SNAPSHOT_KEYS="ctrl+a" \
TUI_LIPAN_SNAPSHOT_ADVANCE_MS=400 \
cargo snap myapp
```

Several breakpoints in one run:

```sh
TUI_LIPAN_SNAPSHOT=/tmp/app.png \
TUI_LIPAN_SNAPSHOT_VIEWPORTS=80x24,120x30,160x40 \
cargo snap myapp
```

writes `/tmp/app-80x24.png`, `/tmp/app-120x30.png`, and `/tmp/app-160x40.png`.
`TUI_LIPAN_SNAPSHOT_VIEWPORT` still writes to the exact path when `_VIEWPORTS`
is unset. A malformed size fails the run rather than being skipped, because a
dropped breakpoint in a screenshot matrix is easy to miss.

An unparseable script fails the run rather than being skipped, because a dropped
keystroke silently captures the wrong state.

Headless runs still execute application code. For apps that store user data in
XDG directories, redirect those directories in the child process. Check for
other storage locations before running the app. This example assumes a direct
`tui-lipan` dependency and a binary named `myapp`.

```sh
cargo build --features tui-lipan/ui-snapshot-png
out=$(mktemp -d)
mkdir -m 700 "$out/config" "$out/state" "$out/cache" "$out/data" "$out/run"
env XDG_CONFIG_HOME="$out/config" XDG_STATE_HOME="$out/state" XDG_CACHE_HOME="$out/cache" \
    XDG_DATA_HOME="$out/data" XDG_RUNTIME_DIR="$out/run" \
    TUI_LIPAN_SNAPSHOT="$out/out.png" ./target/debug/myapp
```

Run the built binary directly so build tools keep access to their own config
and trust stores. Avoid changing process-wide environment variables in parallel
tests.

Format follows the path extension, matching `request_ui_snapshot_to`: `.json`
with `ui-snapshot-json`, `.png` with `ui-snapshot-png`, markdown otherwise.

### Terminal recordings

A recording is text, not video: an asciinema cast v2 file is a JSON header plus
one `[time, "o", data]` line per output chunk, and `CapturedFrame::to_ansi_diff`
already produces that `data`. A few seconds of a real app is typically smaller
than a single PNG frame of it, and the result scrubs, selects as text, and plays
in a browser.

Recording needs **no feature flag and no extra dependency** - the cast JSON is
written directly, so it works in any build.

```sh
TUI_LIPAN_RECORD=/tmp/demo.cast TUI_LIPAN_RECORD_KEYS="tab,enter" cargo run --example todo
```

| Variable | Default | Effect |
|----------|---------|--------|
| `TUI_LIPAN_RECORD` | unset | Output path; setting it enables headless recording |
| `TUI_LIPAN_RECORD_VIEWPORT` | `100x30` | Recorded terminal size, `WIDTHxHEIGHT` |
| `TUI_LIPAN_RECORD_FPS` | `30` | Capture rate |
| `TUI_LIPAN_RECORD_KEYS` | unset | Key script to play, e.g. `tab,tab,enter` |
| `TUI_LIPAN_RECORD_KEY_DELAY_MS` | `400` | Pause after each key, so a viewer can follow |
| `TUI_LIPAN_RECORD_SETTLE_MS` | `1200` | Hold on the final frame |
| `TUI_LIPAN_RECORD_FRAMES` | unset | Directory for truecolor PNG frames (needs `ui-snapshot-png`) |
| `TUI_LIPAN_RECORD_SCRIPT` | unset | Full action script (see below); takes precedence over `_KEYS` |

In code, `Recording` mirrors `Sketch`:

```rust
use tui_lipan::Recording;

Recording::view("demo", login_screen)   // or Recording::component(...)
    .viewport(100, 30)
    .keys("tab,enter")
    .fps(30)
    .write("docs/demo.cast")?;
```

| Method | Effect |
|--------|--------|
| `Recording::view(title, fn)` | Record a plain `Fn() -> Element` |
| `Recording::component(title, c)` | Record a `Component` with default properties |
| `viewport(w, h)` | Recorded terminal size |
| `fps(n)` | Capture rate |
| `keys(script)` | Key script to play |
| `key_delay(duration)` | Pause after each key |
| `settle(duration)` | Hold on the final frame |
| `png_options(opts)` | Rendering options for frame export |
| `quiet(b)` | Suppress the written-path line |
| `record()` | Return a `CastRecording` without writing |
| `write(path)` | Write the cast; returns the path |
| `write_frames(dir)` | Write one truecolor PNG per frame; returns the paths |

**Timing is a synthetic fixed step.** The recorder advances a clock in `1/fps`
increments and ticks animations by the same amount, so the same view and script
always produce identical bytes - a committed recording stays diffable, and
animations are captured at full rate. The trade is that work depending on real
elapsed time (a PTY child's output, a network response) does not arrive on a
synthetic clock: recordings capture an app's own rendering, not a live session.

Identical frames are dropped, so a still stretch costs nothing. Because that
would otherwise end the file at the last visible change, the recorder writes a
final zero-length event to hold the closing frame for the intended duration
(`CastRecording::mark_time`).

#### Building a cast yourself

`Recording` writes a `CastRecording`, and an application that captures its own frames can build
one directly, such as to export frames it recorded some other way:

| Method | Effect |
|--------|--------|
| `CastRecording::new(w, h)` | Start a cast whose terminal is `w` x `h` cells |
| `title(t)` | Title in the header |
| `push_frame(t, &frame)` | Draw a `CapturedFrame` at `t` seconds, as a diff against the previous one |
| `push_output(t, data)` | Write raw terminal output |
| `push_resize(t, w, h)` | Change the terminal size (`"r"` event) |
| `push_marker(t, label)` | Add a marker players list as a point to jump to (`"m"` event) |
| `mark_time(t)` | Hold the last frame until `t` |
| `to_cast()`, `write(path)` | The cast as text, or written to a file |

A frame whose size differs from the terminal's resizes it first: `push_frame` writes the resize
event and a full repaint, so a recording of a window that grows or shrinks plays back at each size.
The header keeps the size the cast started at. Call `push_resize` yourself only alongside
`push_output`. Either one leaves the screen in a state the last frame no longer describes, so the
next `push_frame` resizes back if needed and repaints the whole screen.

### Choosing an output format

| Format | Size (7s demo) | Best for | Cost |
|--------|----------------|----------|------|
| `.cast` | **9 KB** | Docs sites, PR links, committing to the repo | Needs a player |
| `.mp4` via GIF | 26 KB | Slack, quick shares | 256-colour quantisation |
| `.gif` | 44 KB | READMEs - auto-plays inline with no player | 256 colours, largest |
| `.mp4` truecolor | 55 KB | Marketing, high-DPI, real colour fidelity | Needs frame export + ffmpeg |

Sizes are from the same recording of `examples/todo`; a busier UI widens the gap
in the cast's favour, since it transmits only changed cells while video re-encodes
whole frames.

Start with `.cast`. Reach for video only when the destination cannot play one.

#### GIF

[`agg`](https://github.com/asciinema/agg) converts a cast:

```sh
agg --theme dracula --idle-time-limit 1 --speed 1.5 demo.cast demo.gif
```

`--idle-time-limit` is the biggest size win - it caps dead air between keystrokes.
Themes: `asciinema`, `dracula`, `github-dark`, `github-light`, `kanagawa`,
`monokai`, `nord`, `solarized-dark`, `solarized-light`, `gruvbox-dark`.

#### MP4, the quick way

```sh
ffmpeg -i demo.gif -pix_fmt yuv420p -movflags +faststart \
       -vf "scale=trunc(iw/2)*2:trunc(ih/2)*2" demo.mp4
```

Both filters earn their place: `yuv420p` is what makes the file play in browsers
and chat clients, and the `scale` filter forces even dimensions, which H.264
requires - without it an odd-sized terminal fails to encode.

This route inherits GIF's 256-colour palette. For a flat theme that is invisible;
for gradients it bands.

#### MP4, truecolor

Export PNG frames instead, skipping GIF entirely:

```sh
TUI_LIPAN_RECORD=demo.cast TUI_LIPAN_RECORD_FRAMES=frames \
  cargo run --features ui-snapshot-png --example todo

ffmpeg -framerate 30 -i frames/frame_%05d.png \
       -pix_fmt yuv420p -movflags +faststart demo.mp4
```

`write_frames` and `TUI_LIPAN_RECORD_FRAMES` print that exact `ffmpeg` line with
the right paths and frame rate filled in, so it can be pasted straight back.

Frames are written at a **constant rate**, one per `1/fps` tick including
unchanged ones, because an encoder reconstructs timing from a numbered sequence.
That costs disk: a 7-second capture at 30fps is ~200 files and ~19 MB. They are
an intermediate - delete them after encoding. Unchanged frames reuse the previous
encode rather than paying for it twice.

Raise `PngOptions::scale` (via `Recording::png_options`) for a higher-resolution
video; the default 2x gives 16x32 pixels per cell.

```rust
use tui_lipan::Recording;

Recording::view("demo", view)
    .viewport(90, 26)
    .keys("tab,enter")
    .write_frames("target/recordings/frames")?;
```

### Persistent automation sessions

`App::automation(component, options)` mounts one persistent headless session.
Operations preserve component state and commit a coherent viewport, semantic
tree, and frame generation after each step.

```rust
use tui_lipan::{AutomationOptions, AutomationStep, Selector, WaitCondition};

let mut session = App::new().automation(
    MyApp,
    AutomationOptions::default().viewport(100, 30),
)?;
session.execute(AutomationStep::click(Selector::id("add")))?;
session.wait_for(
    WaitCondition::exists(Selector::id("editor")),
    Duration::from_secs(1),
)?;
let snapshot = session.snapshot();
# Ok::<(), tui_lipan::AutomationError>(())
```

Controlled mode is the default. Wall sleep does not move its logical clock;
`AutomationStep::advance(...)` deterministically fires due framework timers.
`drain_ready()` reaches a fixed point at the current logical time.
`wait_for_idle(timeout, quiet_window)` waits for bounded quiescence and reports
queued messages, timers, and runtime-owned commands. Commands count as active
while their closure runs. For a thread or future that outlives that closure,
create a `CommandLink::busy()` guard before handing off the work and move the
guard into it. `IdleReport::tracked_commands` includes each live guard, and
dropping the guard wakes the session to recheck idleness.

Checkpoint sinks are configured in `AutomationOptions`. A checkpoint may commit
semantic Markdown or JSON, PNG, an in-memory recording marker, and a baseline
comparison for the same generation. Unsupported feature-gated formats fail
before any destination file is created.

### Record native input

Use [lipan record and replay](automation.md#verify-and-replay-scenarios) to
capture a flow and add assertions. The same format works directly with the runner.

To reproduce a problem, enable `ui-snapshot-json` and set
`TUI_LIPAN_RECORD_INPUT` on a native fullscreen app. Give each run a new file
in a private directory. For example, type a task, add it and exit Todo normally.

```sh
out=$(mktemp -d)
TUI_LIPAN_RECORD_INPUT="$out/todo.json" cargo run --example todo --features ui-snapshot-json
```

The runner reserves the file on startup (mode `0600` on Unix) and writes
the scenario on normal exit. The input that requests exit is omitted so you
can inspect the last screen during replay. A scenario contains the initial
viewport and up to 4096 steps in order. At the limit the app keeps running.
If more input arrives, the recorder saves the captured prefix on exit with
`"truncated": true`. The CLI reports a nonzero status and refuses to replay
it until you review the steps and remove that flag.

Each `act` uses the action script
syntax below. This example enters a capital letter and a semicolon.

```json
{"version":1,"viewport":"80x24","steps":[{"act":"type:A"},{"act":"key:semicolon"}]}
```

The recorder captures key presses and repeats, cell clicks, hover positions,
vertical wheel steps, left drag endpoints and resizes. It groups rapid pointer
motion. Pauses of at least 200 ms become logical waits capped at two seconds.
Replace timing guesses with `wait-for` when a specific change matters.

**Use synthetic data.** Ordinary keystrokes, including unbracketed pasted
characters, go into the file. The recorder replaces keystrokes in masked
fields, terminal widgets and sensitive or semantically hidden subtrees with
`{"redacted":true}`. It also withholds bracketed paste, framework paste
shortcuts and pointer pastes, committed input-method text and unsupported gestures such as
modified clicks. Replace these markers with safe actions before replay.
Review the file before sharing it.

### Action scripts

A key script can only type. An action script can also click, hover, focus,
scroll, drag, and wait - enough to reach a modal behind a button or a row behind
a scroll.

```sh
TUI_LIPAN_SNAPSHOT=/tmp/after.png \
TUI_LIPAN_SNAPSHOT_SCRIPT="focus:#draft; type:buy milk; click:#add; wait:200" \
  cargo run --example todo --features ui-snapshot-png
```

Steps are separated by `;` or newlines.

| Step | Effect |
|------|--------|
| `key:ctrl+n` | One key event, in keybinding syntax |
| `repeat:ctrl+n` | One auto-repeat of a held key. A single literal character keeps its case. |
| `type:hello world` | Literal text, one key event per character |
| `click:#submit` | Left click the centre of the widget with automation ID `submit` |
| `click:12,7` | Click the widget identified by a cell |
| `click:cell:12,7` | Click this exact cell, including empty space |
| `rclick:` / `mclick:` | Right / middle click |
| `hover:#sidebar` | Move the pointer over a widget |
| `focus:#email` | Focus a widget directly |
| `focus:next` / `focus:prev` | Move focus one step |
| `scroll:#list,down` | Scroll over a widget (`up` / `down`) |
| `scroll:down` | Scroll at the current pointer position |
| `drag:#card>#column` | Press, move, release |
| `wait:500` | Advance the clock 500ms, ticking animations and firing `Link::command_after` timers |
| `sleep:500` | Wait 500ms of **real** time, pumping messages, so asynchronous work can land |

`wait:` is instant and deterministic — reach for it first. `sleep:` really does spend the wall time,
and is only the answer when what you are waiting on is another thread: a spawned process, a socket
read, a background task. `TUI_LIPAN_SNAPSHOT_SETTLE_MS` covers the common case of "let the app finish
starting" before the script runs; `sleep:` is for waiting *between* actions, which is also why the
settle deliberately does not run again afterwards — that would finish every animation the script had
just started and make a mid-animation capture impossible.

**Target widgets by automation ID, not by coordinate.** `#submit` resolves through the
current tree to that widget's rect and clicks its centre, so it survives the
widget moving and **fails loudly** when the ID is absent:

```
Error: no widget with automation ID `does-not-exist` is rendered
```

Native recordings use `cell:col,row` targets for clicks, hovers, scrolls and
both ends of a drag. These send pointer events at the exact position and
reject points outside the viewport. A layout change can turn
`click:cell:42,7` into a click on empty space while the script still succeeds.
Use an ID for tests meant to survive layout changes.

Give widgets stable IDs (`.automation_id("add")`) to make them scriptable.
Reconciliation `.key(...)` remains sibling-scoped and is never used as an
automation fallback.

In code, `Recording::script(...)` takes the same syntax, and `Recording::keys(...)`
remains the shorthand for the typing-only case.

For a control with a stable automation ID, use the [debugger](debugger.md)
with `--features tui-lipan/devtools` to locate the ID in the app's Rust source.

### Live control channel

The commands below give a trusted developer full control. An app using
[`App::mcp`](automation.md#live-mcp) restricts the whole socket. Its `hello`
reply contains `"mcp":1`, and only the restricted tools, ping and transport
cancellation are available. Run `cargo test --features mcp --test mcp_stdio`
on Unix to exercise both modes with separate app and stdio processes.

`TUI_LIPAN_CONTROL=<path>` makes a running app listen on a Unix socket, so an
agent can inspect and drive a live TUI the way a browser tool drives a page:
snapshot, pick a widget by automation ID, act, look again.

```sh
out=$(mktemp -d)
TUI_LIPAN_CONTROL="$out/app.sock" cargo run --example todo
```

Add `TUI_LIPAN_AUTOMATION_HEADLESS=1` to run the same control loop off-screen
without opening a terminal. The headless clock is controlled. Use `wait:` or
`advance:` operations to move it.

Requests are bounded, versioned lines:

```text
tui-lipan/1 <request-id> <deadline-ms> <command>\n
```

| Command | Reply |
|---------|-------|
| `hello` | Protocol limits and build capabilities |
| `ping` | `pong` |
| `keys` | Newline-separated automation IDs currently rendered |
| `snapshot` | Semantic Markdown [snapshot](automation.md#snapshot-formats) |
| `snapshot json` | Semantic JSON snapshot (needs `ui-snapshot-json`) |
| `snapshot png` | Returns PNG bytes (needs `ui-snapshot-png`) |
| `snapshot png-bitmap` | Returns PNG bytes with the built-in bitmap font for [up to 65,536 cells](automation.md#compare-screenshots) (needs `ui-snapshot-png`) |
| `act <script>` | Runs typed operations; returns checkpoint paths when requested |
| `highlight <automation-id>` | Outlines a widget; replies with the resolved rect |
| `highlight <col>,<row>` | Outlines the smallest widget covering a cell |
| `highlight clear` | Removes the outline |
| `cancel <request-id>` | Cooperatively cancels an active request |
| `quit` | Asks the app to exit |

Replies are a status line plus exactly that many bytes:

```text
tui-lipan/1 <request-id> ok - <byte-length>\n<payload>
tui-lipan/1 <request-id> err <code> <byte-length>\n<message>
```

Request lines are limited to 64 KiB, replies to 16 MiB, IDs to 64 safe ASCII
characters, and deadlines to 60 seconds. Expired or cancelled requests are
rejected before the next operation mutates the UI. Length prefixing keeps
payloads newline- and binary-safe. `keys` is the index of what `act` can target.

Scripts target `#automation-id`, `@role`, `@role=Accessible name`, or
`text~substring`. Persistent operations include `resize:120x40`, `drain`,
`checkpoint:name`, and `wait-for:exists,#id,1000`.

A wait is `wait-for:PREDICATE,SELECTOR,MILLISECONDS`. Every
[`WaitCondition`](automation.md#wait-conditions) has a spelling:

| Predicate | Waits until |
|-----------|-------------|
| `exists` / `missing` | The selector has, or has no, match |
| `in-view` | The one match intersects the viewport |
| `focused` | The one match holds focus |
| `enabled` / `disabled` | The one match is enabled, or is not |
| `selected` / `selected=false` | The one match has that selection state |
| `value=ready` | The one match's safe value is exactly `ready` |
| `text=Connected` | A match's safe text contains `Connected` |
| `count=3` | The selector resolves to exactly three nodes |

A predicate's value rides inside the first field so the three comma-separated
fields stay fixed, which is what keeps a comma-bearing selector - a `12,7` point
or a `text~a, b` needle - parsable. A value cannot itself contain a comma.

`highlight` tints a widget over the finished frame, magenta behind text that stays
readable. It does not depend on the widget styling itself for hover or focus, so it
marks anything - including widgets with no interactive styling at all. The tint
reaches captures as well as the live paint, so `snapshot png` shows what the
operator sees.

Cell targeting resolves to the **smallest** widget covering that cell rather than
the topmost, which lands on the leaf a user would say they are pointing at
instead of the panel containing it. That is how unkeyed widgets stay
inspectable.

**Notes:**

- Unix only. The socket is created `0600`, because anything that can reach it can
  type into your application. Do not place it on a shared filesystem.
- `AF_UNIX` paths are limited to about 100 bytes; a long path fails to bind.
- Client connections may overlap, but the UI thread executes operations against
  one shared session.
- Runtime state stays single-threaded: the listener thread queues requests and
  the event loop answers them, the same pattern the terminal reader uses.

### Design sketches

`Sketch` renders a view at one or more viewports and writes every artifact in a
single call, so a design capture is small enough to keep in the repository
instead of being written and deleted:

```rust
use tui_lipan::{Result, Sketch};

Sketch::view("login", login_screen)   // any Fn() -> Element
    .viewport(80, 24)
    .fit(20, 8)                       // content minimum + margin
    .focus_next(1)                    // visible focus chrome
    .write()?;
```

| Method | Effect |
|--------|--------|
| `Sketch::view(name, fn)` | Sketch a plain `Fn() -> Element` (mounted through `Mockup`) |
| `Sketch::component(name, c)` | Sketch a `Component` with default properties |
| `viewport(w, h)` | Capture at an exact size; repeat for breakpoints |
| `fit(margin_w, margin_h)` | Capture at content minimum size plus margin |
| `focus_next(n)` | Advance focus `n` times before capturing |
| `options(opts)` | Describe options, e.g. `UiSnapshotOptions::diagnostic()` |
| `keys(script)` | Dispatch a key script before capturing, e.g. `"tab,enter"` |
| `advance(dt)` | Advance the virtual clock by `dt` before capturing, ticking animations |
| `markdown(b)` / `png(b)` / `json(b)` | Toggle formats; markdown and PNG default on |
| `dir(path)` | Output directory override |
| `baseline(dir)` | Compare each capture against a stored baseline image |
| `tolerance(ratio)` | Max fraction of differing pixels still counted as a match (default `0.0`) |
| `quiet(b)` | Suppress printing written paths |
| `write()` | Run every pass; returns `Result<Vec<PathBuf>>` |
| `check()` | Run and return `Vec<BaselineComparison>` |
| `assert_baseline()` | Run and fail if any capture regressed |

With no explicit viewport, `Sketch` captures `80x24` plus a fit-to-content pass -
the pairing that exposes flex-distribution bugs a single viewport hides. Output
defaults to `target/ui-sketches/` (override with `TUI_LIPAN_SKETCH_DIR`), so
sketches need no `.gitignore` entry.

Keep sketches in `examples/sketches/`; see that directory's `main.rs` for how new
ones register without a `Cargo.toml` change.

### Visual regression baselines

For a running app, [compare screenshots in a scenario](automation.md#compare-screenshots)
with `lipan verify` or `lipan replay`. Those commands require an explicit
`--update-baselines` even on the first run. For existing PNG bytes,
`BaselineOutcome::compare_png` compares RGB pixels and writes a diff to the
supplied path when the difference exceeds the specified tolerance.

A kept sketch only protects against regressions if something notices when the
picture changes. `baseline(dir)` stores one PNG per capture, compares the next
render against it pixel by pixel, and writes a highlighted `*.diff.png` beside
any baseline that changed - unchanged pixels dimmed for context, changed pixels
in magenta.

```rust
use tui_lipan::Sketch;

#[test]
fn login_screen_has_not_drifted() -> Result<()> {
    Sketch::view("login", login_screen)
        .viewport(80, 24)
        .baseline("tests/ui-baselines")
        .assert_baseline()
}
```

Apps that need real state use the same affordance on `TestBackend` (or on the
`UiSnapshot` that `capture_ui_snapshot()` returns):

```rust
use tui_lipan::TestBackend;

#[test]
fn dashboard_has_not_drifted() -> Result<()> {
    let mut backend = TestBackend::new(Dashboard);
    backend.set_viewport(Rect { x: 0, y: 0, w: 80, h: 24 });
    backend.render();

    backend
        .baseline("tests/ui-baselines")
        .name("dashboard-80x24")
        .assert_baseline()
}
```

The first run records baselines and passes. Later runs fail with every changed
capture listed at once, each naming its diff image. Accept new output with:

```sh
TUI_LIPAN_UPDATE_BASELINES=1 cargo test
```

**Baseline captures force `PngTextRenderer::Bitmap`.** The default `Auto`
renderer picks whichever system font it discovers, so the same UI produces
different pixels on CI than on a laptop and comparison becomes meaningless. The
built-in bitmap font ships with the crate, so it renders identically everywhere.
Font-rendered artifacts are still written for human review - they are simply not
what gets compared.

`BaselineOutcome` distinguishes `Created` (first run, not a failure), `Match`,
`Updated`, `Changed` (with pixel counts, ratio, and diff path), and `SizeChanged`
(dimensions differ, so pixels cannot be compared). `is_regression()` is the
single check for whether an outcome should fail a build.

Prefer removing nondeterminism over raising `tolerance`; a tolerance that hides
a real change is worse than no baseline.

---

## Check Windows development reloads

From the checkout on Windows, run
`cargo test -p lipan-cli --test dev_conpty -- --ignored`. This is the Windows
CI check for [development reloads](quick-start.md#reload-a-running-app).
It builds a disposable copy of the draft example under ConPTY, edits the
source twice and checks the text, screen transitions and console modes.
It also exercises a replacement that exits before mounting.

To check the Windows Terminal frontend, run
`cargo run -p lipan-cli -- dev --example dev_reload` in a fresh tab. Enter a
draft, shorten the footer in `examples/dev_reload.rs` and save twice with
different labels. Confirm that the old suffix disappears, the draft stays
visible and the shell appears only after pressing Esc.

## Tab drag benchmarks

`cargo bench --bench tab_drop_target` measures repeated held-drag target lookup with zero,
1,000, and 10,000 unrelated nodes, both with and without panel-body drop registration. It warms
the rendered-tree cache and excludes setup and reconciliation from the timed loop. Use it to
check that unrelated subtree size does not add registration-discovery work to each mouse move.

`TestBackend::pointer_shape_at(x, y)` resolves a mouse pointer without sending input or changing
focus. Render after a view change before querying it. Live terminal requests are read directly,
so this also checks updates that arrive without a layout or cell repaint.

`TestBackend::pointer_shape()` resolves the current mouse pointer with active drag capture,
window focus, and mouse-capture preferences included. Use `send_mouse` to exercise a real gesture;
`pointer_shape_at(x, y)` remains a hover-only query without changing input state. Both queries respect
the runtime policy set with `Context::set_pointer_mode`; Disabled returns `None`.

### Terminal byte-stream corpus

Run `cargo test --features terminal --test widget_behavior_suite terminal_corpus`
to replay the corpus with lipan-vt and test seeded byte splits.
After reviewing an intentional output change, prefix that command with
`TUI_LIPAN_BLESS_TERMINAL_CORPUS=1` to regenerate the goldens.

Each fixture in `tests/fixtures/terminal-corpus/` has a raw `.vt` stream, a `.toml`
with dimensions and source, and a `.native.json` golden. Optional `[[ops]]`
entries write a half-open `bytes` range, resize, scroll, or dump. No operations means
write the whole stream, then dump. Compact dumps retain dimensions and all
non-default state while omitting trailing default blank rows and default style
ranges. The fixture README documents the cell representation.

Use `scripts/capture-terminal-corpus --check` for stream size and privacy checks,
also run by `./scripts/check-format`. Recording new program streams requires the
programs named by the capture script and must be reviewed before blessing.

See [Native terminal readiness](native-terminal-readiness.md) for historical
qualification results and the malformed-input sweep.

Run `cargo test --lib --features terminal-images widgets::terminal::pty::native_tests`
to exercise a real shell, key input, paste, resize and exit. The reconnect case
keeps the PTY server running between two separate client processes on a private
loopback port. A fresh client restores detached output from replay, verifies
Kitty image pixels and placement, and continues typing into the same shell.
On Unix the image travels through the shell's PTY. On Windows the test feeds
the graphics command directly to the server's VT parser because ConPTY can
translate the shell's output. This covers Windows image replay across the
connection without assuming transparent graphics passthrough from PowerShell.

The `terminal_corpus_native` test checks the recorded output, including
device replies. Run the mode 2027 (grapheme clustering) checks with
`cargo test --all-features --lib screen::graphemes -- --nocapture --test-threads=1`.
These tests cover cluster text, cell widths, cursor positions, wrapping, byte-at-a-time
input, reset defaults, and `unicode-width`-based placement with clustering off and on.
Byte-at-a-time input must produce exactly what one write produces.
