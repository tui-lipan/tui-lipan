# Quick Start

Create a project, add `tui-lipan`, and run a working app in a few minutes. The reference sections
after it cover imports, feature flags, prototyping, configuration, and debugging.

For a coding agent, [pick a workflow](agents.md) and [check the starter app](agent-checks.md) headlessly.

## Create a project

```bash
cargo new counter
cd counter
cargo add tui-lipan
```

`tui-lipan` needs Rust 1.96 or newer.

## Try the CLI

Install the `lipan` command to explore widgets and start projects.

```bash
cargo install lipan-cli
lipan doctor
lipan playground
lipan new my-counter
cd my-counter
lipan check
lipan run
```

The playground has an editable preview for every renderable widget in the
[index](widgets/index.md), including diagrams and widgets behind Cargo features.
When a preview requires a feature, the copied code names it in a comment.
Enable that feature on your `tui-lipan` dependency before pasting the example.

Press `f` (or
`Ctrl+K`) to search widgets by name, category or keyword, `1`–`6` or
`Tab`/arrows to pick directly, `+`/`-` and `v` for quick adjustments, `r` to
reset properties, `t` to pick a preview theme (`T` to cycle), `s` to cycle
preview sizes (`[`/`]` for width, `{`/`}` for height), and `c` to copy the Rust
builder code for the current preview. Press `g` to open the active widget's
guide, `/` to search the full bundled widget reference offline, `Enter` to read
a topic, `Esc` to return, and `q` to quit.

`doctor` reports the Rust tools, terminal streams and color settings.
`new` creates a fresh Cargo project that depends on the current release series,
with stable automation IDs (`count`, `add`) and a cross-platform `TestBackend`
unit test. Pass `--agent` (`lipan new --agent my-counter` or
`lipan new my-counter --agent`) to also generate a compact project `AGENTS.md`
and a ready-to-run `scenarios/add.yaml` for
`lipan verify --scenario scenarios/add.yaml --json` on Unix.
It refuses to overwrite an existing directory. `check` and `run` invoke
Cargo in the current directory. Use them only in projects you trust.

### Reload a running app

Run `lipan dev` in a trusted Cargo project that uses the native
`App::new().mount(...).run()` entry point. Keep editing Rust while the app
runs. Cargo builds in the background. The old app keeps accepting input
until the build succeeds. Quitting the app stops the watcher.

```bash
lipan dev
lipan dev -p my-app --bin editor -- --read-only
lipan dev --watch assets --watch ../shared/src --explain-restore
```

The command enables `tui-lipan/dev-reload` for the build. With a renamed
dependency, pass `--features alias/dev-reload` using your local name.
Choose a single executable with `--bin` or `--example` when needed. Put
app arguments after `--`. The watcher checks Rust source files, `Cargo.toml`
and `.cargo/config.toml` in the workspace. It skips build output, hidden
directories other than `.cargo`, and `node_modules`. If another edit arrives
during a rebuild, the watcher discards the obsolete result and waits for
the edits to settle. The current app keeps accepting input.

Repeat `--watch PATH` for existing files and directories, including assets
and sibling crates. Paths are relative to the directory you run the command
from. Directories include non-Rust files recursively with the same exclusions
and skip `Cargo.lock`. An asset edit restarts the app even if Cargo reuses
the binary. Keep logs and app-generated files outside watched directories to
avoid rebuild loops. Restart the command if you change the target directory.

The startup line tracks Cargo activity and elapsed time. The CLI then shows
the workspace and private build log path. Set `NO_COLOR=1` for monochrome
output. Redirect stderr for a plain log with build errors, process IDs and
reload times measured from the start of each rebuild to the new app's
readiness signal.

An initial build error exits with diagnostics. After launch, a failed build
leaves the current app running. Fullscreen apps show the first error, its
location when available, and the build log path. Right-click the notification
to copy the path or click to dismiss. The private log lasts for the session.

