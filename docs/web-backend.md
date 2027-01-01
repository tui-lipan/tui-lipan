# Web / WASM Backend

tui-lipan can compile to **wasm32** and run in a browser, rendering through
[xterm.js](https://xtermjs.org/). The same component, widget, and layout code
works unchanged - only the entry point and build toolchain differ.

The [document image resolver](widgets/display.md#image-links-and-previews) API
is available on wasm32. Leave the native `image` feature off. Markdown image
labels stay clickable and the document skips the preview lookup.

The browser terminal keeps cell wrapping and hit regions. Optional
[proportional reflow](hosting.md#reflowing-document-prose) runs after the
common cell layout in native windows and opted-in application panes.

## How it works

The page sends keyboard, mouse and resize events to `WebTerminal`. When a callback or a
command sends a component message between events, the browser schedules a microtask to
drain the queue. The page can stay idle. No polling loop is needed.

Both paths use `TestBackend` to update the component and render its view. When an
asynchronous update requests a repaint, `WebTerminal` sends the changed cells to xterm.js
through the same frame buffer as input events.

```
Page input or asynchronous message
      │
      ▼
TestBackend dispatch and pump
      │
      ▼
CapturedFrame (cell grid)
      │
      ▼
CapturedFrame::to_ansi_diff
      │
      ▼
xterm.js Terminal.write(ansi)
```

The web runner uses the same [shortcut syntax](keybindings.md#shortcut-syntax)
and matching rules as the native runner, including function keys through F35.
The page only receives the keyboard events that the browser delivers. Browser
or operating system shortcuts may intercept a key first.

Use `WebTerminal::new_with_app(app, component, props, term, cols, rows)` to pass an
[app motion preference](components.md#motion-preference). The browser schedules one timer
for the next runner deadline. Advancing a spinner or expiring a toast needs no page input.
Dropping the terminal cancels the timer.

## Feature gating

The web backend is behind the `web` Cargo feature and only compiles for the
`wasm32-unknown-unknown` target. A `compile_error!` fires if `--features web`
is passed on a native host so the wrong combination is caught at compile time.

```toml
# wasm32 build
tui-lipan = { path = "…", default-features = false, features = ["web"] }
```

On wasm32, `web` is incompatible with `image`, `terminal` and features
that include either of them, such as `terminal` or `terminal-images`.

The `syntax-lipan` feature uses the same pure-Rust lexer on native and
`wasm32` targets. See [Syntax highlighting](text-editing.md#syntax-highlighting)
for language selection and palette overrides.

When `syntax-syntect` is enabled, native builds use Syntect's Oniguruma backend,
while `wasm32` builds use the pure-Rust `fancy-regex` backend, so syntax
highlighting does not pull C Oniguruma into browser builds. The optional
`syntax-extra` feature uses the same target-appropriate backends with the
bat-curated grammar set. The fancy build omits these seven definitions because
their regex features cannot be compiled infallibly: ARM Assembly, Hosts File,
JavaScript (Babel), PowerShell, Regular Expressions (Elixir), Salt State (SLS),
and VimHelp. The extra syntax data adds about 0.6 MiB to the binary.

Native process streaming is not part of the wasm API. The `tui_lipan::process`
module and crate-root exports such as `ProcessSpec` and `ProcessEvent` are gated
with `#[cfg(not(target_arch = "wasm32"))]`; browser builds should use web APIs
or a server bridge for subprocess-like work.

## Public API

```rust
// src/app/web_runner.rs  (wasm32 + `web` feature only)

pub fn mount_web<C: Component>(
    component: C,
    props: C::Properties,
    term: JsValue,    // xterm.js Terminal object
    cols: u16,
    rows: u16,
) -> Result<WebTerminal<C>>

impl<C: Component> WebTerminal<C> {
    pub fn dispatch_key_event(&mut self, ev: &web_sys::KeyboardEvent) -> Result<bool>;
    pub fn dispatch_mouse_event(&mut self, event: MouseEvent) -> Result<()>;
    pub fn dispatch_message(&mut self, msg: C::Message) -> Result<()>;
    pub fn set_viewport(&mut self, cols: u16, rows: u16) -> Result<()>;
}
```

`WebTerminal` is not `#[wasm_bindgen]` itself - wrap it in your own
`#[wasm_bindgen]` struct (see the web examples) so you control the JS API
surface.

## React and Solid

Use `LipanTerminal` to embed a Rust component in an existing browser page.
Build the [WASM handle](#writing-a-web-app) first. Both adapters use
the same constructor and methods as the [counter](../examples/web/hello/src/lib.rs).
For a keyboard-only app you can omit `on_mouse`. Export `prime_clipboard_text`
to pass plain text from a browser paste event to the web clipboard cache.

The [npm package](../examples/web/package.json) has separate React and Solid
entry points. Install the archive in an app with either React 18+ or Solid 1.9.
The package includes the components and their TypeScript declarations. Your
app supplies the WASM handle and its matching binary.

```bash
# From the tui-lipan checkout
(cd examples/web && npm pack)
# In your app
npm install /path/to/tui-lipan/examples/web/tui-lipan-web-0.1.0.tgz @xterm/xterm@6.0.0
```

Initialize WASM once in your browser entry point, before rendering the component.
Use the import for your framework. Both accept the same JSX and TypeScript props.

```tsx
import { LipanTerminal } from "@tui-lipan/web/react";
// For Solid, import { LipanTerminal } from "@tui-lipan/web/solid";
import "@xterm/xterm/css/xterm.css";
import init, { WebHelloHandle } from "./pkg/tui_lipan_web_hello.js";

await init();

export function Counter() {
  return <LipanTerminal handle={WebHelloHandle} className="counter" />;
}
```

Give the container a height. The terminal fits when its **container** resizes,
including when a sidebar opens. It leaves focus with the page until the user
clicks or tabs into the terminal. Tab and Shift+Tab move between page controls.
Browser zoom shortcuts pass through. The adapters send committed IME text to
the handle one Unicode character at a time and leave candidate selection to the IME.

```css
.counter { width: 100%; height: 18rem; }
```

Use the optional `update` callback to apply props without resetting the app.
For example, if your WASM handle exports `set_filter`, render
`<LipanTerminal handle={SearchHandle} className="counter" update={app => app.set_filter(props.query)} />`.
React applies the callback on mount and when its identity changes. Solid tracks
signals read inside the callback. Keep updates idempotent because React Strict
Mode may repeat them. Changing `handle` starts a fresh app. The adapter owns
`free()` and disposes the terminal on unmount. Keep these components client-side.

To check both adapters against the real counter with Node, wasm-pack and Chromium,
run from the repository root. The [fixture](../examples/web/adapters/fixture.ts)
includes both framework entry points. The check installs the packed archive in a temporary consumer before compiling and running that fixture.

```bash
cd examples/web
npm ci
(cd hello && wasm-pack build --dev --target web)
CHROME_BIN=/path/to/chromium npm run test:package
```

## Writing a web app

### 1. Create a sub-crate

Web examples must be separate workspace members with `crate-type = ["cdylib"]`.
They cannot be inlined as `[[example]]` entries in the root workspace.

```
my-app/
├── Cargo.toml        [workspace] entry, cdylib crate-type
├── src/lib.rs        component + #[wasm_bindgen] handle
├── index.html
├── serve.py          MIME-aware dev server
└── package.json      @xterm/xterm + @xterm/addon-fit
```

`Cargo.toml`:
```toml
[package]
name    = "my-tui-web-app"
version = "0.1.0"
edition = "2024"

[lib]
crate-type = ["cdylib"]

[dependencies]
tui-lipan   = { path = "…", default-features = false, features = ["web"] }
wasm-bindgen = "0.2"
web-sys = { version = "0.3", features = ["KeyboardEvent"] }

[workspace]   # isolates this crate from the root workspace
```

### 2. Implement a component

Components are identical to native ones - no web-specific code inside the
component itself.

```rust
use tui_lipan::prelude::*;

struct Counter;

impl Component for Counter {
    type Message = ();
    type Properties = ();
    type State = i32;

    fn create_state(&self, _: &()) -> i32 { 0 }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Frame::new()
            .border(true)
            .child(Text::new(format!("count: {}", ctx.state)))
            .into()
    }

    fn update(&mut self, (): (), _: &mut Context<Self>) -> Update { Update::none() }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('+') => { ctx.state += 1; KeyUpdate::handled(Update::full()) }
            KeyCode::Char('-') => { ctx.state -= 1; KeyUpdate::handled(Update::full()) }
            _ => KeyUpdate::unhandled(Update::none()),
        }
    }
}
```

### 3. Expose to JavaScript

```rust
use wasm_bindgen::prelude::*;
use tui_lipan::{WebTerminal, mount_web};

#[wasm_bindgen]
pub struct AppHandle {
    app: std::cell::RefCell<WebTerminal<Counter>>,
}

#[wasm_bindgen]
impl AppHandle {
    #[wasm_bindgen(constructor)]
    pub fn new(term: JsValue, cols: u16, rows: u16) -> Result<AppHandle, JsValue> {
        let app = mount_web(Counter, (), term, cols, rows)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;
        Ok(Self { app: std::cell::RefCell::new(app) })
    }

    pub fn on_key_down(&self, ev: web_sys::KeyboardEvent) -> Result<(), JsValue> {
        let handled = self.app.borrow_mut().dispatch_key_event(&ev)
            .map_err(|e| JsValue::from_str(&e.to_string()))?;
        if handled {
            ev.prevent_default();
        }
        Ok(())
    }

    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), JsValue> {
        self.app.borrow_mut().set_viewport(cols, rows)
            .map_err(|e| JsValue::from_str(&e.to_string()))
    }

    // Canonical browser mouse bridge used by web examples.
    pub fn on_mouse(
        &self,
        x: i32,
        y: i32,
        button: u8,
        phase: u8,
        is_wheel: bool,
        shift: bool,
        alt: bool,
        ctrl: bool,
    ) -> Result<(), JsValue> {
        let x = x.clamp(0, i32::from(u16::MAX)) as u16;
        let y = y.clamp(0, i32::from(u16::MAX)) as u16;
        let mods = KeyMods { ctrl, alt, shift, ..KeyMods::NONE };

        // map (button, phase, is_wheel) -> MouseKind.
        // unsupported wheel/button codes should be ignored.
        let event = MouseEvent { x, y, kind: /* ... */, mods };

        self.app.borrow_mut().dispatch_mouse_event(event)
            .map_err(|e| JsValue::from_str(&e.to_string()))
    }
}
```

`WebTerminal::dispatch_mouse_event(MouseEvent)` stays the runtime API. The wasm
handle method above is an example-facing adapter layer.

### 4. HTML + JS glue

```html
<link rel="stylesheet" href="./node_modules/@xterm/xterm/css/xterm.css" />
<div id="term" style="height:100%;width:100%"></div>
<script type="module">
  import { Terminal }  from "./node_modules/@xterm/xterm/lib/xterm.mjs";
  import { FitAddon }  from "./node_modules/@xterm/addon-fit/lib/addon-fit.mjs";
  import { parseSgrMouse } from "../shared/sgr_mouse.js";
  import init, { AppHandle } from "./pkg/my_tui_web_app.js";

  await init();
  const term = new Terminal({ fontFamily: "monospace" });
  const fit  = new FitAddon();
  term.loadAddon(fit);
  term.open(document.getElementById("term"));
  fit.fit();

  const app = new AppHandle(term, term.cols, term.rows);

  term.attachCustomKeyEventHandler(event => {
    if (event.type !== "keydown") return true;
    if (event.key !== "Tab") app.on_key_down(event);
    return false;
  });

  term.onData((data) => {
    const mouse = parseSgrMouse(data);
    if (!mouse) return;
    app.on_mouse(
      mouse.x,
      mouse.y,
      mouse.button,
      mouse.phase,
      mouse.isWheel,
      mouse.shift,
      mouse.alt,
      mouse.ctrl,
    );
  });

  window.addEventListener("resize", () => {
    fit.fit();
    app.resize(term.cols, term.rows);
  });
</script>
```

The shared `parseSgrMouse` helper preserves xterm SGR behavior (`m` release,
wheel bit, drag/down/up phase, modifier bits). Keep both examples on the same
parser + `on_mouse(x, y, button, phase, is_wheel, shift, alt, ctrl)` bridge so
mouse semantics stay consistent.

Load xterm from `node_modules/` and use a MIME-aware
dev server. In this repo, example servers run from `examples/web/` so shared
assets under `examples/web/shared/` resolve from both example pages.

### 5. Build and run

```bash
npm install           # installs @xterm/xterm and @xterm/addon-fit
wasm-pack build --target web
python3 serve.py      # serves with correct .mjs / .wasm MIME types
# open http://localhost:8080
```

`cargo check --target wasm32-unknown-unknown` is the fast iteration loop
before a full `wasm-pack build`.

## Web examples in this repo

Each browser example is a standalone wasm `cdylib`. With Node, Python 3
and `wasm-pack` installed, build both and start a local server from the
repository root.

```bash
make -C examples/web hello-build search-palette-build
BIND=127.0.0.1 python3 examples/web/hello/serve.py
```

- Open [the counter](http://127.0.0.1:8080/hello/). Change the frame title,
  label, starting value, step or border style. Click the preview or tab into it,
  then press `+` or `-`. Editing a setting restarts the count.
- Open [the search palette](http://127.0.0.1:8080/search_palette/). Change the
  modal title and width or replace the entries. Each line is a path, optionally
  followed by `| description`. Use `# Heading` for a group and blank lines for
  spacers. Each edit opens the palette with a fresh filter. Type in the preview
  to search, press Enter to select a result and press `/` to reopen the palette.

### Share an example

**Copy link** saves the settings in the address bar and copies the URL.
If the browser blocks clipboard access, copy the selected URL manually.
A recipient needs access to the same static files. A loopback link works
on another computer only if it also serves the examples at that address.
**Reset** restores the original settings and removes the fragment.

Links include all editor fields, including entry text. Leave private data out
of the editor. The versioned fragment stays in the browser and survives
reloads. It excludes preview interactions such as key presses, search queries
and selections. Invalid links show a warning and load the default example.

### How edits reach Rust

Both pages use `examples/web/shared/editor.js` to validate the fields and
call the example handle's `configure` method. `WebTerminal::dispatch_message`
delivers a typed message to the mounted component. The counter updates
`Frame` and `Text`. The palette updates `Modal` and `SearchPalette::entries_arc`
and changes `reset_key` to clear the old filter. **View Rust source** opens
the component and its WASM handle. Changes to Rust code require rebuilding
the example. The editor accepts data only.

To check both pages in a browser, leave the server running and use a second
shell. Set `CHROME_BIN` to your Chromium executable. Playwright is only
needed for this check.

```bash
npm install --prefix examples/web --no-save playwright-core@1.66.1
CHROME_BIN=/usr/bin/chromium node examples/web/check-editor.mjs
```

## Mouse copy confirmation

The [mouse copy callback](clipboard.md#confirming-a-mouse-copy) waits for the browser to accept
or reject the write. A rejection reports `ServiceError::Failed` and leaves the cached text alone.

Register `ctx.clipboard().on_mouse_copy(Some(ctx.link().callback(Msg::Copied)))` during
initialization. Return `Update::render()` from the message handler to show the result
even if the user sends no more input.

The browser tests use controlled clipboard promises and inspect the output sent to xterm.js.
With `wasm-bindgen-test-runner` and `chromedriver` on your path, run them from the repository root.

```bash
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --target wasm32-unknown-unknown --manifest-path tests/web_clipboard/Cargo.toml
```

## Known limitations

| Limitation | Notes |
|---|---|
| Mouse capture model differs from DOM | xterm DECSET mouse reporting (`1000/1002/1006`) owns drag/select input |
| Async task timing differs from native | wasm `web` builds use `spawn_local` on the browser event loop (single-threaded); minimal no-`web` wasm builds run command closures synchronously |
| Command cancellation is cooperative | `LatestOnly` marks tokens cancelled, but synchronous CPU-bound wasm closures cannot observe cancellation until they yield or return |
| Clipboard read is best-effort | `navigator.clipboard.readText()` is async/user-gesture gated; sync bridge returns cached value when available |
| No image protocols | kitty/sixel/iterm not supported by xterm.js by default |
| No terminal embedding | PTY access requires a native host |
| No file watching | [`WatchedFile`](design/in-process-hot-reload.md) keeps its initial value; `load` and `watch` do nothing and report no error |
| Full repaint on first frame / resize | stable viewport paints use incremental frame diffs |

## Architecture notes

- **`Instant`** - all `std::time::Instant` uses are replaced with
  `web_time::Instant` (backed by `performance.now()` on wasm). Native builds
  are unaffected.
- **Native dependencies** such as `libc` are target-gated. Browser builds
  exclude desktop URL launchers and native filesystem traversal.
- **Scrollback** - the paint prefix emits `\x1b[3J` (erase saved lines) before
  each frame so old content does not accumulate in the xterm.js scrollback
  buffer when the viewport is resized.
- **Symbol encoding** - `CapturedCell.symbol` is already a valid Unicode
  grapheme cluster; no additional encoding step is needed.
