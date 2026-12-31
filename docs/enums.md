# Enum & Type Reference

Quick reference for all public enums and types used in widget props and API calls.

> **Convention**: When a prop table shows a type like `ButtonVariant`, look it up here.

---

## Automation

| Type | Variants / purpose |
|------|--------------------|
| `McpDecision` | `Allow`, `Deny` (default), `RequireApproval` for one [MCP action](automation.md#live-mcp) on Unix with `mcp` |
| `ClockMode` | `Realtime`, `Controlled` (default) |
| `SemanticRole` | Stable roles such as `Button`, `TextBox`, `SpinButton`, `Dialog`, `List`, `Tree`, and `Terminal` |
| `SemanticChecked` | `False`, `True`, `Mixed` |
| `UiWidgetKind::CustomWidget` | Snapshot kind of a [custom leaf](widgets/custom.md) |
| `SemanticAction` | `Click`, `Focus`, `SetValue`, `Toggle`, `Scroll`, `Drag`, `Expand`, `Collapse`, `Increment`, `Decrement`, `SetTextSelection` |
| `ValueSensitivity` | `Public`, `Sensitive`, `Masked` |
| `Selector` | Explicit `Id`, `Role`, `TextContains`, or unstable `Point` strategy |
| `WaitCondition` | `Exists`, `Missing`, `InView`, `Focused`, `Enabled`, `Selected`, `ValueEquals`, `TextContains`, `Count` |
| `CheckpointSink` | `Markdown`, `Json`, `Png`, `RecordingMarker`, `Baseline` |
| `CheckpointBaseline` | `Created`, `Matched { ratio }`, `Updated` |

`AutomationStep` is intentionally opaque; construct operations with methods such
as `click`, `focus`, `resize`, `advance`, `wait_for`, and `checkpoint`.

## Clipboard mouse behavior

| Type | Variants / purpose |
|------|--------------------|
| `CopyOnSelect` | `Disabled`, `PrimarySelection`, `Clipboard`, `Both` |
| `PasteSource` | `Disabled`, `PrimarySelection`, `Clipboard` |
| `RightClickAction` | `Disabled`, `PasteClipboard`, `CopyOrPaste`, `CopyOnly` |
| `PasteShiftInsertBehavior` | `PrimarySelection`, `Clipboard` |
| `CopyFeedbackEffect` | `Off`, `Flash`, `Fade`, `Scan`, `Pulse`; see [Copy feedback](clipboard.md#copy-feedback) |

`PrimarySelection` is the Linux select-to-copy buffer normally pasted with the middle mouse
button. It is separate from the regular clipboard used by `Ctrl+C` and `Ctrl+V`.

## Text Coordinates

### `TextPosition`

Zero-based logical text coordinate:

| Field | Type | Notes |
|-------|------|-------|
| `line` | `usize` | Logical line index |
| `column` | `usize` | Unicode-scalar column by default |

### `TextRange`

Half-open text range with `start: TextPosition` and `end: TextPosition`.

### `TextEncoding`

Column encoding for `LineIndex` conversions:

| Variant | Meaning |
|---------|---------|
| `Utf8` | Column is a byte offset from the line start |
| `Utf16` | Column is a UTF-16 code-unit offset from the line start |
| `UnicodeScalar` | Column is a Unicode scalar count from the line start (default) |

### `LineIndex`

Snapshot helper for converting between canonical byte offsets and
`TextPosition` / `TextRange`. Rebuild it when the underlying text changes.

### `SelectionEnd`

Controls how a normalized `GridSelection` endpoint is interpreted:

| Variant | Meaning |
|---------|---------|
| `Exclusive` **(default)** | The endpoint is the first grid position not selected |
| `Inclusive` | The endpoint cell is included, for cell-cursor copy modes |

---

## UI Snapshots (agent / design review)

### `UiWidgetKind`

Typed widget tag on each `UiWidgetDesc` entry (`Frame`, `List`, `Input`, …). Implements `Display`.

### `UiWidgetDesc`

| Field | Type | Notes |
|-------|------|-------|
| `kind` | `UiWidgetKind` | Widget type |
| `key` | `Option<Key>` | Reconciliation key |
| `rect` | `Rect` | Layout bounds |
| `focused` / `hovered` | `bool` | Interaction state |
| `title` / `label` / `value` | `Option<String>` | Semantic text |
| `placeholder` | `Option<String>` | Input placeholder (distinct from `label`) |
| `value_masked` | `bool` | When true, `value` is intentionally omitted |
| `checkbox_state` | `Option<CheckboxState>` | Tri-state checkbox value |
| `selected_index` / `scroll_offset` | `Option<usize>` | List/tab selection and scroll |
| `item_labels` / `total_items` | `Option<…>` | List/table preview; `total_items` set when labels truncated |
| `child_count` | `Option<usize>` | Structural containers |

### `UiSnapshot`

Combined `CapturedFrame` + `widgets` + `focus_key` / `hover_key`. Methods: `to_markdown()`; with `ui-snapshot-json` feature: `to_json()`, `to_json_pretty()`; with `ui-snapshot-png` feature: `to_png(&PngOptions)`, `to_png_default()` (both return `Result<Vec<u8>>`), `baseline(dir)` → `SnapshotBaseline`.

Headless: `TestBackend::capture_ui_snapshot()` after `render()`. Live: `Context::request_ui_snapshot_to(path)`, `request_ui_snapshot_to_slot(&UiSnapshotSlot)`, and `request_ui_snapshot(Callback<UiSnapshot>)` — delivered **after the next paint**; `TestBackend` serves them on `render()`/`pump()`. `Context::observe_painted_frames(Callback<PaintedFrame>)` is the passive counterpart: it delivers every paint without causing any, until its `PaintSubscription` is dropped. `TestBackend::baseline(dir)` and `UiSnapshot::baseline(dir)` compare a capture against a stored PNG (`name`, `tolerance`, `check`, `assert_baseline`); `TUI_LIPAN_UPDATE_BASELINES=1` accepts the current render. `TestBackend::advance(dt)` / `Sketch::advance(dt)` / `TUI_LIPAN_SNAPSHOT_ADVANCE_MS` settle time-gated UI before capture. `TestBackend::advance_frame(dt)` is the one-frame clamp. Virtual advancement affects tui-lipan-managed time only; application `Instant::now()` is not advanced.

### `CursorShape`

Shape of a captured cursor, in `CursorState::shape`. Unlike `CaretShape`, which says what a widget
asks for, this is what a capture found.

| Variant | Notes |
|---------|-------|
| `Block` (default) | Filled cell; also the shape when the capture cannot know it |
| `HollowBlock` | Outlined cell |
| `Underline` | Line under the cell |
| `Bar` | Vertical line at the cell's left edge |

### `CursorTrailTrigger`

What makes a [`CursorTrail`](quick-start.md#app-configuration) appear.

| Variant | Notes |
|---------|-------|
| `FocusChange` (default) | Focus moves to another widget and the caret moves with it. A keyed widget stays the same widget when a view change rebuilds its node, such as wrapping it in a new container, so that is not a focus change |
| `Jump { columns, rows }` | A focus change, or a caret move inside one widget of at least `columns` columns or `rows` rows, measured within the widget, so a widget that moves does not count, and for 300 ms after a widget (or a terminal's screen) changes size, moves inside it (its content reflowing) start none, and a jump trail inside it on its way stops. Moves the pointer makes inside a widget (a click, a drag, a scroll) start none either; `CursorTrailTrigger::jump()` is `columns: 8, rows: 2` |

### `CursorTrailMotion`

How a [`CursorTrail`](quick-start.md#app-configuration) moves.

| Variant | Notes |
|---------|-------|
| `Spring(CursorTrailSpring)` (default) | The smear's head is pulled after the caret by a damped spring and its tail after the head along the path it took; the smear stretches, snaps, and keeps its momentum through a jump mid-flight, bending along the turn |
| `Glide { duration }` | The front sits on the caret at once and the tail eases in over `duration`; `CursorTrail::glide()` is 160 ms. Zero turns trails off |

`CursorTrailSpring` holds the spring, applied once per sixtieth of a second whatever the frame rate.
`stiffness`, `trailing_stiffness`, and `damping` work as the same-named settings of
smear-cursor.nvim do for its leading and trailing corners. `CursorTrailSpring::DEFAULT` stretches
the smear out behind the caret, lands the front with a slight snap, and tapers the smear toward its
tail; `CursorTrailSpring::SMEAR_CURSOR` is smear-cursor.nvim's own, quicker and more compact.

| Field | Default | smear-cursor | Notes |
|-------|---------|--------------|-------|
| `stiffness` | `0.5` | `0.6` | Pull on the smear's head toward the caret, 0 to 1 |
| `trailing_stiffness` | `0.28` | `0.45` | Pull on its tail after the head; lower stretches the smear |
| `trailing_exponent` | `0.3` | `3.0` | How full the smear stays toward its tail: the tail is `e / (1 + e)` of the caret's size, so `0.3` tapers to about a quarter and `3.0` keeps three quarters, easing out so the body stays full near the caret |
| `damping` | `0.82` | `0.85` | Velocity lost each step, 0 (bouncy) to 1 (no momentum) |
| `stop_distance` | `0.1` | `0.1` | The smear stops once its head and tail are this close to the caret, in cells |

### `CursorTrailFill`

How a [`CursorTrail`](quick-start.md#app-configuration) is drawn.

| Variant | Notes |
|---------|-------|
| `Solid` (default) | The trail color, anti-aliased: each cell the smear touches is drawn as the glyph and pair of shades (between the cell's background and the trail color) that reproduce its coverage best, from an 8x8 sample of the cell. Cells it covers evenly keep their character and turn to inverse video as it covers them, and a character it only clips keeps its shape under a faint tint. Draws the caret itself while it moves, so the host caret is hidden until it settles |
| `Tint` | Fainter, at most three quarters of the way to the trail color, and every character and the host caret stay: cells with text take it in their background, and blank cells are drawn anti-aliased like `Solid` |

Blending needs RGB. Where the trail or the background is a palette color, `Solid` draws the nearest
glyph in the trail color or inverted instead of shades.

### `CursorTrailGlyphs`

Which glyphs a [`CursorTrail`](quick-start.md#app-configuration) draws its edges with. Richer sets
follow a diagonal more closely.

| Variant | Notes |
|---------|-------|
| `Auto` (default) | The richest set the host terminal draws itself, judged from its environment: `Octants` in Ghostty, `Sextants` in Kitty, WezTerm, and foot, `Blocks` anywhere else |
| `Blocks` | Block Elements (U+2580): halves, eighths, and quadrants. Every terminal draws them |
| `Sextants` | Also the sextants (U+1FB00), diagonal wedges (U+1FB3C), and triangular blocks (U+1FB68) of Symbols for Legacy Computing |
| `Octants` | Also its octants (U+1CD00, Unicode 16) and the half-cell triangles `◢◣◤◥` |

### `CursorTrailParticles`

Sparks a moving smear throws off, drawn as braille dots that never cover text or the caret.

| Field | Default | Notes |
|-------|---------|-------|
| `per_cell` | `1.5` | Sparks per cell the smear travels |
| `max` | `100` | Most sparks alive at once |
| `lifetime` | 300 ms | Longest life; each spark lives 60% to 100% of it |
| `spread` | `6.0` | Fastest random speed, in cells per second |
| `inherit` | `0.25` | Share of the smear's velocity a spark keeps |
| `gravity` | `20.0` | Downward pull in cells per second squared; negative rises |
| `drag` | `3.0` | Slowdown per second |

`CursorTrail` itself also carries `opacity` (strength at the caret, default 1), `taper` (fade toward
the tail, default 0), `max_length` (longest stretch, in cell widths measured on screen, held from the first frame; default 0, unbounded),
`glyphs` (a `CursorTrailGlyphs`, default `Auto`), and `settle` (a `CursorTrailSettle`).

### `CursorTrailSettle`

How long a jump inside one widget that may land in steps waits for the caret to settle before its
smear starts. `CursorTrailSettle::DEFAULT` waits for nothing: every jump starts its smear at once
rather than holding the caret on its old cell while it settles, and a caret that moves on retargets
the running smear at once. A shell's newline and then its prompt draw one smear that follows
the caret on to the prompt: straight there when the prompt comes before the smear has set off for the
new line, bending toward it when the smear is already on its way. `CursorTrailSettle::SHELL` (50 ms, at most 200 ms)
waits instead: a jump to another row or to the widget's left edge, which may be a newline or
carriage return with its prompt still to come, starts once the caret has held still, straight to
where it came to rest, and a solid trail holds the caret where it was meanwhile. A caret that goes
on along its new row has landed and starts at once. A jump along one row and a focus change always
start at once.

| Field | Default | Meaning |
|-------|---------|---------|
| `quiet` | 0 | How long the caret must hold still; zero starts every jump at once |
| `max` | 200 ms | The longest a jump waits for a caret that keeps moving |

### `PngOptions` (`ui-snapshot-png`)

Options for `CapturedFrame::to_png(&PngOptions)` and `UiSnapshot::to_png(&PngOptions)`.

The PNG also draws `CapturedFrame::images`, such as a terminal pane's Kitty graphics, scaled into the cells that still show them; text and ANSI output carry a `▀` half-block stand-in instead. See [terminal-images.md](widgets/terminal-images.md#captures).

`PngOptions` and `PngTextRenderer` are exported from the crate root, not the prelude:

```rust
#[cfg(feature = "ui-snapshot-png")]
use tui_lipan::{PngOptions, PngTextRenderer};
```

| Field | Type | Default | Notes |
|-------|------|---------|-------|
| `cell_width` | `u16` | `8` | Cell width in pixels before scaling |
| `cell_height` | `u16` | `16` | Cell height in pixels before scaling |
| `scale` | `u16` | `2` | Output cell scale multiplier |
| `default_fg` | `Color` | `Color::White` | Fallback when a cell foreground resolves to reset/transparent |
| `default_bg` | `Color` | `Color::Black` | Fallback when a cell background resolves to reset/transparent/backdrop |
| `ansi_palette` | `[Color; 16]` | xterm values | Colors for the 16 ANSI slots; a named color and its `Indexed(0..16)` form both paint with their slot |
| `render_cursor` | `bool` | `true` | Draw the captured cursor, in its shape and color, when visible |
| `text_renderer` | `PngTextRenderer` | `Auto` | `Auto` uses fonts when found and falls back to bitmap; `Font` tries font rendering first with the same fallback; `Bitmap` forces coarse cell glyphs |
| `font_family` | `Option<Arc<str>>` | `None` | Preferred system font family, e.g. a Nerd Font |
| `font_path` | `Option<PathBuf>` | `None` | Explicit font file path; takes precedence over family lookup |

### `PngTextRenderer` (`ui-snapshot-png`)

Controls PNG text rasterization: `Auto` (default) renders antialiased text from
installed fonts when there are any, then falls back to the built-in font8x8 bitmap
renderer; `Font` requests font rendering with the same family/path selection;
`Bitmap` forces deterministic coarse cell rendering. Use `font_family` or
`font_path` for system/Nerd Font captures, and force `Bitmap` when stable
fallback-style screenshots matter more than glyph fidelity.

The font renderer tries `font_path`, then `font_family`, then a list of common
monospace families. A character none of those has is looked up across every
installed face, so CJK text, symbols, and emoji draw whenever some font on the
system covers them. Emoji and text followed by `U+FE0F` prefer a color bitmap
font such as Noto Color Emoji, drawn in its own colors. Combining marks are drawn
over their base character. There is no text shaping: a joined emoji sequence
such as a family draws its first member only.

Box-drawing and block characters (U+2500-U+259F) are drawn from geometry in every
renderer, as terminals draw them: lines meet the cell edges exactly and join
their neighbors, light lines follow the underline thickness and heavy ones are
twice that, double lines keep their outer strokes around corners, `╭╮╯╰` are
anti-aliased arcs, diagonals are anti-aliased, and eighths, quadrants and shades
fill exact fractions of the cell. The half-cell triangles `◢◣◤◥` are drawn the same
way. The few characters mixing single and double
lines are left to the font.

Powerline separators (U+E0B0-U+E0BF) are drawn from geometry the same way, so
no Nerd Font is needed for them. Arrows, half circles, and corner triangles span
the full cell and meet the edge they close, so a `CapStyle::Arrow` or
`CapStyle::Round` cap joins its segment without a background seam. The thin
variants follow the light line thickness.

Any other private-use icon, such as a Nerd Font symbol, is never cut at its cell edge.
Followed by a blank of the same background, it may run into that blank, as
terminals allow; an icon wider than the room it has is scaled down to fit.

The bitmap renderer covers ASCII, Latin-1, Greek, box drawing, and blocks. It
has no combining marks and draws the base character of such a sequence alone;
anything else becomes a missing-glyph box.

Underlines follow `CellModifiers::underline`: single, double, curly, dotted, and
dashed each have their own shape. An underline with no color of its own takes
the text color.

#### Cost

The first font-backed capture without a custom font file discovers system
fonts. Later family choices reuse that catalog for the life of the process.
Each custom font file gets a private catalog so it takes precedence over
installed faces. The four most recently created renderers, keyed by
`font_path` and `font_family`, keep bounded glyph caches. Font-backed
captures serialize rasterization and can compress PNGs concurrently.

Measured on Linux with 776 installed faces, a 120x36 terminal frame, `scale: 1`,
release build:

| | Time |
|---|---|
| `Bitmap`, each frame | ~2-3 ms |
| `Font`, first frame in the process | ~20-30 ms, most of it discovering fonts |
| `Font`, each later frame | ~2-3 ms |
| First character no preferred font has | up to ~115 ms, the worst-case full search; once per character |

Binary size added by `ui-snapshot-png` to a stripped release binary (thin LTO,
one codegen unit, `panic = "abort"`) that already uses `terminal-images`:

| Renderer linked | Added |
|---|---|
| `Bitmap` only | ~130 KB |
| `Font` and `Bitmap` | ~480 KB |

A binary that never selects `Font` or `Auto` still links the font renderer; the
figures above show what it would take to drop it.

---

## Input Keymaps

### `PanKeymap`

Bitflag-style key set for `PanView`: `NONE`, `ARROWS`, `VIM`, and `DEFAULT` (`ARROWS | VIM`). Combine sets with `|` and test with `.contains(...)`. `VIM` includes `h/j/k/l` cardinal panning.

### `TableSortDirection`

Use `Ascending` or `Descending` with `TableSort::new(column_id, direction)` for the
[controlled table header](widgets/data.md#controlled-data-grid).

### `ScrollKeymap`

Bitflag-style key set for `scroll_keys(...)` on `ScrollView`, `List`, `Table`, `Tree`, and `FileTree`. Selection widgets move their selection with these keys; `ScrollView` moves its viewport. Ctrl, Alt, and Super chords never match.

| Flag | Keys | In `DEFAULT` |
|------|------|--------------|
| `ARROWS` | Arrow keys | Yes |
| `VIM_VERTICAL` | `j` / `k` | Yes |
| `VIM_HORIZONTAL` | `h` / `l` | Yes |
| `HOME_END` | `Home` / `End` | Yes |
| `VIM_JUMP` | `g` / `G`, same as `Home` / `End` | No |

`VIM` is `VIM_VERTICAL | VIM_HORIZONTAL`; `NONE` disables keyboard scrolling, PageUp and PageDown included, so a widget that moves its own selection can page by itself; a `ScrollView` opted into `ambient_page_scroll` still pages as that fallback. `VIM_JUMP` is opt-in so a bare `g` stays available to app shortcuts: `.scroll_keys(ScrollKeymap::DEFAULT | ScrollKeymap::VIM_JUMP)`.

### `FrameworkAction`

Actions configurable from Rust via `FrameworkKeymap` and `App::framework_keymap(...)`. It covers every action `keymap.conf` can bind, and its variants are the `PascalCase` form of the [action names](keybindings.md), such as `DeleteToLineStart` for `delete_to_line_start`. The enum is `#[non_exhaustive]`, because new actions get added.

| Common variant | Default binding (typical) | Use |
|---------|---------------------------|------------------------|
| `Quit` | `ctrl-q`, fallback `ctrl-c` | `.unbind(FrameworkAction::Quit)` or rebind (plain `ctrl-c` always runs as lowest-priority fallback regardless of source and never quits while an `Input`, `TextArea`, or `HexArea` is focused; chords like `ctrl-c x` and other keys stay normal) |
| `DismissOverlay` | `esc` | Overlay dismissal |
| `FocusNext` | `tab` | Tab traversal |
| `FocusPrev` | `shift-tab` | Reverse tab traversal |
| `ToggleDevTools` | `f12` | DevTools panel (requires `devtools` feature at runtime) |
| `InspectWidget` | `shift-f12` | Pick a widget to inspect in DevTools (requires `devtools` feature at runtime) |
| `DeleteWordLeft` | `ctrl-backspace`, `alt-backspace` | Add `ctrl-w` for readline-style deletion, keeping the defaults you want |
| `DeleteToLineStart` | None | Delete from the cursor to the line start, typically `ctrl-u` |
| `DeleteToLineEnd` | None | Delete from the cursor to the line end, typically `ctrl-k` |

Sugar: `App::global_quit(None)` unbinds quit without touching other framework actions.

### `FrameworkKeymap`

Builder for Rust-side framework binding overrides. Applied **after** user keymap files and built-in defaults, and takes a key it binds away from them; the later `bind` wins if two Rust bindings share a key. Binding an action replaces all of its other keys. Methods: `.bind(action, KeyBindings)`, `.unbind(action)`.

### `UserKeymapPolicy`

| Variant | Behavior |
|---------|----------|
| `Enabled` **(default)** | Load `App::keymap_path`, `TUI_LIPAN_KEYMAP`, or default user keymap |
| `Disabled` | Ignore user keymap files; built-in defaults and Rust `FrameworkKeymap` still apply |

### `KeyDispatchPolicy`

Non-terminal focus ordering between widgets and app command shortcuts.

| Variant | Behavior |
|---------|----------|
| `WidgetFirst` **(default)** | Focused widget and bubble run before app command shortcuts, which may then start a command chord |
| `AppCommandsFirst` | App command shortcuts run before focused widget handlers (command chords still first) |

### `TerminalKeyPolicy`

Terminal-focused key ordering. See [`widgets/terminal.md`](widgets/terminal.md).

| Variant | Summary |
|---------|---------|
| `FrameworkFirst` **(default)** | Framework shortcuts before terminal passthrough |
| `AppCommandsThenTerminal` | Mux-style: terminal copy/paste preflight, then app commands, then PTY |
| `TerminalFirst` | Terminal forwarding before app commands; a command chord sees only keys the terminal declines, under the usual `ChordMismatchPolicy`, and a key the terminal takes ends the chord |
| `TerminalOnly` | No app command or framework fallback while terminal is focused |

### `CommandConflictPolicy`

Resolves competing single-key shortcuts on `CommandEntry`. Identical chords keep their first registered completion.

| Variant | Behavior |
|---------|----------|
| `FirstRegistered` **(default)** | First enabled registration regardless of priority |
| `HighestPriority` | Highest `CommandBuilder::priority(i32)`, with the last equal maximum winning |

### `ChordMismatchPolicy`

Behavior when a key fails to complete a pending app command chord.

| Variant | Behavior |
|---------|----------|
| `SwallowPrefixReplayCurrent` **(default)** | Swallow the prefix; retry the mismatching key as a fresh dispatch |
| `ForwardPrefixAndCurrent` | Forward both prefix and mismatching key to lower-priority sinks |
| `CancelOnly` | Cancel pending command state; treat mismatch as unhandled by commands |

### `CopyModeAction`

Result of `TerminalCopyMode::handle_key` and `TerminalCopyMode::handle_pointer`:

| Variant | Meaning |
|---------|---------|
| `Ignored` | No copy-mode binding handled the key, a motion was already at its boundary, or a pointer event changed nothing |
| `Moved` | Cursor or scrollback position changed without an active selection |
| `SelectionChanged` | Selection anchor or anchored cursor position changed |
| `RequestCopy` | Copy the current selection |
| `Cancel` | Leave copy mode without copying |

### `HintKind` and `HintFilter`

`HintKind` identifies scanner output as `Url`, `Path`, `GitSha`, or
`Custom(u16)`. `HintFilter` reports incremental label filtering as `NoMatch`,
`Ambiguous`, or `Selected(usize)`.

---

## Layout & Sizing

### `Breakpoint`

`Breakpoint::for_width(width, medium, large)` classifies a width in columns.
`ctx.breakpoint(medium, large)` does the same for the root viewport. Both
accept the thresholds in either order.

| Variant | Width |
|---------|-------|
| `Small` | Below both thresholds |
| `Medium` | At least the lower threshold and below the higher one |
| `Large` | At or above both thresholds |

### `Length`

| Variant | Meaning | Default for |
|---------|---------|-------------|
| `Length::Auto` | Size to content | Content-sized widgets (`Text`, `Button`, `Checkbox`, `Badge`, `Spinner`, …) and single-row widget heights |
| `Length::Px(u16)` | Fixed cell count | - |
| `Length::Percent(u16)` | Percentage of available space (clamped to `0..=100`) | - |
| `Length::Flex(u16)` | Proportional share of remaining space | Containers (`VStack`, `HStack`, `Frame`) and fill widgets (`Input`, `List`, `Table`, `Tree`, `TextArea`, `ProgressBar`, `Slider`, …) on their main axes (see [`widget-defaults.md`](widget-defaults.md)) |

### `ScreenBackground`

Controls how `App::background(...)` paints the root viewport behind the UI tree.

| Variant | Meaning |
|---------|---------|
| `ScreenBackground::Transparent` | Leave the host terminal background untouched **(default)** |
| `ScreenBackground::Theme` | Fill the viewport with the active root theme's `surface.backdrop` (tracks runtime theme changes) |
| `ScreenBackground::Custom(Style)` | Fill the viewport with an explicit style (`Color`, `Paint`, and `Style` convert into this via `Into<ScreenBackground>`) |

Unlike `App::background(...)`, `App::host_background_hint(Option<Color>)` does not paint cells; it only tells opacity blending and contrast checks what RGB color lies behind `Color::Reset` cells.

### `ShrinkPriority`

Controls stack shrink order for widgets that opt into custom layout constraints.

| Variant | Effect |
|---------|--------|
| `ShrinkPriority::Normal` | Default shrink order |
| `ShrinkPriority::First` | Yield space before normal siblings, for lower-priority reflowing groups |

### `Align` (cross-axis)

| Variant | Effect |
|---------|--------|
| `Align::Start` | Top/left **(default)** |
| `Align::Center` | Centered |
| `Align::End` | Bottom/right |
| `Align::Stretch` | Fill available space |

### `Justify` (main-axis)

| Variant | Effect |
|---------|--------|
| `Justify::Start` | Pack toward start **(default)** |
| `Justify::Center` | Center in available space |
| `Justify::End` | Pack toward end |
| `Justify::SpaceBetween` | Even space between children (none at edges) |
| `Justify::SpaceAround` | Even space around each child |
| `Justify::SpaceEvenly` | Equal space between and around children |

### `Orientation`

| Variant | Usage |
|---------|-------|
| `Orientation::Horizontal` | Horizontal divider, horizontal splitter |
| `Orientation::Vertical` | Vertical divider, vertical splitter |

### `SplitterHandleMode`

Where a `Splitter` places its drag handles relative to pane borders. This is independent of whether neighboring frames merge their borders.

| Variant | Description |
|---------|-------------|
| `SplitterHandleMode::Gutter` | Reserve a gutter between panes and draw the handle glyph there **(default)** |
| `SplitterHandleMode::Border` | Drop the gutter and ride the pane border seam (thickness adapts to borders actually present) |

### `Padding`

Create via conversion:

```rust
Padding::from(1u16)               // uniform: all sides = 1
Padding::from((2u16, 1u16))       // (vertical, horizontal)
Padding::from((1u16, 2u16, 1u16, 2u16))  // (top, right, bottom, left)
```

Or use the `.padding(...)` builder which accepts `impl Into<Padding>`:

```rust
.padding(1)           // uniform
.padding((2, 1))      // (vertical, horizontal)
.padding((1, 2, 1, 2))  // (top, right, bottom, left)
```

### `FloatRect`

Fractional terminal-cell rectangle with `x`, `y`, `w`, and `h` fields as `f32`.
`Transition<FloatRect>` interpolates geometry field-by-field; use `.to_rect()`
to round and clamp the current value before passing it to widgets such as
`Canvas`.

---

## Visual Style

### `BorderStyle`

| Variant | Appearance |
|---------|------------|
| `BorderStyle::Plain` | `─ │ ┌ ┐ └ ┘` **(default)** |
| `BorderStyle::Rounded` | `─ │ ╭ ╮ ╰ ╯` |
| `BorderStyle::Double` | `═ ║ ╔ ╗ ╚ ╝` |
| `BorderStyle::Thick` | `━ ┃ ┏ ┓ ┗ ┛` |
| `BorderStyle::LightDoubleDashed` | Dashed light border |
| `BorderStyle::HeavyDoubleDashed` | Dashed heavy border |
| `BorderStyle::LightTripleDashed` | Triple-dashed light |
| `BorderStyle::HeavyTripleDashed` | Triple-dashed heavy |
| `BorderStyle::LightQuadrupleDashed` | Quadruple-dashed light |
| `BorderStyle::HeavyQuadrupleDashed` | Quadruple-dashed heavy |
| `BorderStyle::Custom { glyphs }` | Custom glyph set via `BorderGlyphs` |

### `BorderEdges`

| Variant | Effect |
|---------|--------|
| `BorderEdges::All` | Reserve and render all four border edges **(default)** |
| `BorderEdges::HorizontalCaps` | Reserve only top/bottom rows and render corner caps; left/right content columns are not consumed |

### `BorderMergeMode`

Strategy used when frame border symbols overlap (e.g. adjacent or overlapping frames).

| Variant | Description |
|---------|-------------|
| `BorderMergeMode::Replace` | Last write wins; no symbol merging (clean overlap override) |
| `BorderMergeMode::Exact` | Merge only when an exact box-drawing intersection symbol exists **(default)** |
| `BorderMergeMode::Fuzzy` | Merge using the closest matching symbol when an exact merge symbol is unavailable |

Fuzzy/Exact merge box-drawing glyphs only; on a seam that already carries a neighbor's border they
leave that neighbor's border-title text (and spaces next to it) alone. Ordinary underlay content is
still replaced. Plain backdrop spaces still accept a border. `Replace` still overwrites so an
occluding frame can wipe the seam.

### `HeadingMode`

How a [Frame](widgets/layout.md#frame) meets the preceding single-row sibling on a native host.

| Variant | Effect |
|---------|--------|
| `HeadingMode::Independent` | Draw the frame on its own **(default)** |
| `HeadingMode::Joined` | Share the outline with a flush heading of equal width |
| `HeadingMode::Detached` | Round the heading separately and leave space above the frame |

### `TabEdge`

Which border line a `Frame` draws its tab strip on. Tabs share the line with that border's own
labels.

| Variant | Effect |
|---------|--------|
| `TabEdge::Top` | Draw tabs on the top border, beside the header labels **(default)** |
| `TabEdge::Bottom` | Draw tabs on the bottom border, beside the footer labels |

Bottom tabs suit a frame anchored to the bottom of its container: that edge stays put, so the strip
keeps its screen position while the body above it changes height. A `compact` frame has one line and
draws its tabs there whatever the edge says.

### `CapStyle` and `CapSides`

`Badge` uses these enums for optional segment caps. `Tabs` and `DraggableTabBar` accept the same
named sets through `CapStyle::chars()` passed to `.caps(...)`.

| `CapStyle` variant | Effect |
|--------------------|--------|
| `CapStyle::Padded` | Keep the segment undecorated **(default)** |
| `CapStyle::Half` | Font-safe half-block caps (`U+2590` / `U+258C`) |
| `CapStyle::Round` | Rounded Powerline caps (`U+E0B6` / `U+E0B4`) |
| `CapStyle::Arrow` | Pointed Powerline caps (`U+E0B2` / `U+E0B0`) |
| `CapStyle::Slant` | Font-safe slanted triangle caps (`◢` / `◤`) |
| `CapStyle::Trapezoid` | Font-safe triangle caps that widen toward the bottom (`◢` / `◣`) |
| `CapStyle::Custom { left, right }` | Any pair of single-width characters |

`CapSides::Both` (default) draws both ends; `Left` and `Right` draw one end,
while `None` disables both. `CapStyle::requires_nerd_font()` identifies `Round`,
`Arrow`, and a `Custom` pair with a Private Use Area character; `font_safe()`
degrades those to `Padded` and leaves every other style unchanged.
`CapStyle::all()` returns the named styles in cycle order, without `Custom`.
`CapStyle::chars()` returns the `(left, right)` caps, or `None` for `Padded`.
`CapStyle` is `#[non_exhaustive]`, so a `match` on it needs a wildcard arm.

### `Overflow`

| Variant | Effect |
|---------|--------|
| `Overflow::Auto` | Widget-specific default overflow behavior |
| `Overflow::Clip` | Clip overflowing content at the end |
| `Overflow::ClipStart` | Clip from the start, keeping the tail visible |
| `Overflow::Ellipsis` | Truncate overflowing content with `…` |
| `Overflow::Wrap` | Soft-wrap content to the available width |

### Marquee configuration

| Type | Variants |
|------|----------|
| `MarqueeDirection` | `Forward` (default), `Backward` |
| `MarqueeRepeat` | `Restart` (default), `Loop`, `PingPong`, `Once` |
| `MarqueeTrigger` | `Always` (default), `Hover` |

### `CaretShape`

| Variant | Description |
|---------|-------------|
| `CaretShape::Block` | Block cursor (█) **(default - do not set explicitly)** |
| `CaretShape::Bar` | Vertical bar cursor (│) |
| `CaretShape::Underline` | Underline cursor (_) |

### `TerminalCursorStyle`

`TerminalCursorStyle { shape: CaretShape, blinking: bool }` specifies an emulated terminal screen's
default cursor. Pass it to `TerminalScreen::set_default_cursor_style` to override host inheritance
without replacing explicit cursor requests from the child program. It is exported from the crate
root and `tui_lipan::style`.

### `ManagedTerminalStatus`

`Starting` begins a launch, `Ready` means the PTY accepts input, `Exited(i32)`
carries the exit code and `Error(Arc<str>)` reports a launch or runtime failure.
Use `Option<ManagedTerminalStatus>` with `None` for an idle manual mount.
See [start and restart](widgets/terminal.md#manual-start-and-restart).

### `CaretPalette`

Global caret defaults for editable text-entry widgets. `ThemePalette` derives
`CaretShape::Block` and the palette accent color by default. Individual
`Input`, `TextArea`, and embedded `SearchPalette` query inputs can override
either field with their caret setters.

| Field | Type | Description |
|-------|------|-------------|
| `shape` | `CaretShape` | Default hardware caret shape |
| `color` | `Option<Color>` | Default OSC 12 hardware caret color |

### `ScrollbarVariant`

| Variant | Description |
|---------|-------------|
| `ScrollbarVariant::Standalone` | Separate column consuming content width **(default)** |
| `ScrollbarVariant::Integrated` | Integrate into right border (lazygit-style) |

### `ScrollBehavior`

Controls programmatic target scrolling for `ScrollView::scroll_to`,
`ScrollView::scroll_to_key`,
`DocumentView::scroll_to_source_line`, and `TextArea::scroll_to_line`.

| Variant | Description |
|---------|-------------|
| `ScrollBehavior::Instant` | Snap directly to the resolved target row **(default)** |
| `ScrollBehavior::Smooth(TransitionConfig)` | Animate to the target row using the provided transition timing |
| `ScrollBehavior::SmoothDistance(ScrollDistanceConfig)` | Animate to the target row with duration derived from row distance |

Use `ScrollBehavior::smooth_default()` for a fixed default transition, or
`ScrollBehavior::smooth_adaptive()` for distance-based timing. Overshooting easing
curves are clamped to the start/end row range so terminal scroll offsets do not
jitter past their target.

### `ScrollWheelBehavior`

Controls user mouse-wheel scrolling for `ScrollView`.

| Variant | Description |
|---------|-------------|
| `ScrollWheelBehavior::Immediate` | Apply wheel steps as discrete line jumps **(default)** |
| `ScrollWheelBehavior::Smooth(ScrollWheelConfig)` | Add wheel steps to an inertial velocity and decay it over animation ticks |

Use `ScrollView::smooth_wheel_scroll(true)` for the default smooth physics, or
`ScrollWheelBehavior::smooth(config)` when passing physics as data.

### `ScrollTarget`

Semantic target for framework-owned `ScrollView` navigation.

| Variant | Description |
|---------|-------------|
| `ScrollTarget::Top` | Resolve to the current top edge |
| `ScrollTarget::Bottom` | Resolve to the current bottom extent |
| `ScrollTarget::Key(Key)` | Resolve to the first child subtree containing the key |
| `ScrollTarget::KeyOffset { key, offset }` | Resolve to the first child subtree containing the key, then add `offset` rows |

Use `ScrollView::reveal_key(key)` to keep a form row visible without moving an
already visible control. This builder uses private navigation state; the public
`ScrollTarget` enum is unchanged.

Use `ScrollView::scroll_to_bottom()` / `scroll_to_top()` for edge targets, or
`ScrollView::scroll_to(ScrollTarget::Bottom)` when passing the target as data.

### `ScrollChildVisibility`

Used by `ScrollViewportEvent` for immediate `ScrollView` children.

| Variant | Description |
|---------|-------------|
| `ScrollChildVisibility::FullyVisible` | The child rect is fully inside the effective viewport |
| `ScrollChildVisibility::PartiallyVisible` | The child is clipped by the effective viewport |

### `ScrollChildExitDirection`

Used by `ScrollExitedChild` when a previously visible immediate `ScrollView`
child leaves the viewport.

| Variant | Description |
|---------|-------------|
| `ScrollChildExitDirection::Above` | The child is now fully above the viewport |
| `ScrollChildExitDirection::Below` | The child is now fully below the viewport |
| `ScrollChildExitDirection::Removed` | The child identity is gone or no longer has measurable geometry |

### `MotionPreference`

`App::motion` accepts `MotionPreference::Full` (default), `MotionPreference::Reduced` or
`MotionPreference::Off`. Read the active value with `ctx.motion()`. See
[Motion preference](components.md#motion-preference) for timing and callback behavior.

### `Easing`

Built-in transition curves used by `TransitionConfig` and animated widgets.

| Variant | Description |
|---------|-------------|
| `Easing::Linear` | Constant-rate interpolation |
| `Easing::EaseInQuad` | Quadratic acceleration |
| `Easing::EaseOutQuad` | Quadratic deceleration |
| `Easing::EaseInOutCubic` | Cubic acceleration and deceleration |
| `Easing::EaseInOutSine` | Sinusoidal acceleration and deceleration |
| `Easing::EaseOutElastic` | Decaying repeated overshoot |
| `Easing::EaseOutBack { overshoot_permille }` | One overshoot followed by a settle; amplitude is thousandths of the animated distance |
| `Easing::CubicBezier(curve)` | CSS/Hyprland cubic Bézier timing curve |

`Easing::EASE_OUT_BACK` selects the standard easings.net curve with a `100` permille (10%)
overshoot. `0` produces a plain cubic ease-out. Values above
`animation::MAX_BACK_OVERSHOOT_PERMILLE` (`500`) saturate at that ceiling.

Create a custom curve with `CubicBezier::new(x1, y1, x2, y2)`. The x coordinates must be in
`[0, 1]`; y coordinates may undershoot or overshoot. Construction rejects non-finite values.

### `ScrollDistanceConfig`

Distance-based timing for smooth target scrolling. Duration is computed as
`min_duration + duration_per_row * distance_rows`, then capped by
`max_duration`. Defaults: `120ms` minimum, `700ms` maximum, `8ms` per row,
`Easing::EaseOutQuad`.

| Field | Description |
|-------|-------------|
| `min_duration` | Baseline duration for non-zero jumps |
| `max_duration` | Cap for long jumps |
| `duration_per_row` | Added duration per resolved target row |
| `easing` | Easing curve for the generated transition |

### `ScrollWheelConfig`

Physics parameters for opt-in smooth wheel scrolling. Defaults: `40.0`
acceleration, `12.0` deceleration, `320.0` max velocity, and `0.05` stop
velocity, all in content rows/second terms.

| Field | Description |
|-------|-------------|
| `acceleration` | Velocity impulse added per wheel line |
| `deceleration` | Exponential velocity decay per second; higher values stop sooner |
| `max_velocity` | Absolute velocity clamp |
| `stop_velocity` | Velocity threshold below which inertial scrolling settles |

### `ColorTransform`

Used with `Style::transform_fg(...)`, `Style::transform_bg(...)`, `EffectScope`, and
`VisualEffect::ColorTransform`. Every variant carries one strength, an
[`EffectAmount`](#effectamount); the lowercase constructors accept anything `Into<EffectAmount>`,
so `ColorTransform::dim(0.5)` works with a plain `f32`.

| Variant | Constructor | Description |
|---------|-------------|-------------|
| `Dim(EffectAmount)` | `ColorTransform::dim(amount)` | Dim the resolved color toward black by `0.0..=1.0` |
| `Lighten(EffectAmount)` | `ColorTransform::lighten(amount)` | Lighten the resolved color toward white by `0.0..=1.0` |
| `Elevate(EffectAmount)` | `ColorTransform::elevate(amount)` | Raise the resolved color off its own background by `0.0..=1.0`, the relative form of `Color::elevate_by`, and available on `Style` as `.elevate_by(f32)`: lightens a dark color, dims a light one, and preserves hue and chroma |
| `Opacity(EffectAmount)` | `ColorTransform::opacity(factor)` | Compose the resolved paint alpha with the factor; `1.0` keeps the paint, `0.0` resolves to the backdrop for that channel |
| `OpacityToward { factor, target }` | `ColorTransform::opacity_toward(factor, target)` | Same factor semantics as `Opacity`, but blend toward `target` instead of the backdrop |
| `Tint(Color, EffectAmount)` | `ColorTransform::tint(color, alpha)` | Blend the resolved color toward a target color by alpha |

`amount()` reads a transform's strength and `with_amount(...)` replaces it.

### `EffectAmount`

The strength of a `ColorTransform`: an 8-byte `Copy` value that is either fixed or late-bound.
Late-bound amounts keep the element tree unchanged while they move, so they animate with
repaints instead of `view()` passes.

| Form | Built with | Behavior |
|------|-----------|----------|
| Fixed | `f32.into()`, `EffectAmount::fixed(f32)` | A plain number |
| Transition | `ctx.animated_amount(key, target, config)`, `ctx.animated_amount_with_frame_rate(...)` | Moves toward `target`; the animation registry ticks it and asks for paint-only frames |
| Pulse | `ctx.pulsing_amount(key, EffectPulse::new(from, to))` | Oscillates `from → to → from` while the view keeps reading `key`; starts at `from` when `key` first appears, or at `EffectPulse::starting_at(elapsed)` on the runtime clock, sampled at the pulse's frame rate by the animation registry |

Accessors: `as_fixed()`, `is_transition()`, `is_pulse()`, `is_late_bound()`, and
`resting_value()` (the fixed value, the transition's target, or the pulse's `from`). Outside a
paint, a late-bound amount resolves to its resting value; with `terminal-serde` it serializes as
that number.

`EffectPulse` builder: `period(Duration)` (default 1.5 s), `easing(Easing)` (default
`EaseInOutSine`, applied to each half of the cycle), and `frame_rate(u16)` (default 30, clamped to
`1..=480`). `value_at(Duration)` evaluates it at a point on its own timeline. A pulse's value
only changes on a sample, so all paints between two samples agree on it, and samples follow the
runtime clock, so a stalled loop does not slow it. A pulse no full paint reads is suspended until
one does. Asking for the same key with `animated_amount` instead settles the pulse from wherever it
is. Keys are local to the component instance that uses them.

A late-bound amount or paint names its animation by an `AnimationHandle`: a registry slot plus a
generation. A slot is freed when its animation is dropped and reused under the next generation;
once a slot's generations are spent it retires instead of wrapping, so no two handles in a runtime
are ever equal and a handle left in an old tree falls back to its resting value instead of naming a
later occupant. A pulse hidden while its timeline ran on shows its latest sample on the paint that
reveals it.

An animation belongs to the component instance that requested it for as long as that instance is
mounted and keeps asking for it. A memoized component whose cached subtree is reused without
running `view()` keeps its animations running; they are dropped when its `view()` runs without
requesting them, or when it unmounts.

Handles never cross `terminal-serde`: an `EffectAmount` serializes as its resting value and a
`Paint::Animated` as the solid colour it resolves to, so another runtime cannot resolve a handle
against its own registry.

Image pixels never follow a late-bound amount frame by frame: a transition is baked at its target
(one re-encode for the whole fade), and a pulse is left out of image pixels. A fixed amount does
reach them, so a signal that must never recolor a picture - whether it holds still or breathes -
belongs in an `EffectScope::cells_only()` scope.

### `Paint`

Alpha-aware style-channel color. `Style::fg`, `Style::bg`, and
`Style::underline_color` store `Option<Paint>` and accept `Color` directly via
`From<Color>`.

| Variant | Meaning |
|---------|---------|
| `Paint::Solid(Color)` | Opaque terminal color or semantic sentinel |
| `Paint::Alpha { color, alpha }` | Source pigment with `0..=255` alpha, composited before terminal output |
| `Paint::Animated { handle, fallback }` | A colour the renderer resolves while painting, from `ctx.animated_color(...)`; `fallback` is used once the animation is gone |

Construct with `Paint::solid(Color)`, `Paint::rgb(r,g,b)`,
`Paint::rgba(r,g,b,a)`, or `Paint::hex("#RRGGBBAA")`. `Color::Transparent` and
`Color::Backdrop` keep their sentinel meanings only when used as solid paint;
`Paint::Alpha { alpha: 0, .. }` is an alpha paint that preserves the backdrop for
that channel, not the transparent sentinel.

### `ThemeRole`

Semantic roles resolved by `Theme::role(...)` and `StyleSlot` state overlays.

| Variant | Resolves from / purpose |
|---------|-------------------------|
| `ThemeRole::Base` | Default widget text/surface style (`theme.primary`) |
| `ThemeRole::Accent` | Interactive accent/emphasis, falling back to primary foreground |
| `ThemeRole::Selection` | Selected/current item style (`theme.selection`) |
| `ThemeRole::TextSelection` | Text/range selection style (`theme.text_selection`) |
| `ThemeRole::UnfocusedSelection` | Unfocused selection style; currently follows `Selection` |
| `ThemeRole::Hover` | Genuine pointer-hover state (`theme.hover`) |
| `ThemeRole::DragSource` | Drag-source active overlay; currently follows `Hover` for compatibility |
| `ThemeRole::DropTarget` | Future inactive drop-zone affordance; currently follows `Hover` |
| `ThemeRole::DropTargetActive` | Compatible-drag-over-target highlight; currently follows `Hover` |
| `ThemeRole::Focus` | Focused widget chrome (`theme.focus`) |
| `ThemeRole::Active` | Active/current state; currently follows `Selection` |
| `ThemeRole::ItemHover` | Per-row/per-item hover; currently follows `Hover` |
| `ThemeRole::Border` | Frame/divider border role (`primary.patch(border)`) |
| `ThemeRole::Disabled` | Disabled widget content (`primary.patch(muted)`) |
| `ThemeRole::Muted` | Secondary content (`primary.patch(muted)`) |
| `ThemeRole::Error` | Error/status color |
| `ThemeRole::InputFocusContent` | Focused text content for `Input` |
| `ThemeRole::TextAreaFocusContent` | Focused content for `TextArea` |
| `ThemeRole::DocumentViewFocusContent` | Focused content for `DocumentView` |
| `ThemeRole::HexAreaFocusContent` | Focused content for `HexArea` |
| `ThemeRole::HexAreaCursor` | Hex-area cursor style |
| `ThemeRole::TerminalFocusContent` | Focused terminal content |
| `ThemeRole::ScrollbarThumb` | Scrollbar thumb color |
| `ThemeRole::ScrollbarThumbFocus` | Focused scrollbar thumb color |
| `ThemeRole::ScrollbarTrack` | Scrollbar track color |
| `ThemeRole::SplitterHover` | Splitter hover handle color |
| `ThemeRole::SplitterActive` | Splitter active handle color |

### `VisualEffect`

Used with `EffectScope::effect(...)`, `EffectScope::effects(...)`, and `MouseRegion::hover_effect(...)`.

`VisualEffect` is `#[non_exhaustive]` so built-in effects can be added in minor releases; give a `match` on it a wildcard arm. Effects outside the built-in set are written as a `CellEffect` and wrapped in `VisualEffect::Custom`.

| Variant | Description |
|---------|-------------|
| `VisualEffect::Monochrome { strength }` | Desaturate fg/bg colors toward grayscale |
| `VisualEffect::PaletteQuantize { palette }` | Quantize fg/bg colors to an effect palette |
| `VisualEffect::Scanlines { strength, spacing }` | Dim every `spacing` rows |
| `VisualEffect::RainbowWave { blend, frequency, speed, axis }` | Animated color wave sampled in scope-local coordinates; supports foreground-only or background-only output through the channel restriction methods |
| `VisualEffect::Gradient { gradient, blend, frequency, speed, axis }` | Mirrored `ColorGradient` wash sampled in scope-local coordinates; supports foreground-only or background-only output through the channel restriction methods |
| `VisualEffect::RetroCrt { preset, flicker, scanline_strength }` | Retro CRT preset with palette, scanlines, and optional flicker |
| `VisualEffect::Ripple { origin, radius, ring_width, tint, strength }` | Aspect-correct radial tint ring from an explicit or aligned `EffectOrigin`; `radius` is a `RippleRadius` |
| `VisualEffect::EdgeFade(EdgeFade)` | Blend foregrounds near scope edges or overflowing label edges |
| `VisualEffect::Clipped { bounds, mask, inner }` | Restrict another effect to a scope-local rect and/or mask |
| `VisualEffect::Channels { channels, inner }` | Restrict another effect to `EffectChannels::Both`, `Foreground`, or `Background` |
| `VisualEffect::ColorTransform { fg, bg }` | Apply relative `ColorTransform`s to fg and/or bg |
| `VisualEffect::ContrastPolicy(policy)` | Apply readable-foreground contrast adjustment |
| `VisualEffect::Custom(Arc<dyn CellEffect>)` | User-defined per-cell effect; can prepare frame-constant state with `CellEffect::prepare`, composite over cells beneath its scope with `uses_backdrop` / `apply_with_backdrop`, and mask child image cells with `image_mask` |

### `EffectOrigin`

Used by positional effects such as `VisualEffect::Ripple`.

| Variant | Description |
|---------|-------------|
| `EffectOrigin::Cell { x, y }` | Explicit scope-local cell coordinates; use `EffectOrigin::cell(x, y)` |
| `EffectOrigin::Aligned(EffectAlignment)` | Resolve from the current effect-scope bounds at render time |

### `EffectAlignment`

Two-dimensional alignment for `EffectOrigin::Aligned`. Common constants: `TOP_LEFT`, `TOP_CENTER`, `TOP_RIGHT`, `CENTER_LEFT`, `CENTER`, `CENTER_RIGHT`, `BOTTOM_LEFT`, `BOTTOM_CENTER`, `BOTTOM_RIGHT`.

### `RippleRadius`

Used by `VisualEffect::Ripple`. `#[non_exhaustive]`; `RippleRadius::resolve(phase)` returns the ring's radius and strength multiplier at a renderer phase without matching.

| Variant / constructor | Description |
|---------|-------------|
| `RippleRadius::Fixed(f32)` | Static ring radius in character columns |
| `RippleRadius::Animated(RippleAnimation)` | Radius and strength driven by the renderer phase; `RippleAnimation` converts with `.into()` |
| `RippleRadius::looping(max_radius, period_ticks)` | Repeating ease-out shockwave that fades as it grows |
| `RippleRadius::once(max_radius, duration_ticks, start_tick)` | One-shot ease-out shockwave; capture `start_tick` from `ctx.effect_phase()` when the burst starts |
| `RippleRadius::collapse(max_radius, duration_ticks, start_tick)` | One-shot ease-in shockwave gathering from `max_radius` into the origin, brightening from 30% to full |

### `RippleAnimation`

A ring moving between two radii over renderer animation ticks. `#[non_exhaustive]` struct: build it with a constructor, then adjust it with the setters.

| Field | Default from `new` | Setter | Description |
|-------|---------|--------|-------------|
| `from_radius`, `to_radius` | constructor args | - | Radius at the start and end of each play, in character columns |
| `easing` | `Easing::Linear` | `with_easing(Easing)` | Curve the radius follows |
| `from_strength`, `to_strength` | `1.0`, `1.0` | `with_strength(from, to)` | Strength multiplier at the start and end of each play, interpolated linearly |
| `duration_ticks` | constructor arg | - | Renderer ticks one play lasts; `0` counts as `1`. A one-shot play paints its end state at `start_tick + duration_ticks`, then stops |
| `start_tick` | `0` | `starting_at(tick)` | Renderer phase the animation starts at; nothing paints before it |
| `repeat` | `RippleRepeat::Once` | `with_repeat(RippleRepeat)` | What happens after one play |

Constructors: `RippleAnimation::new(from_radius, to_radius, duration_ticks)`, and the presets `once`, `collapse`, and `looping` with the same arguments and curves as the `RippleRadius` shorthands above. `RippleAnimation::resolve(phase)` returns `Option<(radius, strength)>`.

### `RippleRepeat`

`#[non_exhaustive]`. Default: `Once`.

| Variant | Description |
|---------|-------------|
| `RippleRepeat::Once` | Play once, then paint nothing |
| `RippleRepeat::Loop` | Restart every `duration_ticks` |
| `RippleRepeat::PingPong` | Play forward, then backward, each leg lasting `duration_ticks` |

### `Color` (selected variants)

Full listing: named ANSI colors, `Indexed(u8)`, `Rgb`, `hex` / `hex_u24` helpers. Highlights:

| Variant / form | Description |
|----------------|-------------|
| `Color::Reset` | Terminal default for that attribute (ANSI reset) |
| `Color::Backdrop` | Background-only surface semantic: blank areas clear foreground content but preserve the background color already beneath them |
| `Color::Transparent` | Omit fg/bg when rendering so cells keep the color underneath; in `Style::patch`, does not override the resolved base for that channel |

### `TripleClickSelectionMode`

Used by `TextArea::triple_click_mode(...)` and `DocumentView::triple_click_mode(...)`.

| Variant | Description |
|---------|-------------|
| `TripleClickSelectionMode::Line` | Select the current logical/rendered line **(default)** |
| `TripleClickSelectionMode::Paragraph` | Select the current paragraph bounded by blank lines |

### `HeatmapCellMode`

| Variant | Description |
|---------|-------------|
| `HeatmapCellMode::Background` | Fill each cell with a background color and optional numeric text **(default)** |
| `HeatmapCellMode::Glyph(Arc<str>)` | Draw a centered glyph string over a colored background tile |
| `HeatmapCellMode::GlyphForeground(Arc<str>)` | Draw only the glyph string in the mapped color, leaving the background untouched |

### `HeatmapLegendWidth`

| Variant | Description |
|---------|-------------|
| `HeatmapLegendWidth::Grid` | Align the legend with the heatmap grid start **(default)** |
| `HeatmapLegendWidth::Full` | Let the legend span the full inner width, including the row-label gutter |

### `ActorKind` *(SequenceDiagram)*

| Variant | Description |
|---------|-------------|
| `ActorKind::Participant` | Render as a participant box **(default)** |
| `ActorKind::Actor` | Render as a Mermaid-style stick-figure actor with a label |

### `SequenceDiagramVariant` *(SequenceDiagram)*

| Variant | Description |
|---------|-------------|
| `SequenceDiagramVariant::Boxed` | Render participant headers/footers with boxes **(default)** |
| `SequenceDiagramVariant::Minimal` | Render compact unboxed participant labels; actor labels use `actor_glyph` or the `"○ "` fallback |

### `SequenceDiagramTheme` *(SequenceDiagram)*

`SequenceDiagramTheme` is a public struct for diagram-local styles and glyphs.
Use `SequenceDiagramTheme::classic()` for the default look,
`SequenceDiagramTheme::minimal()` for the compact preset, and
`SequenceDiagramTheme::ascii()` when output must avoid Unicode box-drawing
characters. The theme contains public sub-structs for the customizable glyph and
style groups: `MessageGlyphs`, `FragmentGlyphs`, `LifelineTheme`,
`ActivationTheme`, and `AutonumberTheme`, plus participant/note border slots for
diagram-local chrome.

`MessageStyle` and `FragmentKind` index the per-kind style slots used by
`SequenceDiagram::message_kind_style(...)` and
`SequenceDiagram::fragment_kind_style(...)`.

### Flowchart enums

| Type | Variants |
|------|----------|
| `FlowDirection` | `TopDown` **(default)**, `BottomUp`, `LeftRight`, `RightLeft` |
| `NodeShape` | `Rect` **(default)**, `Round`, `Stadium`, `Subroutine`, `Cylinder`, `Circle`, `Asymmetric`, `Diamond`, `Hexagon`, `Parallelogram`, `ParallelogramAlt`, `Trapezoid`, `TrapezoidAlt`, `DoubleCircle` |
| `EdgeStyle` | `Solid` **(default)**, `Dashed`, `Thick`, `Invisible` |
| `EdgeArrow` | `None`, `Open`, `Filled` **(default)**, `Cross`, `Circle` |

`FlowchartTheme` is a diagram-local glyph/style bundle with `classic()`,
`minimal()`, and `ascii()` presets.

### Gantt diagram enums

`GanttError` reports `InvalidDate`, `DateOverflow`, `InvalidDuration`, `InvalidTaskId`,
`DuplicateTaskId`, `UnresolvedStart`, `MissingDependency` or `CyclicDependency`.
See [validating schedules](widgets/diagrams.md#ganttdiagram).

| Type | Variants |
|------|----------|
| `GanttTaskStatus` | `Pending` **(default)**, `Active`, `Done`, `Critical` |
| `GanttTaskStart` | `Date(GanttDate)`, `After(Arc<str>)` |

`GanttDuration::days(n)` stores day-based task lengths. `GanttTask::milestone()`
marks a zero-duration task rendered as a milestone glyph.

### `MessageStyle` *(SequenceDiagram)*

| Variant | Mermaid form | Description |
|---------|--------------|-------------|
| `MessageStyle::Sync` | `->` / `->>` | Solid request/call arrow |
| `MessageStyle::Async` | `-)` / async arrow | Solid asynchronous/open-head arrow |
| `MessageStyle::SyncReply` | `-->` | Dashed reply arrow with filled head |
| `MessageStyle::AsyncReply` | `-->>` | Dashed reply arrow with open head |
| `MessageStyle::Lost` | `-x` | Message ending in a lost/error marker |
| `MessageStyle::Open` | `-)` | Message ending in an open circle marker |

Prefer constructor helpers such as `SequenceMessage::sync(...)`,
`SequenceMessage::async_(...)`, and `SequenceMessage::reply(...)` unless you need to set a
style directly.

### `FragmentKind` *(SequenceDiagram)*

| Variant | Description |
|---------|-------------|
| `FragmentKind::Loop` | Repeated block (`loop`) |
| `FragmentKind::Alt` | Conditional block with `else` branches (`alt`) |
| `FragmentKind::Opt` | Optional block (`opt`) |
| `FragmentKind::Par` | Parallel block with `and` branches (`par`) |
| `FragmentKind::Critical` | Critical section (`critical`) |
| `FragmentKind::Break` | Break/abort block (`break`) |
| `FragmentKind::Rect` | Background rectangle region (`rect`) |

### `NotePlacement` *(SequenceDiagram)*

| Variant | Description |
|---------|-------------|
| `NotePlacement::LeftOf` | Note box to the left of one actor |
| `NotePlacement::RightOf` | Note box to the right of one actor |
| `NotePlacement::Over` | Note box spanning one or more actors |

---

## Widget Variants

### `ChartSeriesMode`

| Variant | Description |
|---------|-------------|
| `ChartSeriesMode::Line` **(default)** | Connected whole-cell glyphs configured by `point_char` and `line_char` |
| `ChartSeriesMode::Braille` | Dense connected trace using a 2x4 subcell grid per terminal cell |
| `ChartSeriesMode::Bars` | Vertical bars configured by `bar_char` |

### `SpinnerStyle`

| Variant | Frames |
|---------|--------|
| `SpinnerStyle::Dots` **(default)** | `⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏` |
| `SpinnerStyle::Line` | Four-frame line spinner |
| `SpinnerStyle::Circle` | `◐◓◑◒` |
| `SpinnerStyle::Arc` | `◜◠◝◞◡◟` |
| `SpinnerStyle::Braille` | `⣾⣽⣻⢿⡿⣟⣯⣷` |
| `SpinnerStyle::Moon` | `🌑🌒🌓🌔🌕🌖🌗🌘` |
| `SpinnerStyle::Box` | `▖▘▝▗` |
| `SpinnerStyle::Bar` | ` ▂▃▄▅▆▇█▇▆▅▄▃▂ ` |
| `SpinnerStyle::Arrow` | `←↖↑↗→↘↓↙` |
| `SpinnerStyle::Fade` | `█▓▒░▒▓` |
| `SpinnerStyle::Trail` | Moving shaded trail |
| `SpinnerStyle::Earth` | `🌍🌎🌏` |
| `SpinnerStyle::Claude` | `·✢✳✶✻*✻✶✳✢` |
| `SpinnerStyle::OpenCode` | Custom OpenCode-style glowing track |
| `SpinnerStyle::ThreeDot` | Three-dot chase |
| `SpinnerStyle::ThreeDotFade` | Three-dot chase with trail |
| `SpinnerStyle::SquareFade` | Square fill/fade |
| `SpinnerStyle::Lightsaber` | Custom lightsaber ignition/retraction |

### `SpinnerSpeed`

| Variant | Description |
|---------|-------------|
| `SpinnerSpeed::Slow` | Approx. 200 ms per frame |
| `SpinnerSpeed::Normal` **(default)** | Approx. 100 ms per frame |
| `SpinnerSpeed::Fast` | Approx. 50 ms per frame |
| `SpinnerSpeed::Custom { frame_ms }` | Custom milliseconds per frame, quantized to the runtime spinner tick |

### `ItemId`

`ItemId::Text(Arc<str>)` and `ItemId::Number(u64)` are distinct even when
their displayed strings match. Convert from strings, `Arc<str>`, `u64` or
`usize`. IDs are local to the collection. Use `automation_id` separately.

### `AccordionExpansion`

| Variant | Meaning |
|---|---|
| `Single(Option<ItemId>)` | Open one section or none |
| `Multi(BTreeSet<ItemId>)` | Open each section whose unique ID belongs to the set |

### `DraggableTabKind`

| Variant | Description |
|---------|-------------|
| `DraggableTabKind::Tab` | Regular selectable tab **(default)**. Reorderable unless `DraggableTab::reorderable(false)` |
| `DraggableTabKind::Action` | Pinned action item, such as a `+` new-tab button, that emits `on_action` instead of selecting or reordering |

### `DraggableTabBarVariant`

| Variant | Description |
|---------|-------------|
| `DraggableTabBarVariant::Bordered` | Segmented tabs with dividers **(default)** |
| `DraggableTabBarVariant::FrameLine` | One-line frame-like tabs with accent markers |

### `DraggableTabBarOverflow`

| Variant | Description |
|---------|-------------|
| `DraggableTabBarOverflow::Scroll` | Keep natural tab widths and scroll horizontally when tabs overflow **(default)** |
| `DraggableTabBarOverflow::ShrinkThenScroll { min_tab_width }` | Shrink tab labels down to the configured minimum tab width before scrolling |

### `DragReorderMode`

| Variant | Description |
|---------|-------------|
| `DragReorderMode::Live` | Emit reorder events as the drag crosses tab boundaries **(default)** |
| `DragReorderMode::OnDrop` | Preview the reordered tabs in the bar while dragging and emit one reorder event when the mouse is released |

### `DirectDrop`

`tui_lipan::dnd::DirectDrop` is the [positioned copy](drag-and-drop.md#direct-drops)
delivered to the root. Match it with a wildcard for future variants.

| Variant | Meaning |
|---------|---------|
| `Over { position, files }` | Preview local files when `files` is true, otherwise text |
| `Leave` | The drag left or was canceled |
| `Text { position, text }` | Complete UTF-8 string |
| `Files { position, paths }` | Local paths in offer order |

### `DropInsertion`

`tui_lipan::DropInsertion` has two variants, `Before` and `After`. The
[drag and drop event helpers](widgets/input.md#droptarget) resolve a placement
along `DragSlotAxis::Vertical` or `DragSlotAxis::Horizontal`.
`DropInsertion::from_cell(offset, extent)` splits the cell extent at the midpoint.
Use `side.index(target)` for a new item, or `side.move_index(source, target)`
when removing an item from the same list before inserting it again. Pass the
original zero-based indices to both methods.

### `DragPreview`

Visual shown near the pointer during a `DragSource` drag. The enum is exhaustive: a `match` must handle every variant, including `Element`.

| Variant | Description |
|---------|-------------|
| `DragPreview::Label(text)` | Text near the pointer |
| `DragPreview::SourceSnapshot` | Copy of the source cells, floating near the pointer. While `hide_source_while_dragging` is `true`, the source slot follows `drag_slot` |
| `DragPreview::Element` | Live element from `DragSource::preview_element`, reconciled every frame. Positioned with `DragPreviewAnchor` |
| `DragPreview::None` | No floating preview **(default)** |

Migration: a `match` written before `Element` existed needs a `DragPreview::Element` arm (or a wildcard). Prefer `DragSource::preview_element`, `preview_label`, `preview_snapshot`, and `no_preview` when constructing a preview.

### `DragPreviewAnchor`

How a `DragPreview::Element` tracks the pointer. The enum is exhaustive.

| Variant | Description |
|---------|-------------|
| `DragPreviewAnchor::Free` | Follow the pointer using the grab offset **(default)** |
| `DragPreviewAnchor::VerticalRail` | Lock X to the source column and follow pointer Y |
| `DragPreviewAnchor::HorizontalRail` | Lock Y to the source row and follow pointer X |
| `DragPreviewAnchor::CursorOffset(dx, dy)` | Place the preview at `(mouse_x + dx, mouse_y + dy)` |

### `ButtonVariant`

| Variant | Rendered as | Constructor shortcut |
|---------|-------------|---------------------|
| `ButtonVariant::Bracket` | `[ Label ]` **(default)** | `Button::new("Label")` |
| `ButtonVariant::Filled` | Background-filled (no brackets) | `Button::filled("Label")` |
| `ButtonVariant::Outlined` | Border-only (no background) | `Button::outlined("Label")` |

### `NumberInputAction` and `Weekday`

`NumberInputAction` distinguishes `Edit`, `Submit`, `Blur`, `Step` and `Cancel`.
The event retains the last accepted value when an edit or validation attempt
does not commit. See [NumberInput](widgets/input.md#numberinput).

`Weekday` runs from `Sunday` through `Saturday`. `Weekday::ALL` gives the
input order for localized labels. Use [DatePicker](widgets/input.md#datepicker)
to choose the first displayed column.

### `CheckboxVariant`

| Variant | Checked | Unchecked | Indeterminate |
|---------|---------|-----------|---------------|
| `CheckboxVariant::Bracket` **(default)** | `[x]` | `[ ]` | `[-]` |
| `CheckboxVariant::Circle` | `◉` | `○` | `◍` |
| `CheckboxVariant::Box` | `✓` | `☐` | `▣` |
| `CheckboxVariant::Switch` | `●` | `○` | `◐` |
| `CheckboxVariant::Custom { checked, unchecked, indeterminate }` | Custom strings | | |

### `CheckboxState`

| Variant | Description |
|---------|-------------|
| `CheckboxState::Unchecked` | Not checked |
| `CheckboxState::Checked` | Checked |
| `CheckboxState::Indeterminate` | Partial/unknown state |

### `SegmentedActivation`

`Automatic` (default) commits on keyboard movement. `Manual` previews until
Enter, Space or a click. See [SegmentedControl](widgets/input.md#segmentedcontrol).

### `RadioLayout`

| Variant | Description |
|---------|-------------|
| `RadioLayout::Vertical` | Stack options vertically **(default)** |
| `RadioLayout::Horizontal` | Stack options horizontally |

> **Note**: `Radio` uses `CheckboxVariant::Circle` by default (not `Bracket`).

### `ListItemRole`

| Variant | Description |
|---------|-------------|
| `ListItemRole::Normal` | Regular selectable row **(default)** |
| `ListItemRole::Header` | Non-selectable section header |
| `ListItemRole::Spacer` | Non-selectable blank row |

### `ListSymbolPosition`

| Variant | Description |
|---------|-------------|
| `ListSymbolPosition::Left` | Render the symbol in the left symbol column **(default)** |
| `ListSymbolPosition::Right` | Render the symbol immediately after the label content |

### `ListTruncation`

| Variant | Description |
|---------|-------------|
| `ListTruncation::End` | Keep the start of a list description and end it with `…` **(default)** |
| `ListTruncation::Start` | Keep the end of a list description and start it with `…` |

### `DescriptionPlacement` *(SearchPalette)*

| Variant | Description |
|---------|-------------|
| `DescriptionPlacement::Inline` | `label - description` on primary line **(default)** |
| `DescriptionPlacement::Right` | Description in right-aligned slot on primary line |
| `DescriptionPlacement::Above` | Description line above label |
| `DescriptionPlacement::Below` | Description line below label |

### `DescriptionOverflow` *(SearchPalette)*

| Variant | Description |
|---------|-------------|
| `DescriptionOverflow::Truncate` | Keep descriptions on one visual line and truncate with ellipsis **(default)** |
| `DescriptionOverflow::Wrap` | Wrap descriptions across multiple lines for `DescriptionPlacement::Above` and `DescriptionPlacement::Below` |

### `CaseMatching` and `Normalization` *(SearchPalette)*

| Option | Behavior |
|--------|----------|
| `CaseMatching::Smart` | Respect case for terms containing uppercase letters **(default)** |
| `CaseMatching::Ignore` | Ignore case |
| `CaseMatching::Respect` | Require matching case |
| `Normalization::Smart` | Fold common Latin and Greek accents when the fuzzy search term has none **(default)** |
| `Normalization::Never` | Preserve accents |

### `SearchMatchMode` *(SearchPalette, CommandPalette)*

See the [matching matrix](widgets/overlays.md#matching-config) for case,
normalization and typo handling. In `CommandPalette`, `External` displays the
eligible registry entries in category order.

| Variant | Description |
|---------|-------------|
| `SearchMatchMode::External` | Display caller-filtered results in source order. Ignore query, priority, and match cap; no local scoring or highlights. |
| `SearchMatchMode::Fuzzy` | Built-in fuzzy matching across label, aliases, and description; label matches outrank synonym-only alias hits **(default)** |
| `SearchMatchMode::Hybrid` | Exact/prefix/word-prefix/substring/fuzzy tiers evaluated independently per field (label, aliases, description, right-hand hint) and ranked in that priority order; any label hit outranks a synonym-only alias hit; weak scattered fuzzy matches are quality-gated and rejected. See `docs/widgets/overlays.md` (Matching config). |

### `ComboBoxCustomValue`

`ComboBox::custom_value_policy` controls Enter. `Never` (default) accepts only
an enabled suggestion. `WhenNoSelection` accepts nonempty query text if there
is no active suggestion. `PreferQuery` commits nonempty query text even with
a match. An empty query can still commit an active suggestion. Clicking a row
always chooses that enabled option.

### `MultiSelectDescriptionPlacement`

| Variant | Description |
|---------|-------------|
| `MultiSelectDescriptionPlacement::Inline` | `label - description` on primary line **(default)** |
| `MultiSelectDescriptionPlacement::Right` | Description in right-aligned slot on primary line |
| `MultiSelectDescriptionPlacement::Above` | Description line above label |
| `MultiSelectDescriptionPlacement::Below` | Description line below label |

### `MultiSelectDescriptionOverflow`

| Variant | Description |
|---------|-------------|
| `MultiSelectDescriptionOverflow::Truncate` | Keep descriptions on one visual line and truncate with ellipsis **(default)** |
| `MultiSelectDescriptionOverflow::Wrap` | Wrap descriptions across multiple lines for `MultiSelectDescriptionPlacement::Above` and `MultiSelectDescriptionPlacement::Below` |

---

## Focus & Input

### `FocusVisibility`

`App::focus_visibility` controls [keyboard highlights](focus.md#focus-visibility).

| Variant | Behavior |
|---|---|
| `FocusVisibility::Auto` | Hide the pressed control's highlight until keyboard input or a focus change. **Default.** |
| `FocusVisibility::Always` | Keep the highlight after pointer presses. |

### `FocusPolicy`

| Variant | Behavior |
|---------|----------|
| `FocusPolicy::OnDemand` | Start unfocused; Tab, pointer focus, or explicit APIs establish focus. Retain keyed identity across temporary unmounts. **Default.** |
| `FocusPolicy::Auto` | Focus the first eligible target at startup and when no prior target can be restored. |
| `FocusPolicy::Manual` | Disable global Tab traversal, click-to-focus, tag fallback, and first-target fallback. Explicit APIs and capturing-overlay traps remain active. |

### `FocusScope`

| Variant | Behavior |
|---------|----------|
| `FocusScope::None` | Normal inherited traversal. **Default.** |
| `FocusScope::Exclude` | Exclude the subtree from traversal, automatic/pointer focus, and fallback; explicit keyed requests may enter it. |
| `FocusScope::Contain` | Wrap next/previous traversal within the nearest containing ancestor while focus is inside. |

### `FocusSizing`

| Variant | Usage |
|---------|-------|
| `FocusSizing::None` | No focus-aware sizing **(default)** |
| `FocusSizing::Accordion(FocusAccordion { ... })` | Lazygit-style panel resizing |

`FocusSizing` controls stack geometry and is distinct from app-level `FocusPolicy`.

### `Grid` track `Length` (`.rows` / `.columns`)

| Value | Effect |
|-------|--------|
| `Length::Auto` | Track sizes from content (subject to spanning rules) **(default)** |
| `Length::Px(n)` | Fixed track size |
| `Length::Percent(n)` | Resolves against the grid's inner width or height |
| `Length::Flex(n)` | Shares remaining space along that axis with other flex tracks |

Implicit rows are added as `Auto` when auto-flow runs out of space.

### `FocusAccordion`

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `focused_min` | `u16` | `7` | Minimum height for focused child |
| `collapsed` | `u16` | `3` | Height for non-focused children |
| `tiny_collapsed` | `u16` | `1` | Height in tight-space mode |
| `expanded_weight` | `u16` | `2` | Flex weight multiplier for focused child |
| `squash_threshold` | `u16` | `28` | Viewport height to enter squashed mode |
| `tiny_threshold` | `u16` | `21` | Viewport height to enter tiny mode |

### `TextAreaPreset`

`TextArea::preset` applies these settings in builder order. Each enables the
vertical scrollbar and resets literal Tab insertion. Configure custom gutters,
literal tabs and other overrides afterward. Syntax, Vim and callbacks remain
independent.

| Variant | Editing | Layout |
| --- | --- | --- |
| `Prose` | Editable, Tab traverses focus | Wrapped, no line numbers, eight-column literal tabs |
| `Code` | Editable, four-space Tab stops, selection indentation and auto-indent | Unwrapped, numbered, horizontal scrolling, four-column literal tabs |
| `Review` | Read-only, selectable | Wrapped, numbered, eight-column literal tabs |

### `HexAreaEditKind`

`Replace` supplies both byte values, `Insert` supplies only `after` and
`Delete` supplies only `before`. See [binary edit events](events.md#hexareadeltaevent).

### `TextAreaNewlineBinding`

| Variant | Enter key behavior |
|---------|-------------------|
| `TextAreaNewlineBinding::Enter` | Enter inserts newline **(default)** |
| `TextAreaNewlineBinding::ShiftEnter` | Shift+Enter inserts newline |
| `TextAreaNewlineBinding::EnterOrShiftEnter` | Both insert newline |

### `TextAreaLineNumberMode`

Controls how built-in `TextArea` line numbers are displayed when
`TextArea::line_numbers(true)` is enabled.

| Variant | Description |
|---------|-------------|
| `TextAreaLineNumberMode::Absolute` | Show one-based logical line numbers **(default)** |
| `TextAreaLineNumberMode::Relative` | Show Vim-style relative numbers: the cursor line stays absolute and other lines show their distance from it |

### `TextAreaVimMode`

Emitted by `TextArea::on_vim_mode_change` when `TextArea::vim_motions(true)` is
enabled.

| Variant | Description |
|---------|-------------|
| `TextAreaVimMode::Insert` | Plain text insertion mode |
| `TextAreaVimMode::Normal` | Vim-style normal/motion mode; enabled TextAreas start here **(default)** |
| `TextAreaVimMode::Visual` | Vim-style visual selection mode; motions extend the cursor/anchor selection |
| `TextAreaVimMode::VisualLine` | Vim-style linewise visual selection mode; motions extend a whole-logical-line selection |

### `TextAreaVimKeymap` / `TextAreaVimKeyBinding`

Widget-local Vim key remaps for `TextArea::vim_motions(true)`. A
`TextAreaVimKeymap` contains `TextAreaVimKeyBinding` entries that translate
single-key `KeyBindings` into canonical Vim command characters before TextArea
Vim dispatch. These remaps are separate from `keymap.conf` and only run while the
TextArea is not in Insert mode.

### `TextAreaVimConfig` / `TextAreaVimCurrentLineHighlight`

`TextAreaVimConfig` groups Vim-only rendering options used by
`TextArea::vim_config(...)`:

| Field | Description |
|-------|-------------|
| `search_bar_style` | `StyleSlot` for the bottom Vim search/status bar |
| `search_bar_prefix_style` | `StyleSlot` overlay for the Vim search bar prefix icons; unset fields fall through to `search_bar_style` |
| `search_bar_count_style` | `StyleSlot` overlay for Vim search count labels like `[2/5]`; unset fields fall through to `search_bar_style` |
| `search_match_style` | `StyleSlot` patched over visible matches while Vim search feedback is shown |
| `current_search_match_style` | `StyleSlot` patched over the current Vim search match; during pending search this is the match `Enter` would jump to, and after `Enter` it follows `n` / `N` |
| `current_line_highlight` | Optional current-line highlight mode |
| `current_line_style` | `StyleSlot` for current-line highlighting |
| `current_line_number_style` | `StyleSlot` overlay for the current line number/custom gutter row; unset fields fall through to `current_line_style` |

| Variant | Description |
|---------|-------------|
| `TextAreaVimCurrentLineHighlight::Off` | Disable current-line highlighting **(default)** |
| `TextAreaVimCurrentLineHighlight::Content` | Highlight only text content rows for the cursor's logical line |
| `TextAreaVimCurrentLineHighlight::Full` | Highlight the full inner row, including line numbers or custom gutter |

### `KeyEventKind`

What a key did in a [`KeyEvent`](events.md#keyevent): `Press` **(default)**, `Repeat`, `Release`.

### `ModifierSide` / `ModifierSides`

Which physical key of a modifier pair is held, per modifier (`ModifierSides { shift, ctrl, alt,
super_key }`). See [keyboard events](events.md#keyevent).

| Variant | Meaning |
| --- | --- |
| `Unknown` | No side is known **(default)** |
| `Left` | Only the left key is held |
| `Right` | Only the right key is held; for Alt this includes AltGr |
| `Both` | Both keys are held |

### `KeyCode` keys apps are not dispatched

Besides text, editing, navigation and `F(1..=35)` keys, `KeyCode` names keys that reach only a
handler that asks for every key event: `CapsLock`, `ScrollLock`, `NumLock`, `PrintScreen`, `Pause`,
`Menu`, `Media(MediaKey)`, `Modifier(ModifierKey)` and `Unidentified`.

| Type | Variants |
| --- | --- |
| `ModifierKey` | `LeftShift`, `RightShift`, `LeftControl`, `RightControl`, `LeftAlt`, `RightAlt`, `LeftSuper`, `RightSuper`, `LeftHyper`, `RightHyper`, `LeftMeta`, `RightMeta`, `AltGraph`, `IsoLevel5Shift` |
| `MediaKey` | `Play`, `Pause`, `PlayPause`, `Reverse`, `Stop`, `FastForward`, `Rewind`, `TrackNext`, `TrackPrevious`, `Record`, `LowerVolume`, `RaiseVolume`, `MuteVolume` |

### `PhysicalKey`

A key's position, named by the [W3C UI Events `code`](https://www.w3.org/TR/uievents-code/) of the
US key there (`KeyA`, `Digit1`, `Numpad5`, `F(n)`, ...). `PhysicalKey::from_code("KeyA")` parses the
W3C name, and `us_char()` is what the key types on a US layout.

### `KeyBinding` / `KeyBindings`

Public shortcut binding types from `tui_lipan::input`. Parsing: **whitespace** = chord steps, **comma** = alternatives. See [`keybindings.md`](keybindings.md).

| Type | Description |
|------|-------------|
| `KeyBinding` | One shortcut or chord (`FromStr`, `Display`, `from_key_event`, `matches_sequence`, `conflicts_with`, `is_chord`, `step_count`, `label`, `to_source`, `canonical`, `canonical_lowercase`) |
| `KeyBindings` | Comma-separated alternatives (`FromStr`, `Display`, `label`, `to_source`, `canonical_lowercase`, `iter`, `primary`, `is_empty`, `len`) |
| `ChordMatcher<T>` | Stateful incremental matcher for chords (`feed`, `continue_chord`, `reset`, `is_pending`) |
| `ChordResult<T>` | `None` / `Pending` / `Matched` from `ChordMatcher::feed` |
| `KeyBindingParseError` | Parse error type for invalid binding strings |

`label()` and `Display` give keycap notation for people, `to_source()` the stable spelling for
config files, and `canonical()` the identity string; see
[`keybindings.md`](keybindings.md#three-string-forms). String helpers:

- `format_binding(...)` / `format_bindings(...)` return labels
- `format_binding_lowercase(...)` / `format_bindings_lowercase(...)` return lowercase canonical text
- `KeyMods::label()` writes held modifiers in label order (`Ctrl+Shift`)
- `set_modifier_names(...)` picks what labels call Alt and Super: `ModifierNames::Standard` (`Alt`,
  `Super`), `Mac` (`Option`, `Cmd`) or `native()` for the current system

### `SentinelId`

Opaque `Copy` id for a custom inline sentinel. `SentinelId::UNKNOWN` is `0` when no id was set on a removed token. New ids are assigned by `insert_sentinel` (via internal `SentinelId::next()`).

### `SentinelEvent`

| Variant | Payload | When |
|---------|---------|------|
| `SentinelEvent::Deleted { id, sentinel }` | Stable id (or `UNKNOWN`), full `TextAreaSentinel` including payload | User edit removed the sentinel char from the buffer |

Emitted by: `TextArea::on_sentinel_event` (batched).

### `TextAreaSentinel`

Builder-style struct (not an enum): `new(label)`, `style`, `focus_style`, `hover_style`, `payload<T>(data)`, `id(SentinelId)`, `get_payload`, `sentinel_id`. Equality compares label, styles, and id (payload is ignored).

### `TextAreaSentinelClickKind`

| Variant | Payload | When |
|---------|---------|------|
| `TextAreaSentinelClickKind::Image { index, image }` | Inline image index and `ImageContent` | User clicked an inline image placeholder |
| `TextAreaSentinelClickKind::Custom { index, id, sentinel }` | Custom sentinel index, stable id, and metadata including payload | User clicked a custom sentinel label |

### `TextAreaSnapshot`

| Field | Description |
|-------|-------------|
| `value`, `cursor`, `anchor` | Buffer and caret state |
| `sentinels` | Parallel custom sentinel metadata |
| `images`, `image_mode` | Same fields as on `TextArea` |

Methods: `TextAreaSnapshot::capture(&TextArea)`, `apply(self, TextArea) -> TextArea`, `diff(&self, &Self) -> Vec<SentinelEvent>` (stable ids removed between snapshots).

### `TextAreaImageMode` *(requires feature `image`)*

| Variant | Description |
|---------|-------------|
| `TextAreaImageMode::Inline` | Unicode PUA sentinels embedded in text value |
| `TextAreaImageMode::Attachment` | Images in separate list; text value unchanged |

---

## Visibility animation

`VisibilityAnimationPhase` describes visibility direction for overlay and inline custom effects:

| Variant | Meaning |
| --- | --- |
| `Entering` | Becoming visible, including a reversal of an unfinished exit |
| `Visible` | Fully visible with no lifecycle transition running |
| `Exiting` | Closing content retained while becoming hidden |

`VisibilityAnimationContext` provides `progress` in `[0, 1]` and `phase`. It and the phase enum are
non-exhaustive so additional inputs and phases can be added without changing existing factories.
See [modal animation](widgets/overlays.md#animate-a-modal-or-picker).

## Overlay & Toast

### `CheckPlacement`

| Variant | Position |
|---------|----------|
| `CheckPlacement::Leading` | In the icon gutter, taking precedence over the action’s icon **(default)** |
| `CheckPlacement::Trailing` | After any shortcut detail, aligned with submenu arrows; icons stay on the left |

### `ToastPlacement`

| Variant | Position |
|---------|----------|
| `ToastPlacement::TopStart` | Top-left |
| `ToastPlacement::TopCenter` | Top-center |
| `ToastPlacement::TopEnd` | Top-right |
| `ToastPlacement::BottomStart` | Bottom-left |
| `ToastPlacement::BottomCenter` | Bottom-center |
| `ToastPlacement::BottomEnd` | Bottom-right **(default)** |

### `ToastCopyAffordance`

| Variant | Behavior |
|---------|----------|
| `ToastCopyAffordance::None` | No visual copy control; copyable toasts still copy on right-click |
| `ToastCopyAffordance::BorderGlyph` | Show a copy glyph in the top border when the toast has a border **(default)** |

---

## App Configuration

### `ContrastPolicy`

Used by `App::contrast_policy(...)`, widget-level `.contrast_policy(...)` builders, and `Style::contrast_policy(...)` for per-style overrides.

| Variant | Behavior |
|---------|----------|
| `ContrastPolicy::Wcag` | Auto-adjust low-contrast text using WCAG 2.1 contrast **(default)** |
| `ContrastPolicy::BlackOrWhite` | Keep the current foreground if it already passes WCAG; otherwise snap to black or white |
| `ContrastPolicy::Apca` | Auto-adjust using APCA perceptual contrast |
| `ContrastPolicy::Off` | Preserve explicit colors exactly |

### `TaskPolicy`

| Variant | Behavior |
|---------|----------|
| `TaskPolicy::QueueAll` | Enqueue every task; native workers may run same-key tasks concurrently |
| `TaskPolicy::DropIfRunning` | Ignore new task while one with same key is running without cancelling the active task |
| `TaskPolicy::LatestOnly` | Keep only newest pending task, cancel the active token, and cancel replaced pending tokens |

`LatestOnly` cancellation is cooperative. Background work must poll its
`CommandLink` / `CancellationToken` and use `send_if_not_cancelled` to avoid
delivering stale messages.

### `ResourceState<'a, V, E>`

Returned by [`Resource::state`](components.md#keyed-async-resources) for the active key.

| Variant | Meaning |
|---------|---------|
| `ResourceState::Idle` | No key selected yet, or cleared / cancelled with no value |
| `ResourceState::Loading` | Active key is fetching with no value available yet |
| `ResourceState::Ready(&'a V)` | Active key has a settled value and no active fetch or error |
| `ResourceState::Refreshing(&'a V)` | Active key is re-fetching while keeping its previous value visible |
| `ResourceState::Error { error, stale }` | Latest fetch failed; `stale` retains the previous value when a refresh failed |

---

## Data Widgets

### `TreeExpansionMode`

Used by `TreeNode::expansion_mode(...)`. Expansion behavior is separate from the node's
`expanded(bool)` state.

| Variant | Behavior |
|---------|----------|
| `Auto` | Infer collapsibility from children; empty nodes are leaves **(default)** |
| `Collapsible` | Allow expansion/collapse even when lazy children are not loaded |
| `AlwaysOpen` | Keep children visible with no arrow, keeping the arrow column; collapse actions emit no toggle |

### `IndentStyle`

Used by `Tree::indent_style(...)` and inherited by `FileTree` for hierarchy
guide glyphs.

| Variant | Glyphs |
|---------|--------|
| `IndentStyle::None` | No guides; reserves indentation |
| `IndentStyle::Line` | `│` on every sibling |
| `IndentStyle::LineCapped` | `│`, with `└` on the last sibling |
| `IndentStyle::LineCappedRounded` | `│`, with `╰` on the last sibling |
| `IndentStyle::Branch` | `├`, `└`, extended with `─` to fill the indentation width |
| `IndentStyle::BranchRounded` | `├`, `╰`, extended with `─` to fill the indentation width |

Indentation sets the exact cells per depth, independently of guide style, arrows, and icons.
At width one, branches are `├`/`└`; at width three they are `├──`/`└──`.
Capped lines keep the rest of each indentation level blank. Width zero draws no guides.

Migration: replace `Short` and `Long` with `Branch`, and `ShortRounded` and `LongRounded` with
`BranchRounded`. Connector length now follows indentation width. Use `LineCapped` or
`LineCappedRounded` for vertical guides that end with an elbow but have no horizontal branches.

### `FileTreeChangeView`

| Variant | Description |
|---------|-------------|
| `FileTreeChangeView::AllFiles` | Browse all files under the configured root **(default)** |
| `FileTreeChangeView::ChangedOnly` | Show only changed paths and ancestor directories from the configured change source |

`FileTreeGitView` is a compatibility alias for `FileTreeChangeView`.

### `FileTreeEntrySource`

| Variant | Description |
|---------|-------------|
| `FileTreeEntrySource::Local` | Enumerate the local filesystem **(default)** |
| `FileTreeEntrySource::Provided(Vec<FileTreeDirectoryListing>)` | Use completed directory listings supplied by the application; absent listings are pending and requested asynchronously |

### `FileTreeRefreshPolicy`

| Variant | Description |
|---------|-------------|
| `FileTreeRefreshPolicy::Manual` | Refresh only when `entry_refresh_token` or `git_refresh_token` changes **(default)** |
| `FileTreeRefreshPolicy::Polling(Duration)` | Reread the root, expanded directories, and Git status at this interval (at least 100 ms) |
| `FileTreeRefreshPolicy::Watch` | Watch the root and expanded directories and reread a directory shortly after it changes; with Git status shown, also watch every directory whose contents can change `git status` and the repository metadata. A 30 s full reread repairs missed events, 5 s while anything cannot be watched. Needs the `file-tree-watch` feature, otherwise polls every 5 s |

The policy applies to local entries only; provided entry sources ignore it.

`FileTreeDirectoryListing::new(path, entries)` supplies one successful directory result.
`FileTreeDirectoryListing::error(path, error)` supplies a failed result. Each `FileTreeEntry`
contains its relative name, directory and symlink flags, an optional symlink target, optional
`GitFileStatus`, and ignore state. Use `FileTreeEntry::file(name)` or
`FileTreeEntry::directory(name)` and the `.symlink(...)`, `.symlink_target(...)`,
`.git_status(...)`, and `.ignored(...)` builders. `.symlink_target(...)` is what a provided tree
shows after a link's name, since the widget cannot follow a link that lives on another host.
Successful listing entries are retained as a shared `Arc<[FileTreeEntry]>`, so cloning widget props
does not clone every child entry.

Provided listing, change, reveal, selection, expansion, and style paths use the root's path flavor,
so POSIX roots remain POSIX on Windows clients and Windows roots remain Windows on POSIX clients.
Relative roots continue to resolve against the local current directory.

### `FileTreeChangeSource`

| Variant | Description |
|---------|-------------|
| `FileTreeChangeSource::Git` | Read change data from the local git repository **(default)** |
| `FileTreeChangeSource::Provided(Vec<FileTreeChange>)` | Use application/backend-provided change rows; does not require local git and may include virtual, nonexistent, or deleted paths |

### `FileTreeGitStatusCache`

Clone an app-owned `FileTreeGitStatusCache` into `FileTree::git_status_cache(...)` for trees that
replace one another. It keeps the last successful local Git snapshot visible across mounts while a
fresh scan runs in the background. `new()` retains eight repository/mode snapshots;
`with_capacity(...)` sets another bounded capacity, and `clear()` drops retained data.

### `FileTreeChangeStatus`

| Variant | Description |
|---------|-------------|
| `FileTreeChangeStatus::Modified` | Existing path has modifications |
| `FileTreeChangeStatus::Added` | Path is newly added |
| `FileTreeChangeStatus::Deleted` | Path was deleted and may not exist on disk |
| `FileTreeChangeStatus::Renamed` | Path was renamed |
| `FileTreeChangeStatus::Untracked` | Path is untracked by the source |
| `FileTreeChangeStatus::Conflicted` | Path has a conflict |

### `FileTreeChange`

`FileTreeChange::new(path, status)` creates a provided change row. Builder
methods include `.kind(FileKind)`, `.diff_stat(additions, deletions)`,
`.additions(...)`, `.deletions(...)`, and `.staged(...)`.

### `FileTreeItemStyle`

Path-specific FileTree decoration style used by `FileTree::path_style(...)` and
`FileTree::path_styles(...)`. `FileTreeItemStyle::new()` starts empty; builder
methods `.row(...)`, `.icon(...)`, `.label(...)`, and `.suffix(...)` set optional
styles for the whole row, leading icon, name label, and right-side metadata
suffix independently.

### `FileTreeSuffixPriority`

Controls what wins when a FileTree row is too narrow for both the label and
right-aligned change metadata.

| Variant | Description |
|---------|-------------|
| `FileTreeSuffixPriority::Label` | Preserve the label and truncate suffix metadata first **(default)** |
| `FileTreeSuffixPriority::Suffix` | Preserve suffix metadata such as `+30 -21 M` and truncate the label first |

---

## Diff View *(feature `diff-view`)*

### `DiffViewMode`

| Variant | Description |
|---------|-------------|
| `DiffViewMode::Split` | Side-by-side view **(default)** |
| `DiffViewMode::Unified` | Unified view |

### `DiffViewBackend`

| Variant | Description |
|---------|-------------|
| `DiffViewBackend::TextArea` | TextArea-backed rendering (default, editable supported) |
| `DiffViewBackend::DocumentView` | DocumentView-backed rendering (read-only optimized) |

### `DiffPane`

| Variant | Description |
|---------|-------------|
| `DiffPane::Left` | Left pane in split mode |
| `DiffPane::Right` | Right pane in split mode |
| `DiffPane::Unified` | Unified pane |

### `DiffLineSide`

| Variant | Description |
|---------|-------------|
| `DiffLineSide::Old` | Resolve an inline anchor through its original/source line |
| `DiffLineSide::New` | Resolve an inline anchor through its modified/source line **(default)** |

The preferred side keeps a comment attached to the clicked half of a split
replacement when switching to unified mode, where removed and added rows are
rendered separately.

### `DiffLineRange`

Inclusive source range used by multiline review comments:

```rust
pub struct DiffLineRange {
    pub start: DiffLineAnchor,
    pub end: DiffLineAnchor,
}
```

`DiffLineRange::new(start, end)` orders endpoints that use the same source side.
`DiffLineRange::single(anchor)` creates a one-row range. Patch ranges are valid
only when both endpoints have the same `hunk_index`.

### `DiffContextSeparatorDirection`

| Variant | Description |
|---------|-------------|
| `DiffContextSeparatorDirection::Above` | Hidden context appears above the visible hunk |
| `DiffContextSeparatorDirection::Below` | Hidden context appears below the visible hunk |
| `DiffContextSeparatorDirection::Between` | Hidden context appears between two visible hunks |

### `DiffContextRange`

Stable identifier for a collapsed unchanged range. Line numbers are git-style,
1-based, and inclusive when present.

```rust
pub struct DiffContextRange {
    pub old_start: Option<usize>,
    pub old_end: Option<usize>,
    pub new_start: Option<usize>,
    pub new_end: Option<usize>,
}
```

### `DiffHunkAnchor`

Logical navigation anchor for one parsed unified-patch hunk. `logical_line` is a
zero-based rendered source row before soft wrapping; `DiffView::scroll_to_hunk`
uses this row and lets the active backend resolve the final visual row.

```rust
pub struct DiffHunkAnchor {
    pub pane: DiffPane,
    pub index: usize,
    pub old_start: Option<usize>,
    pub new_start: Option<usize>,
    pub logical_line: usize,
}
```

---

## Utility Types

### `GridPos`

A position in a 2D grid, used for mouse-driven selection in grid-like UIs.

```rust
pub struct GridPos {
    pub row: usize,  // Zero-based row index
    pub col: usize,  // Zero-based column index
}
```

### `GridSelection`

A 2D range selection with anchor (start) and cursor (current) positions.

| Method | Returns | Description |
|--------|---------|-------------|
| `new(pos)` | `GridSelection` | Create a new single-point selection |
| `extend_to(pos)` | - | Extend selection to a new cursor position |
| `normalized()` | `(GridPos, GridPos)` | Get ordered `(start, end)` where start <= end |
| `is_empty()` | `bool` | Check if anchor equals cursor |
| `contains(row, col)` | `bool` | Check if a cell is within the selection |
| `extract_text(lines)` | `String` | Extract selected text from a slice of line strings |
| `columns_for_row(row, line_width)` | `Option<(usize, usize)>` | Get selected column range for a row (for rendering) |

### `GridSelectionEvent`

```rust
pub struct GridSelectionEvent {
    pub selection: Option<GridSelection>,
    pub text: Option<String>,
}
```

---

## Element Helpers

| Expression | Description |
|-----------|-------------|
| `Element::empty()` | Empty placeholder (use in `if/else` branches) |
| `widget.into()` | Convert any widget into `Element` |
| `widget.key("my-key")` | Assign stable identity for reconciliation/focus |
## TextArea editor primitive enums

- `TextAreaDecorationKind`: `Range`, `WholeLine`, `Underline`.
  Byte offsets remain canonical. `Underline` applies the supplied style and
  enables underline automatically.
- `VirtualTextPlacement`: `Inline`, `Eol`. Inline virtual text shifts visual
  columns before the anchor byte; EOL virtual text appends after a logical line's
  final visual row without affecting wrapping.
- `TextAreaStateChangeReason`: `Edit`, `SelectionChange`, `CursorMove`,
  `Scroll`, `VimModeChange`.

## TerminalContextMenuPolicy

Controls right-button routing inside terminal content on `Terminal` and `ManagedTerminal`.

| Variant | Behavior |
|---------|----------|
| `MenuFirst` (default) | Menu handlers have priority over terminal mouse forwarding. |
| `ApplicationFirst { override_mods, open_when_untracked }` | PTY forwarding takes priority while the child is tracking, except when Shift is held, the terminal menu override matches, or an ancestor captures the modifiers. `open_when_untracked` enables the terminal menu when no child can receive the press. |

## Terminal mutations and retained graphics identities

`TerminalMutation` reports completed parser operations. See
[the terminal guide](widgets/terminal.md#completed-parser-mutations) for accumulation and migration
from the old unit-returning `process_bytes` signature.

| Type | Values or fields |
|------|------------------|
| `TerminalDamage` | `None` (default), `Rows(Vec<DamagedRow>)`, `Full` |
| `DamagedRow` | `row`, `left`, `right`; column endpoints are inclusive |
| `GraphicsDamage` | `None` (default), `Sources`, `Placements`, `SourcesAndPlacements`, `Reset` |
| `TerminalMutation` | `cells`, `graphics`, `cursor_changed`, `title_changed`, `modes_changed`, `semantic_changed`, `clipboard_events`, `responses` |

These types are exported from the crate root with `terminal` enabled.

The following types also require `terminal-images`:

| Type | Values or fields |
|------|------------------|
| `ImageSourceKey` | `screen_lifetime`, `producer_image_id`, `incarnation` |
| `ImageSourceRevision` | Tuple wrapper around a monotonic `u64` revision |
| `ImagePlacementIdentity` | `Unassigned` (default), `Cursor(u64)`, `Placeholder { grid_lifetime, producer_placement_id, line, column, alternate }` |
| `ImagePlacementKey` | `source: ImageSourceKey`, `placement: ImagePlacementIdentity` |

Cursor identities survive movement and source retransmission until the placement is deleted.
Placeholder identities describe the virtual placement origin in absolute retained grid coordinates.
`Unassigned` denotes an image placement without parser identity. These logical identities do not
expose the host terminal's image or placement IDs.

### Named-image media

With `terminal-images`, `GraphicsMediaPolicy` selects accepted file and consuming media.
`GraphicsRelayPolicy` selects recorded output: `None` preserves names, `NamedAsFiles` names
the screen's own immutable snapshots of eligible raw `t=f`/`t=t`/`t=s` pixels with `t=f`, `Consuming` inlines
`t=t`/`t=s`, and `All` also inlines `t=f`. `TerminalMediaWork` runs acquisition, decoding or
snapshotting, and relay construction on a worker. `TerminalPreparedInput` returns one prepared input prefix for
commit through its owning screen. `TerminalOutputTransaction::media` carries owning
`TerminalOutputMedia` bindings with byte ranges and `TerminalImmutableFile` handles. Trusted local
readers acquire private links and pass bindings to `prepare_immutable_media_input`; keep the
sender's handles until acquisition or discard is acknowledged. Literal transactions without files
must initialize `media: Vec::new()`. See [terminal images](widgets/terminal-images.md).

### Terminal presentation

With `terminal`, `PresentedTerminal` contains `stable_terminal_id: u64` and `token: u64`.
`TerminalPresentationSubscription` unregisters a successful-host-frame observer when dropped.
`UpdateLevel::TerminalGraphics` requests native scene reconciliation and widens automatically when
composition or plan invalidation requires terminal paint.

`TerminalGraphicsMetrics` contains cumulative parser, native-scene and host-frame counters plus
bounded successful frame interval percentiles. See [performance guidance](perf.md#terminal-graphics-aggregates).

## ClipboardContent

Content in `TerminalPasteEvent::content` and read by `ClipboardHandle::read_content`:

| Variant | Payload |
| --- | --- |
| `Text` | `String` |
| `Image` | `ImageContent` |
| `Files` | `Vec<PathBuf>` |

## PasteOrigin

| Variant | Meaning |
| --- | --- |
| `Clipboard` | Framework clipboard shortcut, mouse paste, or application clipboard command |
| `Terminal` | Outer-terminal paste event, which may contain plain text or a file-drop path |

`TerminalPasteEvent` contains this origin alongside its `ClipboardContent` payload.

## PointerShape

`PointerShape` controls the mouse pointer independently of `CaretShape`, which controls the text
insertion cursor. It is available from the crate root and `tui_lipan::style`.

The variants use the OSC 22 / CSS names in PascalCase: `Alias`, `AllScroll`, `Cell`, `Copy`,
`Crosshair`, `Default`, `EResize`, `EwResize`, `Grab`, `Grabbing`, `Help`, `Move`, `NResize`,
`NeResize`, `NeswResize`, `NoDrop`, `NotAllowed`, `NsResize`, `NwResize`, `NwseResize`, `Pointer`,
`Progress`, `SResize`, `SeResize`, `SwResize`, `Text`, `VerticalText`, `WResize`, `Wait`, `ZoomIn`,
and `ZoomOut`. `Default` selects the host's arrow-style default. An absent override lets the widget
choose automatically. `as_str()` returns the protocol name and `from_name()` parses a standard
name, returning `None` for an unknown name. `AllScroll` reaches the host as the X11 name `fleur`,
because kitty drops `all-scroll` but shows `fleur` as `move`; `from_name()` also accepts `fleur`, so
a nested application keeps its shape.

## FlowchartItemEvent

`Flowchart::on_context_menu` receives `(FlowchartItemEvent, MouseEvent)`.
The non-exhaustive enum identifies the item under the pointer:

| Variant | Payload |
|---------|---------|
| `Node` | `FlowchartNodeEvent`, including node id and label |
| `Edge` | `FlowchartEdgeEvent`, including edge index, endpoints and optional label |
| `Subgraph` | `FlowchartSubgraphEvent`, including subgraph id and label |

Available from the crate root (`tui_lipan::FlowchartItemEvent`).

## AsciiPlayback

Import `tui_lipan::AsciiPlayback` for [ASCII canvas sequences](widgets/display.md#frame-sequence-api).

| Mode | Behavior |
| --- | --- |
| `Manual` | Default. Hold the selected frame |
| `Once` | Start at the selected frame and hold the final frame |
| `Loop` | Start at the selected frame and wrap to frame zero |

`AnimationFrame::duration(ms)` sets the delay before advancing. An omitted duration
holds indefinitely, even in a loop. A zero delay counts as one millisecond.

## MarkdownSpacing

`Copy + Eq + Hash` struct of vertical block-spacing rules for `MarkdownFormatter` and `DocumentView::markdown_spacing(...)` (requires the `markdown` feature). Start from a preset and override fields with struct update syntax:

```rust
use tui_lipan::{MarkdownSpacing, SourceSpacing};

let spacing = MarkdownSpacing {
    heading_after: SourceSpacing::Never,
    ..MarkdownSpacing::BALANCED
};
```

| Field | `BALANCED` **(default)** | `LOOSE` | `COMPACT` | Applies to |
|-------|----------|---------|-----------|------------|
| `between_blocks` | `WhenPresent` | `WhenPresent` | `Never` | Any boundary no other rule covers (paragraphs, lists, tables, …) |
| `heading_before` | `Always` | `WhenPresent` | `Never` | Above a heading |
| `heading_after` | `Always` | `WhenPresent` | `Never` | Below a heading |
| `consecutive_headings` | `WhenPresent` | `WhenPresent` | `Never` | Between two headings |
| `fenced_block_before` | `Always` | `Always` | `Never` | Above a fenced code or diagram block, including right after a heading |
| `horizontal_rules_absorb_spacing` | `true` | `false` | `true` | Keeps rules flush with their neighbours |
| `attach_colon_lead_ins` | `true` | `false` | `true` | Keeps `Bullets:`-style paragraphs flush with a following list/code/diagram/table/blockquote |

Each boundary uses the first rule that applies: the two `bool` rules, then `consecutive_headings`, `fenced_block_before`, `heading_after`, `heading_before`, and finally `between_blocks`. So `Never` on any field really means never there. Runs of blank source lines always collapse to one row, and leading/trailing blank lines are trimmed.

Available from the crate root (`tui_lipan::MarkdownSpacing`).

## SourceSpacing

Whether a Markdown block boundary gets a blank row, used by `MarkdownSpacing` fields:

| Variant | Behavior |
|---------|----------|
| `Never` | Never insert a blank row, even when the source has one |
| `WhenPresent` | Insert a blank row only when the source has a blank line there |
| `Always` | Always insert a blank row |

Available from the crate root (`tui_lipan::SourceSpacing`).

## CodeBlockPadding

Vertical padding rendered above and below fenced code blocks in `DocumentView::code_block_padding(...)`:

| Variant | Behavior |
|---------|----------|
| `None` **(default)** | No extra vertical padding rows |
| `HalfBlock` | Half-cell top (`▄`) and bottom (`▀`) extensions painted in the code block's background color over the surrounding canvas background |
| `Full` | One blank row painted in the code block's background color above and below |

Available from the crate root (`tui_lipan::CodeBlockPadding`).

## CodeBlockHeader

Optional language header row rendered at the top of fenced code blocks in `DocumentView::code_block_header(...)`:

| Variant | Behavior |
|---------|----------|
| `None` **(default)** | Do not render a language header row |
| `Label` | Render the fence language tag (for example `rust` or `sh`) when present |
| `Icon` | Render only the matching Nerd Font icon from `Theme::file_icons`, falling back to the plain label when no icon is registered |
| `IconAndLabel` | Render the matching Nerd Font icon from `Theme::file_icons` (via `utils::language_icon_span`) followed by the language label, falling back to the plain label when no icon is registered |

Available from the crate root (`tui_lipan::CodeBlockHeader`).