Use `--explain-restore` for a [summary of restored and skipped state](components.md#development-reload).
Redirected stderr gets a report on each replacement. On a terminal the CLI
prints the last report after the app exits. To follow individual attempts
from another pane, use [`--events-jsonl FILE`](automation.md#inspect-a-development-reload).

On Unix, add [`--verify scenarios/`](automation.md#verify-on-save) to run
UI checks on each build. Add `--json` for a headless watch with one event
per line on stdout.

A successful edit starts a new process in the same terminal. On Unix and
Windows consoles with VT processing, including Windows Terminal using
ConPTY, the last fullscreen frame stays visible until the replacement
paints. With redirected output or unsupported Windows consoles, the old
app releases the screen as usual before the new app starts. Give controls
[stable keys](focus.md#development-reload) for focus and scrolling. Implement
[component reload hooks](components.md#development-reload) to keep data such
as open panels, form drafts and selections. Components without hooks start
with fresh local state. Startup and shutdown code runs on every replacement.
Keep side effects repeatable and reconnect any live resources in the new
process. Save only non-sensitive data. The temporary checkpoint includes
keys and is limited to 8 MiB after encoding. If the checkpoint cannot be
saved the current app stays open.

The CLI keeps a private copy of the last working executable and its
checkpoint until the replacement confirms readiness. If the new build
cannot launch, exits with an error before readiness or takes over 30 seconds
to start, the CLI retries the old build once with the same arguments and
checkpoint. A successful recovery keeps watching for fixes. If recovery
also fails, the session ends. External side effects and changes to files
such as themes survive a rollback. A normal quit always stops watching.
On Windows the CLI runs a temporary copy so Cargo can replace the original.

Try it from this repository with `cargo run -p lipan-cli -- dev --example dev_reload`.
Type a draft, move focus to the button, edit its label in
[`examples/dev_reload.rs`](../examples/dev_reload.rs) and save. The text,
selection and button focus should survive. Esc quits.

## Write your first app

Replace `src/main.rs` with a counter: a component with state, two messages, and a view.

```rust
use tui_lipan::prelude::*;

struct Counter;

#[derive(Default)]
struct State {
    count: i32,
}

#[derive(Clone)]
enum Msg {
    Increment,
    Decrement,
}

impl Component for Counter {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        State::default()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        ui! {
            Center::new() => {
                VStack::new().gap(1).align(Align::Center) => {
                    Text::new(format!("Count: {}", ctx.state.count)),
                    HStack::new().gap(1) => {
                        Button::new("-").on_click(ctx.link().callback(|_| Msg::Decrement)),
                        Button::new("+").on_click(ctx.link().callback(|_| Msg::Increment)),
                    },
                },
            }
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Increment => ctx.state.count += 1,
            Msg::Decrement => ctx.state.count -= 1,
        }
        Update::render()
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new()
        .title("Counter")
        .mount(Counter)
        .run()
}
```

Run it:

```bash
cargo run
```

Press `Ctrl+Q` to quit, or `Ctrl+C` when nothing else handles it (no selection to copy, no focused `Input`/`TextArea`/`HexArea` or `Terminal`, and neither `on_key` nor an app command claims it); change or disable both with `App::global_quit(...)` or `keymap.conf` (see [`keybindings.md`](keybindings.md)).

Next, the [tutorial](tutorial.md) builds a complete application step by step, and
[Components](components.md) explains the lifecycle this example uses.

## Import Map

```rust
// Recommended: curated set for typical app-author modules
use tui_lipan::prelude::*;

// Specialized and lower-level types live at the crate root
use tui_lipan::{
    CellEffect, CursorTrailSpring, FileTreeGitStatusCache, FrameworkKeymap, KeyDispatchPolicy,
    TestBackend, word_forward_start,
};
```

Every public widget export and everything in `tui_lipan::prelude::*` is
available at the crate root (`tui_lipan::*`). `tui_lipan::prelude::*` is a
strictly curated subset (budgeted by `scripts/check-export-parity.py`) covering
what an ordinary app module names regularly: the component model, `App` and its
common builder options, input events, core styling/animation types, macros, and
every widget entry point in [the widget index](widgets/index.md) plus a
deliberately small set of high-frequency companion types.

Specialised companion types (such as `QrEcc`, `ImageProtocol`, `GraphLayout`,
`SequenceStep`, `ClassSpec`, `StateSpec`, or `ErEntity`) and lower-level APIs
import from the crate root (`tui_lipan::*`) — and remain available in their
specialized submodules (`tui_lipan::automation`, `tui_lipan::animation`,
`tui_lipan::style`, `tui_lipan::text_motion`, `tui_lipan::input`, etc.) — so
glob-importing the prelude does not flood your module's namespace.

Representative `prelude::*` re-exports:

| Symbol | Category |
|--------|----------|
| `Component`, `Context`, `Update`, `Command`, `Breakpoint`, `KeyUpdate`, `TaskPolicy`, `NodeId`, `Memo`, `Resource`, `ResourceEvent`, `ResourceState` | Component model, node identity & async resources |
| `Element`, `IntoElement`, `Key` | Tree primitives |
| `Callback`, `CommandLink`, `KeyHandler`, `Link` | Callbacks & messaging |
| `Result`, `child`, `mockup!`, `Mockup`, `rsx!`, `ui!` | Macros & entry helpers |
| `App`, `ContrastPolicy`, `CursorTrail`, `DevToolsConfig`, `FocusPolicy`, `InlineHeight`, `ScreenBackground`, `TextAreaNewlineBinding` | App runtime & common config |
| `ClipboardConfig`, `CommandEntry`, `CommandRegistry`, `KeyBinding`, `KeyBindings`, `OverlayScope`, `ToastPlacement` | Commands, keybindings & overlays |
| `KeyCode`, `KeyEvent`, `KeyMods`, `MouseEvent`, `MouseMoveEvent`, `MouseDragEvent`, `MouseRegionEvent` | Input events |
| `Style`, `Color`, `Paint`, `ColorTransform`, `Length`, `Padding`, `Align`, `Justify`, `BorderStyle`, `BorderEdges`, `Edge`, `Rect`, `Size` | Core styling & layout |
| `RichText`, `Span`, `ScrollbarConfig`, `ScrollbarVariant`, `Theme`, `query_host_colors` | Text, scrollbars & themes |
| `ColorGradient`, `GradientDirection`, `VisualEffect`, `EffectOrigin`, `RippleRadius`, `RetroPreset`, `Easing`, `TransitionConfig`, `VisibilityAnimation` | Gradients, effects & transitions |
| `TextEditor`, `TextInput` | Text editing state |
| `VStack`, `HStack`, `ZStack`, `Canvas`, `Frame`, `Button`, `Text`, `Input`, `List`, `Tabs`, `Table`, `Modal`, `TextArea`, `Tree`, `DocumentView`, `FileTree`, `Heatmap`, `HexArea`, `DiffView`, `ManagedTerminal`, `Terminal`, … | Every widget entry point in `docs/widgets/index.md` + high-frequency companion types |

Specialized types imported from the crate root (`tui_lipan::*`, **not** in `prelude::*`):

```rust
// Testing, snapshots, and automation
use tui_lipan::{AutomationSession, TestBackend, UiSnapshot};

// Keymap dispatch policies and clipboard sub-types
use tui_lipan::{
    CopyFeedback, CopyOnSelect, FrameworkAction, FrameworkKeymap, KeyDispatchPolicy,
    TerminalKeyPolicy,
};

// Cursor-trail sub-types, custom CellEffect internals, and text-motion helpers
use tui_lipan::{
    CellEffect, CursorTrailMotion, CursorTrailSpring, EffectCell, EffectContext,
    word_forward_start,
};

// Terminal internals, diagram specs/themes, FileTree git/cache, and advanced Diff/TextArea types
use tui_lipan::{
    DiffContextExpansion, FileTreeGitStatusCache, SequenceDiagramTheme, TerminalDamage,
    TextAreaVimConfig, TripleClickSelectionMode,
};

// Clipboard image support (requires feature "image" or "clipboard-images")
use tui_lipan::{ClipboardError, ClipboardProvider, ImageContent, ImageFormat};
```

## Feature Flags

```toml
[dependencies]
tui-lipan = { version = "*", features = ["image", "big-text"] }
```

| Feature | Default | What it enables |
|---------|---------|-----------------|
| `clipboard` | **Yes** | System clipboard (X11/Wayland/macOS/Windows) |
| `dev-reload` | No | Preserve [component state](components.md#development-reload) on native development reloads |
| `devtools` | No | In-app DevTools overlay (`F12` by default, rebindable) with frame stats, debug log console and widget inspector; controllable from `Context` and configurable via `DevToolsConfig` |
| `mcp` | No | [Live MCP](automation.md#live-mcp) over stdio and a restricted Unix control socket |
| `ui-snapshot-json` | No | JSON export for `UiSnapshot` and semantic automation checkpoints |
| `ui-snapshot-png` | No | PNG capture, automation checkpoint, recording-frame, and visual-baseline support |
| `clipboard-images` | No | Image clipboard read/write (without `Image` rendering widget) |
| `big-text` | No | Large ASCII/pixel text via FIGlet and pixel fonts - `BigText` |
| `diff-view` | No | Side-by-side/unified diff viewer - `DiffView` |
| `image` | No | Protocol-aware image rendering (Kitty, iTerm2, Sixel, halfblocks) with PNG/JPEG/GIF/WebP codecs - includes `clipboard-images` |
| `image-full-formats` | No | Restores the broad `image` crate default codec set for `image`, `clipboard-images`, or `ui-snapshot-png` builds |
| `hints-regex` | No | `regex-lite` scanner for string-configured custom text hints; the dependency-free `HintScanner` trait and URL/path/Git scanners are always available |
| `file-tree-watch` | No | Filesystem watching for `FileTree` with `FileTreeRefreshPolicy::Watch` and for [`WatchedFile`](design/in-process-hot-reload.md). Without it `FileTree` polls, and `WatchedFile` polls unless `theme-reload` is on |
| `markdown` | No | Markdown formatter for `DocumentView` + markdown preview example |
| `qr-code` | No | Scannable QR symbols rendered as terminal cells - `QrCode` |
| `profiling-tracing` | No | `tracing` spans/events around render loop and `DocumentView` formatting/reconcile hot paths |
| `alloc-probe` | No | Counting allocator that attributes a frame's allocations to render phases; investigation scaffolding rather than API, documented in `src/alloc_probe.rs` |
| `syntax-lipan` | No | [`LipanSyntax`](text-editing.md#syntax-highlighting) for `TextArea` and `DocumentView`. Add `markdown` for fenced code or `diff-view` for diffs |
| `syntax-syntect` | No | Syntect grammars and themes for `TextArea`, `DocumentView`, and `DiffView`. WASM uses pure-Rust `fancy-regex` |
| `syntax-extra` | No | Opt-in bat-curated syntax set with broad grammar coverage; adds about 0.6 MiB and includes `syntax-syntect` |
| `native-render` | No | Pixel geometry and shaped text for hosts that request them |
| `native-pane` | No | Present applications inside compatible local desktop panes (includes `native-render` and `image`) |
| `terminal` | No | Embedded PTY widgets powered by lipan-vt |
| `terminal-images` | No | Kitty graphics in terminal panes: the program running in a pane can draw images, whatever the host terminal supports; includes `terminal` and `image` |
| `terminal-serde` | No | Serde derives for terminal snapshot leaf style/mouse types used by external, versioned snapshot transports; includes `terminal` |
| `theme-reload` | No | Live reload of TOML theme files without restarting the app - see [Styling](styling.md) |
| `web` | No | Browser/WASM backend - see [Web / WASM Backend](web-backend.md) |

`HintScanner` is the primary custom-hint interface and does not require a
feature. Enable `hints-regex` only when config needs patterns as strings. An app
that already depends on a different `regex-lite` version may compile a second
copy until its config layer also uses the framework scanner.

### Profiling with `tracing`

Enable instrumentation:

```toml
tui-lipan = { version = "*", features = ["markdown", "profiling-tracing"] }
```

Then install any standard `tracing` subscriber in your app binary (for example
`tracing-subscriber`, `tracing-tracy`, or OpenTelemetry exporters). tui-lipan emits
spans/events for frame loop, draw, and `DocumentView` formatting/reconcile hot paths.
See [Performance](perf.md) for update-scope guidance, DevTools diagnostics, and
repeatable benchmarks.

To **disable** clipboard (e.g. for minimal no-system-dep builds):

```toml
tui-lipan = { version = "*", default-features = false }
```

### Smaller binaries

Cargo reads profiles from the workspace root. To use the framework's
`release-size` settings in your own app, add this to its root `Cargo.toml`.

```toml
[profile.release-size]
inherits = "release"
opt-level = "z"
lto = "fat"
codegen-units = 1
panic = "abort"
strip = "symbols"
```

```bash
cargo build --profile release-size
```

This trades build time and potentially throughput for size. Omit `panic = "abort"`
if your application depends on panic unwinding. Compare your shipped binary
with a normal release using the [binary size guide](design/binary-size.md).

### Example features

Examples requiring specific features:

| Example | Required feature |
|---------|-----------------|
| `big_text`, `figlet_editor` | `big-text` |
| `diff_hub` | `diff-view` |
| `qr_code` | `qr-code` |
| `image`, `image_modes`, `messenger` | `image` |
| `markdown_hub` | `markdown` |
| `markdown_editor_sync` | `markdown`, `syntax-syntect` |
| `yazi` | `syntax-extra` |
| `terminal_filetree_devtools` | `terminal` |
| `terminal_images` | `terminal-images` |
| `dev_reload` | `dev-reload` |
| `devtools` | `devtools` |
| `theme_hot_reload` | `theme-reload` |

With `devtools` enabled, the built-in panel docks to the bottom of the viewport
with its `Stats` / `Logs` / `App` tab strip pinned to the row above its bottom
border, so tabs stay put while the body changes height. Stats and App both size
to their content within the viewport, never below a shared 48-column floor;
Logs always fills the width. The App tab scrolls vertically when its rows are
capped. Use `Context` (`show_devtools`, `hide_devtools`, `toggle_devtools`) for
visibility - the panel claims no keys of its own beyond `ctrl+c` on a selected
Logs row.

### DevTools runtime configuration

When the `devtools` feature is enabled, you can opt out of individual subsystems at app start time:

```rust
use tui_lipan::prelude::*;

App::new()
    .devtools_config(DevToolsConfig {
        logs: true,    // ingest debug_log! lines into the DevTools log panel
        metrics: true, // collect per-frame stats (FPS, reconcile/draw times, node count)
        show_framework_logs: false, // hide tui-lipan's own internal log lines by default
    })
    .mount(MyApp)
    .run()
```

- `logs: false` removes the `debug_log!` → devtools sink path entirely (the macro still respects `TUI_LIPAN_DEBUG=1` env logging).
- `metrics: false` skips frame timing and tree-size collection; the panel will show "No frame metrics yet".
- `show_framework_logs: false` starts the Logs tab with tui-lipan's own framework
  noise (key events, dirty tracking, etc.) hidden, leaving only your app's
  `debug_log!` lines. Toggle it live with the **tui-lipan** button in the Logs tab.
- `logs`, `metrics`, and `show_framework_logs` all default to `true`, so
  `features = ["devtools"]` behaves exactly as before.

In the Logs tab you can also copy the selected row to the clipboard with `Ctrl+C`,
or by activating a row (double-click / `Enter`).

Subsystem cost — what each toggle controls:

| Subsystem | When `true` (default)                                                                                        | When to turn off                                                                |
| --------- | ------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------- |
| `logs`    | Every `debug_log!` allocates a `String` and pushes a `DevLogEntry` onto a bounded ring buffer (small).       | Hot loops calling `debug_log!` thousands of times per frame, or to drop the formatting cost when the panel is never opened. |
| `metrics` | Per-frame timing samples + node-tree size snapshot collected while the DevTools panel is visible; small fixed-size ring buffer. | Profiling renders against a `release` build where you don't want sampling overhead. |

Note: `debug_log!` works in `--release` builds when the `devtools` feature is enabled — there is no `debug_assertions` gate. Lines are emitted to the panel regardless of profile, so guard hot paths yourself if you need zero overhead in release.

## Fast Prototyping with `mockup!`

Skip all `Component` boilerplate for layout previews:

```rust
use tui_lipan::prelude::*;

fn main() -> tui_lipan::Result<()> {
    mockup!("Dashboard Preview", {
        HStack::new()
            .gap(1)
            .child(
                Frame::new()
                    .title("Sidebar")
                    .border(true)
                    .width(Length::Px(30))
                    .child(List::new().items([
                        ListItem::new("Dashboard"),
                        ListItem::new("Settings"),
                        ListItem::new("Logs"),
                    ]).selected(0)),
            )
            .child(
                Frame::new()
                    .title("Content")
                    .border(true)
                    .padding(1)
                    .child(Text::new("Hello from mockup!")),
            )
    })
}
```

**Key behaviors:**
- Press `Esc`, `q`, or the framework quit keys (`Ctrl+Q`, or `Ctrl+C` outside a focused text editor) to quit.
- The body expression is auto-wrapped in `.into()` - return any widget builder directly.
- Interactive widgets (List, Tabs, Inputs) still respond to focus and mouse.
- The closure uses `move` capture, so local data is accessible.

**Using `Mockup` adapter directly:**

```rust
App::new()
    .title("My Layout")
    .mount(Mockup::new(|| {
        Frame::new().title("Panel").border(true)
            .child(Text::new("World")).into()  // closure must return Element
    }))
    .run()
```

### Mockup → App Workflow

Extract views as plain functions reusable in both mockups and real components:

```rust
fn sidebar(items: &[&str], selected: usize) -> Element {
    Frame::new().title("Nav").border(true)
        .width(Length::Px(28))
        .child(List::new().items(items.iter().map(|s| ListItem::new(*s))).selected(selected))
        .into()
}

// Step 1: preview with mockup
fn main() -> tui_lipan::Result<()> {
    let items = vec!["Home", "Settings", "Logs"];
    mockup!("Preview", { sidebar(&items, 0) })
}

// Step 2: reuse in real component - zero rewrite
fn view(&self, ctx: &Context<Self>) -> Element {
    sidebar(&ctx.state.nav_items, ctx.state.selected)
}
```

## App Configuration

```rust
use tui_lipan::prelude::*;
// Advanced keymap/dispatch policy types come from the crate root:
use tui_lipan::{
    ChordMismatchPolicy, CommandConflictPolicy, FrameworkAction, FrameworkKeymap,
    KeyDispatchPolicy, TerminalKeyPolicy, UserKeymapPolicy,
};

App::new()
    .title("My App")           // Optional host terminal window title (see ctx.set_title)
    .theme(Theme::one_dark())  // Optional theme override
    .background(ScreenBackground::Theme) // Optional: paint viewport backdrop (or pass a Color/Style)
    .system_theme()            // Optional: derive theme from host terminal colors
    .inline_ephemeral(8)       // Optional: inline mode (8 terminal rows)
    .mouse(true)               // Mouse capture (default: true in fullscreen, false in inline)
    .require_utf8(true)        // Optional: refuse to start where UTF-8 text would come out garbled
    .scroll_wheel_multiplier(3) // Optional: discrete lines per wheel tick (default: 1)
    .scroll_multiplier(ScrollMultiplier::new(1.5, 0.75)) // Optional: fractional discrete + precision scroll scaling
    .toast_placement(ToastPlacement::BottomEnd)
    .keymap_path("/path/to/keymap.conf")  // see docs/keybindings.md
    .global_quit(None)                   // disable Ctrl-Q and fallback Ctrl-C quit without a keymap file
    .framework_keymap(
        FrameworkKeymap::default().unbind(FrameworkAction::Quit),
    )
    .user_keymap_policy(UserKeymapPolicy::Disabled) // ignore env/default user keymaps
    .key_dispatch_policy(KeyDispatchPolicy::AppCommandsFirst)
    .terminal_key_policy(TerminalKeyPolicy::AppCommandsThenTerminal)
    .command_conflict_policy(CommandConflictPolicy::HighestPriority)
    .chord_mismatch_policy(ChordMismatchPolicy::ForwardPrefixAndCurrent)
    .clipboard_config(ClipboardConfig { .. })
    .contrast_policy(ContrastPolicy::Wcag)
    .cursor_trail(CursorTrail::new()) // Optional: smear the caret when focus moves
    .pane_policy(tui_lipan::host::PanePolicy::default()) // What programs in panes may ask the host for (see docs/hosting.md)
    .host_background_hint(query_host_colors().map(|c| c.bg)) // enables Opacity through Color::Reset
    .live_host_terminal_colors(true)  // opt-in runner-managed live host palette refresh
    .mount(Root)
    .exit_view(|_component, ctx| {
        Text::new(format!("Final count: {}", ctx.state.count)).into()
    })
    .run()
```

`ScrollView::scroll_wheel_multiplier(...)`,
`TextArea::scroll_wheel_multiplier(...)`, and
`DocumentView::scroll_wheel_multiplier(...)` override the app-wide wheel
multiplier for a specific widget.

> **`background` vs `host_background_hint` / live host colors**: `App::background(...)` paints the root viewport behind the UI tree (`ScreenBackground::Transparent` by default, `ScreenBackground::Theme` to follow the active theme backdrop, or any `Color`/`Paint`/`Style`). `App::host_background_hint(...)` does not paint anything — it tells `ColorTransform::Opacity`, alpha paints, and contrast resolution what RGB color lies behind `Color::Reset` (terminal default) cells. Calling `.host_background_hint(query_host_colors().map(|c| c.bg))` before `run()` provides the terminal's actual default background color and enables correct opacity blending for static apps. Use `.system_theme()` to opt into a framework-wide theme derived from live host colors, or `.live_host_terminal_colors(true)` when app code wants to read `ctx.host_terminal_colors()` and build its own tokens. The runner probes once at startup, refreshes on terminal focus gained, services `ctx.request_host_terminal_color_refresh()`, and never polls continuously. Opted-in Unix fullscreen apps also enable DEC private mode 2031: compatible terminals send exact palette-change notifications that trigger an immediate OSC 4/10/11 refresh through the persistent input reader. Palette-only changes update all 16 resolved ANSI slots and schedule a complete repaint even when foreground and background are unchanged. Inline, non-Unix, and unsupported terminals retain startup, focus-gained, and manual refresh behavior. Refreshed host backgrounds update the blending hint automatically. Omitting both leaves opacity unchanged on reset-background cells.

> **`cursor_trail`**: Draws a smear that follows the host caret when it jumps: the caret's own shape (block, bar, or underline, including a terminal child's DECSCUSR shape) stretched from the cell it left to the cell it landed on and pulled back into it. `CursorTrailTrigger` decides when (focus changes only by default; `jump()` also follows long moves inside one widget). `CursorTrailMotion::Spring` (the default) pulls the smear's head after the caret with a damped spring and its tail after the head along the path the head took, with values that work as smear-cursor.nvim's (`CursorTrailSpring::SMEAR_CURSOR` is its defaults), so the smear stretches out behind the caret and snaps in; a jump mid-flight swings the head round with its momentum and the smear bends along the way it went in a smooth arc, never wider than the caret, thinning toward its tail like a comet's; `CursorTrailMotion::Glide` puts the head on the caret at once and eases the tail in. `CursorTrailFill::Solid` (the default) draws it anti-aliased, each cell as the glyph and pair of shades that reproduce its coverage best, with `CursorTrailGlyphs` choosing between block elements and the diagonal wedges and octants of Symbols for Legacy Computing (by default the richest set the terminal draws itself); cells it covers evenly keep their text, turning to inverse video, and it draws the caret itself while it moves, hiding the host caret; `CursorTrailFill::Tint` is fainter and leaves text and caret alone: it tints the background of cells with text and draws blank cells anti-aliased. `CursorTrailParticles` throws braille sparks that scatter, fall, and fade without drawing over text. Its color is `CursorTrail::color`, else the focused widget's caret color, else the host terminal's cursor color (OSC 12), else its foreground; over `Color::Reset` it blends against the host background when the runner knows it. Motion runs on a fixed 60 Hz step, so a smear moves the same at any frame rate, and it measures on screen, rows as tall as the host's cells are, so a bend or a taper looks the same in every direction. A caret that hides and reappears (a pending chord, a redraw) trails from where it was last shown. A jump starts its smear at once rather than holding the caret on its old cell while it settles, and every later move retargets the running smear: a shell's newline and then its prompt draw one smear, straight to the prompt when it comes before the smear has set off for the new line, bending toward it when the smear is already on its way. With `CursorTrailSettle::SHELL` (by default nothing waits), a jump to another row or to the widget's left edge instead starts once the caret has held still for a while (50 ms, and at most 200 ms after the jump), straight from where it was to where it settled, so a caret that lands in steps (a shell's newline, then its prompt) gets one smear; a solid trail holds the caret where it was meanwhile, and a caret that goes on along its new row (a held arrow key wrapping onto another line) has landed and starts then. A focus change starts at once. A widget that moves (an animated layout, a drag) carries its caret with it: that move is never a jump, and a smear or sparks from a jump inside it move with the widget, so only what the caret does inside its widget trails. A smear that brought focus to a moving widget keeps its tail where focus left and its head on the caret. Inline surfaces never draw one. `ctx.set_cursor_trail(...)` changes or (with `None`) removes it at runtime, and `ctx.skip_cursor_trail()` draws none for the caret's next move, however many frames later it comes, for a transition such as switching to another screen, where a smear between the two carets would join unrelated places.

> **`require_utf8`**: On a terminal that reads bytes in a single-byte charset, such as a bare BSD or Linux console, every border, icon, and non-ASCII character comes out as several wrong ones. With `.require_utf8(true)`, the startup probe prints one two-byte UTF-8 character between two cursor reports and blanks it again. If the cursor moved two or more cells, `run()` returns an `std::io::ErrorKind::Unsupported` error before raw mode or the alternate screen is entered, so the app can print its own explanation on an untouched terminal. `tui_lipan::style::host_renders_utf8()` reports what the probe found. A terminal that does not report its cursor, or whose answer is ambiguous, is let through. Unix only; the Windows console is never refused.

> **Input during startup**: On Unix the runner asks the terminal about its capabilities, colors, and image support before it starts reading input. Keys, clicks, and pastes that arrive while it waits for those answers are kept and delivered, in order, as the first input the app receives. Only the terminal's replies are discarded. Every startup question has a deadline, so nothing is still reading the terminal once the app runs.

> **`exit_view`**: Attach this on `AppRunner<C>` after `.mount(...)` when you want a final one-shot element rendered to stdout after the TUI exits. The callback runs before unmount, so component state is still available in `ctx.state`. This is useful for persisting a session summary or logo in terminal scrollback.

Layered key dispatch policy builders are always available (no extra feature flag). See [`keybindings.md`](keybindings.md) for precedence rules, command `shortcut(...)` vs `keybinding_hint(...)`, and [`focus.md`](focus.md) / [`widgets/terminal.md`](widgets/terminal.md) for dispatch order tables.

## Development Workflow

1. **Define State** - `struct State { ... }` with `#[derive(Default)]`
2. **Define Messages** - `enum Msg { ... }` with `#[derive(Clone)]`
3. **Implement Component** - `create_state`, `update`, `view`
4. **Run** - `App::new().mount(Root).run()`

## Debugging

### Debug logging

Enable debug output with environment variables:

```sh
TUI_LIPAN_DEBUG=1 cargo run                         # Print to stderr
TUI_LIPAN_DEBUG_FILE=/tmp/tui.log cargo run          # Also append to file
```

### Headless snapshots

Capture what an app looks like without a terminal, and without editing its
source. `TUI_LIPAN_SNAPSHOT` makes `run()` render one frame off-screen, write it,
and exit:

```sh
TUI_LIPAN_SNAPSHOT=/tmp/app.png cargo run --features ui-snapshot-png
TUI_LIPAN_SNAPSHOT=/tmp/app.md TUI_LIPAN_SNAPSHOT_VIEWPORT=140x40 cargo run
```

Companion variables: `TUI_LIPAN_SNAPSHOT_VIEWPORT` (`WIDTHxHEIGHT`, default
`100x30`), `TUI_LIPAN_SNAPSHOT_VIEWPORTS` (comma-separated list, writes suffixed
files), `TUI_LIPAN_SNAPSHOT_FRAMES`, `TUI_LIPAN_SNAPSHOT_FOCUS`,
`TUI_LIPAN_SNAPSHOT_KEYS`, `TUI_LIPAN_SNAPSHOT_ADVANCE_MS` (virtual-clock
advance for time-gated UI), and `TUI_LIPAN_SNAPSHOT_DIAGNOSTIC=1`.

`TUI_LIPAN_SNAPSHOT_KEYS` scripts input so states behind a keystroke can be
captured without writing code:

```sh
TUI_LIPAN_SNAPSHOT=/tmp/modal.png TUI_LIPAN_SNAPSHOT_KEYS="tab,enter" cargo run
```

See [`docs/testing.md`](testing.md) for the full table, the `Sketch` API,
and visual regression baselines.

### Terminal recordings

`TUI_LIPAN_RECORD` plays a key script and writes an asciinema cast - a text
recording that scrubs and plays in a browser, typically smaller than one PNG
frame of the same app. It needs no feature flag:

```sh
TUI_LIPAN_RECORD=/tmp/demo.cast TUI_LIPAN_RECORD_KEYS="tab,enter" cargo run
```

Companion variables: `TUI_LIPAN_RECORD_VIEWPORT`, `_FPS`, `_KEY_DELAY_MS`,
`_SETTLE_MS`, and `_FRAMES`. The `Recording` builder is the in-code equivalent.

`TUI_LIPAN_RECORD_FRAMES=<dir>` additionally writes one truecolor PNG per frame
(needs `ui-snapshot-png`) and prints a ready-to-run `ffmpeg` command for encoding
them to MP4. See [`docs/components.md`](components.md#choosing-an-output-format)
for a size and quality comparison of `.cast`, GIF, and MP4.

Use the `debug_log!` macro in your own code to emit messages through the same channel:

```rust
use tui_lipan::debug_log;

debug_log!("Current state: {:?}", ctx.state);
```

### Layout snapshot diagnostics

When content vanishes in tests or mockups, first check the viewport and sizing:
- `TestBackend` starts at an 80x24 viewport unless you call `set_viewport(...)`; use a fixed viewport for reproducible snapshots.
- `Mockup` renders at the live terminal size, so a layout can change when the terminal is narrow or short.
- Containers (`VStack`, `HStack`, `Frame`, `ScrollView`) and fill widgets (inputs, lists, tables, trees, editors, bars) default to `Length::Flex(1)` on their main axes, while content-sized widgets (`Text`, `Button`, `Checkbox`, `Badge`, `Spinner`, …) default to `Length::Auto` (see [`widget-defaults.md`](widget-defaults.md)); fixed headers, footers, and sidebars usually need `Length::Px(...)`.
- Capture with `UiSnapshotOptions::diagnostic()` to include zero-area nodes, spacers, and dividers; markdown snapshots flag zero-size widgets as `zero-area`.

### Mouse event diagnostics

The `tui_lipan::debug` module exposes counters for diagnosing mouse event throughput:

```rust
use tui_lipan::debug;

let count = debug::mouse_events_processed();  // Total mouse events since start
debug::reset_mouse_events();                  // Reset counter to zero
```
