<div align="center">

<a href="https://tui-lipan.dev"><img src="assets/tui-lipan-logo-animated.gif" alt="Visit tui-lipan.dev" width="720" /></a>

# tui-lipan

**A cross-platform, component-based Rust framework for terminal and native desktop applications.**

Build your UI from widgets and update it with typed messages. Run the same
components in a terminal, a desktop window, or a browser. Test them headlessly.

**[tui-lipan.dev](https://tui-lipan.dev)** · **[Live demos →](https://tui-lipan.dev/#/showcase)**<br>
[Docs](https://docs.tui-lipan.dev) ·
[For coding agents](docs/agents.md) ·
[Examples](examples/) ·
[Roadmap](ROADMAP.md) ·
[Releases](https://github.com/tui-lipan/tui-lipan/releases)

[![Crates.io](https://img.shields.io/crates/v/tui-lipan.svg)](https://crates.io/crates/tui-lipan)
[![docs.rs](https://img.shields.io/docsrs/tui-lipan)](https://docs.rs/tui-lipan)
[![Context7](https://img.shields.io/badge/Context7-indexed-8A2BE2)](https://context7.com/websites/tui-lipan_dev)
[![CI](https://github.com/tui-lipan/tui-lipan/actions/workflows/ci.yml/badge.svg)](https://github.com/tui-lipan/tui-lipan/actions/workflows/ci.yml)
[![License: MPL-2.0](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](#license)
[![MSRV](https://img.shields.io/badge/MSRV-1.96-blue)](CONTRIBUTING.md)
[![Sponsor](https://img.shields.io/github/sponsors/Razuer?logo=githubsponsors&label=sponsor)](https://github.com/sponsors/Razuer)

</div>

<p align="center">
  <a href="https://tui-lipan.dev/#/showcase"><img src="assets/showcase/reel.gif" alt="Try the live demos. The reel shows a tiling window manager, theme switching, a Git client, diagrams, visual effects, a process monitor and a diff viewer." width="960" /></a>
  <br />
  <sub>Every clip is a runnable example in <a href="examples/"><code>examples/</code></a>,
  recorded headlessly by tui-lipan itself (<a href="docs/testing.md#terminal-recordings"><code>TUI_LIPAN_RECORD</code></a>).</sub>
</p>

---

## Where your app runs

| Target | How it works |
|---|---|
| Terminal | Run full-screen, [inline below the prompt](docs/inline-mode.md), or [over SSH](docs/hosting.md#openssh-forced-command) with optional [reconnection](docs/hosting.md#reconnect-over-ssh). |
| Native desktop | Open a GPU-accelerated window on Linux, macOS or Windows with [tui-lipan-desktop](https://github.com/tui-lipan/tui-lipan-desktop). No terminal required. |
| Browser | Compile to WebAssembly and render through [xterm.js](docs/web-backend.md). [Try it in your browser](https://tui-lipan.dev/#/showcase). |
| Headless | [Test components](docs/testing.md), capture Markdown, JSON or PNG, and let [agents drive an app](#agents-can-see-the-tui) over a control socket. |

## What you get

- **Declarative components.** Describe the UI as an `Element` tree in `view()`.
  Update typed state with messages and run background work through `Command`.
- **Over 80 widgets.** Arrange forms, tables, trees, charts and diff views
  with stacks, grids, splitters and scroll views. Add modals, popovers and command palettes.
- **Keyboard and mouse input.** Control focus scopes, tab order, key bubbling,
  hover, drag and dismissal of overlays.
- **Themes and motion.** Live-reload TOML themes, animate layout changes and
  apply effects to individual cells.
- **Native cell rendering.** [lipan-render](https://github.com/tui-lipan/lipan-render)
  paints a shared grid of styled cells and tracks changes across frames.
- **Embedded terminals.** Run a shell or another TUI in a pane. The
  [Terminal widget](docs/widgets/terminal.md#native-engine) uses
  [lipan-vt](https://github.com/tui-lipan/lipan-vt) for emulation and scrollback.
- **Language bindings.** Drive a subset of the widgets from Python, JavaScript
  or TypeScript through [lipan-bridge](crates/lipan-bridge/README.md).

## Rendering performance

[lipan-render](https://github.com/tui-lipan/lipan-render) provides the grid,
damage comparison and output runs. Use it independently for headless painting
or ANSI output. See the [row reuse investigation](docs/rendering/experiments/row-reuse.md)
for the current renderer. The comparisons below describe the earlier 0.56 work.

In a 20-item list, the development build moved the selection **3.92× faster**
than v0.55.0 under rapid input (38.38 → 9.79 µs per key) and sent **68% fewer
bytes**.

A separate run compared eight frameworks on the same list.
**Rapid** keys followed each update immediately. **Paced** keys came after
a 41–77 ms pause. Times are medians per key. Lower is faster.

| App | Rapid µs | Paced µs |
| --- | ---: | ---: |
| tui-lipan | **9.87** | 84.55 |
| Vercel TUI | 10.88 | **56.18** |
| iocraft | 41.83 | 128.55 |
| Cursive | 1,082 | 17,224 |
| OpenTUI | 16,248 | 282.99 |
| Textual | 16,401 | 1,400 |
| Bubble Tea | 17,074 | 184.25 |
| Ink | 33,485 | 488.71 |

Bubble Tea sent the fewest bytes per rapid key (7.78), followed by Cursive
(20.41) and tui-lipan (28.56).

Timing includes frame rate limits and ends when the full text update reaches
the 80 × 24 terminal, before display refresh. Linux, Ryzen 7 9700X, 15 December 2026.
[Full results](docs/rendering/comparison.md) cover CPU, memory, output
size and twelve grid renderers.

---

## Quick start

```toml
[dependencies]
tui-lipan = "0.64"
```

```rust
use tui_lipan::prelude::*;

struct Counter;

#[derive(Default)]
struct State { value: i32 }

#[derive(Clone, Copy)]
enum Msg { Inc, Quit }

impl Component for Counter {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _: &Self::Properties) -> Self::State {
        State::default()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .border(true).padding(1).gap(1)
            .child(Text::new(format!("Value: {}", ctx.state.value)))
            .child(Button::new("Increment").on_click(ctx.link().callback(|_| Msg::Inc)))
            .child(Button::new("Quit").on_click(ctx.link().callback(|_| Msg::Quit)))
            .into()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Inc  => { ctx.state.value += 1; Update::render() }
            Msg::Quit => { ctx.quit();            Update::render() }
        }
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new().title("Counter").mount(Counter).run()
}
```

Press `Ctrl+Q` to quit any app, or `Ctrl+C` when nothing else handles it (such
as copying a selection, a focused text editor, or an embedded terminal); see
[`docs/keybindings.md`](docs/keybindings.md) to rebind or disable framework
quit keys.

From here, the [tutorial](docs/tutorial.md) builds a complete multi-panel app.
Deep trees can also be written with the optional `ui!` macro, which keeps the
builder syntax and its autocomplete; see [`docs/macros.md`](docs/macros.md).

---

## Built with tui-lipan

### [Rozi](https://github.com/tui-lipan/rozi)

A tiling terminal multiplexer that feels like a window manager: seven tiling
layouts, floating and fullscreen panes, persistent sessions, SSH remotes, and
coding-agent awareness. It is the flagship tui-lipan app and the place new
framework features get proven first.

<p align="center">
  <a href="https://github.com/tui-lipan/rozi">
    <img src="assets/showcase/rozi-demo.gif" alt="A recording of Rozi: panes tile as they open, the layout changes, a log pane floats and is dragged around, goes fullscreen, both sidebars open, and the view slides to another workspace" width="862" />
  </a>
  <br />
  <sub>Recorded with Rozi's own <code>rozi record start ui</code>. The programs inside the panes
  are ordinary terminal apps; the tiling, animation, frames, sidebars, and the terminal panes
  themselves are tui-lipan.</sub>
</p>

<table>
  <tr>
    <td width="33%"><img src="assets/showcase/rozi-palette.webp" alt="Rozi command palette: a searchable, grouped list of commands with key hints" /></td>
    <td width="33%"><img src="assets/showcase/rozi-theme-picker.webp" alt="Rozi theme picker filtering 31 themes while the workspace previews the selection" /></td>
    <td width="33%"><img src="assets/showcase/rozi-sidebar.webp" alt="Rozi sidebar with a file tree and tabs next to five tiled panes" /></td>
  </tr>
  <tr>
    <td align="center"><sub>Command palette with grouped, filterable commands</sub></td>
    <td align="center"><sub>Theme picker that previews as you type</sub></td>
    <td align="center"><sub>Sidebar with <code>FileTree</code> and <code>Tabs</code> beside tiled panes</sub></td>
  </tr>
</table>

```bash
curl -fsSL https://rozi.tui-lipan.dev/install | bash   # or: cargo install rozi --locked
```

Built something with tui-lipan? Open a PR adding it here, or say hello in
[Discussions](https://github.com/tui-lipan/tui-lipan/discussions).

---

## Agents can see the TUI

Run `lipan new --agent counter` for a project with app-specific instructions
and a [counter scenario](docs/agent-checks.md) that checks a button at two
sizes without a terminal. The [agent guide](docs/agents.md) covers the
playground, headless checks, live verification and MCP.

From the framework checkout, capture a Todo frame without editing the app.

```sh
out=$(mktemp -d)
TUI_LIPAN_SNAPSHOT="$out/app.png" cargo snap todo
```

For a live agent session on Unix, the optional [MCP integration](docs/automation.md#live-mcp)
lets the app choose which controls to show and which actions to approve.
Try the [counter example](examples/mcp.rs) with the `tui-lipan-mcp` stdio server.

On Unix, [`lipan debug`](docs/debugger.md) lets you step through input and
inspect focus, layout and history in a private session.
Use [`lipan diagnose --sweep 40..120:10x24`](docs/diagnose.md) to check
a range of widths and see which ones need attention.

For trusted development, drive an off-screen app over a Unix socket with semantic selectors,
a controllable clock, waits, resize, and Markdown, JSON, or PNG snapshots:

```sh
out=$(mktemp -d)
TUI_LIPAN_AUTOMATION_HEADLESS=1 TUI_LIPAN_CONTROL="$out/todo.sock" \
  cargo run --example todo
```

Or assert on the render directly in a test:

```rust
let mut backend = TestBackend::new(MyComponent);
backend.set_viewport(Rect { x: 0, y: 0, w: 80, h: 24 });
backend.render();

let snapshot = backend.capture_ui_snapshot();
std::fs::write("ui.md", snapshot.to_markdown())?;            // always available
std::fs::write("ui.png", snapshot.try_to_png_default()?)?;   // feature "ui-snapshot-png"
```

The repository also ships skills for coding agents (Claude Code, opencode,
Cursor, and compatible) in [`.agents/skills/`](.agents/skills/), covering app
structure, visual review, and layout debugging. Copy them into your project's
skills directory. The docs are indexed on
[Context7](https://context7.com/websites/tui-lipan_dev) as well.

More: [`docs/testing.md`](docs/testing.md) · [`docs/automation.md`](docs/automation.md) ·
[`examples/ui_snapshot.rs`](examples/ui_snapshot.rs)

---

## Tools and extensions

Run `cargo install lipan-cli`, then `lipan playground` to explore widgets
interactively. Change a value to see the builder code update, or press `/` to
search the bundled guides. For [offline widget lookup](docs/design/developer-tools.md#look-up-widgets-without-a-terminal),
use `lipan widgets --json` and `lipan describe TextArea --json`.
The [CLI](docs/quick-start.md) also scaffolds, checks and runs apps.

- Draw a [custom widget](docs/widgets/custom.md) or register components in
  [named slots](docs/components.md#plugin-slots).
- Connect an agent to [approved live actions](docs/automation.md#live-mcp)
  or serve an app through [OpenSSH](docs/hosting.md#openssh-forced-command).
- Add [lipan-media](crates/lipan-media/README.md) to play local video and audio,
  or [lipan-game](crates/lipan-game/README.md) for sprites, tile maps and collision.

## Widgets

| Category | Widgets |
|----------|---------|
| Layout & composition | `CustomWidget`, `VStack`, `HStack`, `ZStack`, `Canvas`, `Frame`, `Grid`, `Flow`, `ScrollView`, `Scrollbar`, `PanView`, `Center`, `CenterPin`, `Spacer`, `Divider`, `Splitter`, `MouseRegion`, `EffectScope`, `Animated`, `ThemeProvider`, `ContextProvider` |
| Text, media & charts | `Text`, `DocumentView`, `AsciiCanvas`, `BigText`*, `Image`*, `QrCode`*, `Sparkline`, `Chart`, `Heatmap` |
| Diagrams | `Graph`, `Flowchart`, `SequenceDiagram`, `ClassDiagram`, `StateDiagram`, `ErDiagram`, `GanttDiagram` |
| Input | `Button`, `Input`, `TextArea`, `DiffView`*, `Checkbox`, `Radio`, `Select`, `ComboBox`, `MultiSelect`, `Slider`, `Form`, `Field`, `NumberInput`, `DatePicker`, `DateRangePicker`, `TimePicker`, `HexArea`, `Hyperlink`, `KeyCapture`, `DragSource`, `DropTarget` |
| Data | `List`, `Table`, `Tree`, `FileTree`, `LogView` |
| Feedback | `ProgressBar`, `Spinner`, `StatusBar`, `PaginationBar`, `Breadcrumb`, `Badge` |
| Overlays | `Modal`, `Toast`, `Popover`, `Tooltip`, `Accordion`, `CommandPalette`, `SearchPalette`, `ContextMenu` |
| Tabs | `Tabs`, `DraggableTabBar` |
| Terminal | `ManagedTerminal`*, `Terminal`*, `TerminalPty`*, `TerminalScreen`* |

\* Behind an optional feature. Full reference with typed props:
[`docs/widgets/`](docs/widgets/index.md).

Apps compose primitive widgets into their own `Component`s. The [native renderer](docs/design/native-renderer.md)
paints the same cell grid for terminals, desktop hosts, the browser and headless tests.

<details>
<summary><b>Optional features</b></summary>

| Feature | What it adds |
|---------|-------------|
| `clipboard` | System clipboard - **enabled by default** |
| `dev-reload` | Preserve component and interaction state across native development builds. See [development reload](docs/components.md#development-reload). |
| `devtools` | In-app DevTools overlay (`F12`) with frame stats, debug log console and widget inspector; configurable via `DevToolsConfig` |
| `mcp` | Opt-in stdio MCP server and app policy for Unix control sockets |
| `ui-snapshot-json` | JSON export for agent snapshots and semantic automation checkpoints |
| `ui-snapshot-png` | PNG snapshots, checkpoints, recording frames, and visual baselines |
| `clipboard-images` | Image clipboard read/write (without the `Image` rendering widget) |
| `big-text` | `BigText` widget: large text via FIGlet and pixel fonts |
| `diff-view` | `DiffView` widget: side-by-side and unified diff viewer |
| `image` | `Image` widget: Kitty/iTerm2/Sixel/halfblock rendering with PNG/JPEG/GIF/WebP codecs, including animated GIF/WebP (includes `clipboard-images`) |
| `image-full-formats` | Restores the broad `image` crate default codec set for image-backed features |
| `hints-regex` | `regex-lite` scanner for string-configured custom text hints; core hint scanning stays dependency-free |
| `file-tree-watch` | Filesystem watching for `FileTree` with `FileTreeRefreshPolicy::Watch` and for [`WatchedFile`](docs/design/in-process-hot-reload.md) |
| `markdown` | Markdown formatter for `DocumentView` |
| `qr-code` | `QrCode` widget: scannable QR symbols rendered as terminal cells |
| `profiling-tracing` | `tracing` spans/events for render loop and `DocumentView` hot paths |
| `alloc-probe` | Counting allocator that attributes a frame's allocations to render phases; investigation scaffolding, not an API |
| `syntax-lipan` | [`LipanSyntax`](docs/text-editing.md#syntax-highlighting) for incremental editor highlighting, read-only source, Markdown fences and diffs in pure Rust |
| `syntax-syntect` | Syntect grammars and themes for `TextArea`, `DocumentView`, and `DiffView`. Native uses Oniguruma and WASM uses `fancy-regex` |
| `syntax-extra` | Opt-in bat-curated grammar set for broad language coverage; adds about 0.6 MiB to the binary and includes `syntax-syntect` |
| `native-render` | Pixel geometry and shaped text for hosts that request them |
| `native-pane` | Present applications inside compatible local desktop panes (includes `native-render` and `image`) |
| `terminal` | Embedded PTY widgets powered by lipan-vt |
| `terminal-images` | Kitty graphics protocol in terminal panes: the program running in a pane can draw images, whatever the host terminal supports (includes `terminal` and `image`) |
| `terminal-serde` | Serde derives for terminal snapshot leaf style/mouse types used by external, versioned snapshot transports; includes `terminal` |
| `theme-reload` | Live reload of TOML theme files without restarting the app - see [`docs/styling.md`](docs/styling.md) |
| `web` | Browser/WASM backend - see [`docs/web-backend.md`](docs/web-backend.md) |

To build without the system clipboard dependency:

```toml
tui-lipan = { version = "0.64", default-features = false }
```

For smaller shipping binaries, [define a size-optimized profile](docs/quick-start.md#smaller-binaries)
in your application's workspace.

</details>

---

## Examples and demos

```bash
cargo run --example window_manager
cargo run --example theme_showcase --features markdown,syntax-syntect
cargo run --example lazygit
cargo run --example diff_hub --features diff-view
```

Run `cargo run --example on_call` for the
[incident desk](docs/examples.md#on-call-incident-desk). Filter a simulated
event stream, sort the queue and change an assignment while new events arrive.

![Live incident queue with the selected service's dependencies and event stream](assets/showcase/on-call.png)

Play Night Ferry with `cargo run -p lipan-game --example night_ferry`.
The optional [lipan-game companion](crates/lipan-game/README.md) provides
cell sprites, scrolling tile maps, collision checks and fixed-step timing.

Interactive WASM demos (whack-a-mole, a lazygit clone, ghost canvas) run in the
browser at **[tui-lipan.dev](https://tui-lipan.dev)**. Every runnable example and
the features it needs are listed in [`docs/examples.md`](docs/examples.md).

## Documentation

Hosted at **[docs.tui-lipan.dev](https://docs.tui-lipan.dev)**, with the API
reference on [docs.rs](https://docs.rs/tui-lipan). Good starting points:

- [Tutorial](docs/tutorial.md): build a complete app end to end
- [Quick start](docs/quick-start.md): import map, feature flags, `App` config
- [Components](docs/components.md): lifecycle, commands, async
- [Widgets](docs/widgets/index.md): per-category reference with typed props
- [Patterns](docs/patterns.md): common patterns and anti-patterns
- [Hosting](docs/hosting.md) covers custom hosts and [running over SSH](docs/hosting.md#openssh-forced-command)
- [Design](docs/DESIGN.md): runtime architecture and internals
- [Rendering experiments](docs/rendering/README.md) cover the native renderer and its tradeoffs

The same Markdown ships in [`docs/`](docs/).

---

## Status

tui-lipan is **approaching stability**: the runtime model, widget set, and
public API are mature enough to carry full applications like Rozi.

Releases follow semver under `0.x.y`. A minor bump (`0.33` → `0.34`) may break
the API; a patch bump never does, and can add features. Every breaking change ships with migration
steps in [GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases),
which is the changelog.

## Contributing

Bug reports, ideas, docs, and PRs are all welcome. See
[`CONTRIBUTING.md`](CONTRIBUTING.md) for the dev loop, MSRV, and release-note
policy. If tui-lipan is useful to you, consider
[sponsoring its development](https://github.com/sponsors/Razuer) ♥

To report a security vulnerability, email
[security@tui-lipan.dev](mailto:security@tui-lipan.dev) instead of opening a
public issue. See [`SECURITY.md`](SECURITY.md).

---

## Author

tui-lipan is designed and maintained by **Adam Mikołajczyk**
([@Razuer](https://github.com/Razuer)).

(The name? *Tulipan* is Polish for tulip: tui-lipan is that word with a TUI
planted inside. Yes, the logo is a tulip. 🌷)

When Omarchy pulled me over to Linux, I fell for TUIs almost immediately - and
then tried to build one of my own. It was hard: clunky, limited, every bit of
polish fighting back. That left me with a question I couldn't put down: why is
there no Elm or React for the terminal? Something where you drop in widgets and
get advanced, good-looking TUIs out of the box - with style, animation, and
personalization - and can rebuild the apps I admired, like lazygit, Neovim,
OpenCode, and Claude Code, in the simplest way possible, while running faster
and doing more.

tui-lipan is my answer to that question: over 230,000 lines of Rust, built by
one developer working with coding agents. [Rozi](#built-with-tui-lipan) is the
proof it holds up.

---

## License

tui-lipan is licensed under the **Mozilla Public License 2.0**
([LICENSE](LICENSE) or <https://www.mozilla.org/MPL/2.0/>).

MPL-2.0 is **file-level copyleft**: you can build closed-source applications on
top of tui-lipan with no obligation to open your own code. Modifications to
tui-lipan's **own source files** must stay open under MPL-2.0 - so the framework
itself cannot be forked into a closed, competing version.

Priority support, custom development, sponsored features, and a non-copyleft
commercial license are available; see [COMMERCIAL.md](COMMERCIAL.md) or contact
<contact@tui-lipan.dev>.

Contributions follow **inbound = outbound** under MPL-2.0, with a
[Developer Certificate of Origin](https://developercertificate.org/) sign-off
(`git commit -s`) and no CLA. Dependencies keep their own licenses; notices for
the optional `syntax-extra` grammar data are in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
