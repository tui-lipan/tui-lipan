# lipan-bridge

Build a terminal UI in Python, TypeScript or JavaScript. Keep state and callbacks
in your language. Rust mounts one tui-lipan component, handles layout, focus,
mouse and keyboard input, and paints the screen. The same view can run offscreen
in tests with no TTY. Communication uses private process pipes and UTF-8 JSON.
There is no native extension to compile.

## Install

To host extensions in your own app, run `cargo add lipan-bridge` and read
[Embed in an app](#embed-in-an-app). It bundles the Node and Python clients, so
extensions need nothing else.

To build whole components in Python or Node, `lipan-bridge` ships as three
matching artifacts that share tui-lipan's version (currently `0.64.1`):

1. **Standalone binary (`lipan-bridge`)**: native Rust executable on `PATH`, or
   pointed to by `LIPAN_BRIDGE`. Install it with `cargo install lipan-bridge`
   and check it with `lipan-bridge --version`.
2. **Python package (`lipan-bridge`, import name `lipan`)**: pure-Python wheel
   with PEP 561 `py.typed` metadata (`python/pyproject.toml`).
3. **Node / TypeScript package (`@tui-lipan/bridge`)**: pure-ESM package with
   bundled `.d.mts` declarations (`node/package.json`).

### Standalone binary installation

Preview the target triple, release archive URL, checksum URL and destination
without downloading or writing anything:

```sh
sh crates/lipan-bridge/scripts/install-binary.sh --dry-run
```

To install a locally built release archive offline with SHA-256 verification:

```sh
sh crates/lipan-bridge/scripts/install-binary.sh \
  --from-archive dist/lipan-bridge-v0.64.1-$(rustc -vV | sed -n 's/^host: //p').tar.gz \
  --checksums dist/SHA256SUMS.txt \
  --dir "$HOME/.local/bin"
```

When a GitHub release `lipan-bridge-v<version>` is published, the same script
without `--from-archive` downloads the archive and `SHA256SUMS.txt`, verifies
the checksum, checks `lipan-bridge --version` and installs the matching binary.
Windows release archives are `.zip` bundles containing `lipan-bridge.exe`.

### Local package installs

Use Rust, Node.js with npm and a Python 3.11+ build environment with pip and
setuptools 77.0.3 or later. These commands create local files without registry
credentials.

```sh
python3 crates/lipan-bridge/scripts/build-artifacts.py --all --dry-run   # preview
python3 crates/lipan-bridge/scripts/build-artifacts.py --all --out-dir /tmp/lipan-dist
```

Install the locally built packages into any external project:

```sh
pip install --no-deps /tmp/lipan-dist/lipan_bridge-0.64.1-py3-none-any.whl
npm install /tmp/lipan-dist/tui-lipan-bridge-0.64.1.tgz
```

Then import `from lipan import ...` in Python or `import { ... } from "@tui-lipan/bridge"`
in JavaScript / TypeScript.

### Matching versions

The binary and language packages communicate over an internal JSON pipe protocol
and **must stay on the same version**:

- `Cargo.toml`, `python/pyproject.toml`, `python/lipan/__init__.py` (`__version__`),
  `node/package.json` and `node/lipan.mjs` (`VERSION`) must all match.
- Check parity with `python3 crates/lipan-bridge/scripts/build-artifacts.py --check-versions`.
- Offscreen sessions send `client_version` in the opening handshake and reject
  mismatches with `BridgeError`.
- `lipan-bridge run` exports `LIPAN_BRIDGE_VERSION`; `run()` in Python and Node
  rejects mismatches before mounting the component.

## Try it (in-checkout workflow)

Run from the workspace root with Rust 1.96+ and Python 3.10+ or Node.js 20+
(Node 26 for executing `.mts` directly). Both bindings use only standard runtime
libraries and work directly from the checkout with no build step for Python or JS.

```sh
cargo build -p lipan-bridge
export LIPAN_BRIDGE="${CARGO_TARGET_DIR:-$PWD/target}/debug/lipan-bridge"
export PYTHONPATH="$PWD/crates/lipan-bridge/python"
cd crates/lipan-bridge

# Interactive examples, one at a time
"$LIPAN_BRIDGE" run python3 examples/greeting.py
"$LIPAN_BRIDGE" run node examples/greeting.mts

# Offscreen JavaScript example
node examples/counter.mjs
```

In the greeting card, press Tab to focus Name, type a name and press Enter.
Tab to Uppercase and press Space. Tab again and use Left or Right to pick
a greeting. On the slider, use the arrows to change the number of exclamation
marks. Activate Greet by mouse or keyboard. Quit with the Quit button or
Ctrl+Q. See [Python](examples/greeting.py) and
[TypeScript](examples/greeting.mts) for the complete apps.

The native launcher owns the terminal. It starts the given program directly.
Reserve the component's stdin and stdout for `run` and direct diagnostics to
stderr. Only launch trusted programs. Offscreen calls start the bridge themselves,
using `LIPAN_BRIDGE` or `lipan-bridge` on PATH. If you copy the Node module
outside `node/`, keep [its declarations](node/lipan.d.mts) next to [lipan.mjs](node/lipan.mjs).

## Components

A `Component` is a synchronous function or callable object returning an
`Element`. Compose functions freely and keep state outside the view. Construct
stateful child instances once and call them from the parent view. Each event
runs the handler from the current view, then sends a complete new view before
the next input. Keep handlers brief since the UI waits for the response.

```python
from lipan import Element, Session, button, column, text

class Counter:
    count = 0

    def add(self) -> None:
        self.count += 1

    def __call__(self) -> Element:
        return column(text(f"Count {self.count}"), button("add", "Add", self.add))

with Session(Counter(), 24, 4) as app:
    app.click("add")
    assert app.frame.control("add").focused
    assert "Count 2" in app.key("enter").text
```

In Node / TypeScript (using the installed `@tui-lipan/bridge` package, or
`./node/lipan.mjs` inside the checkout):

```js
import { Session, button, column, text } from "@tui-lipan/bridge";

let count = 0;
const counter = () => column([
  text(`Count ${count}`),
  button("add", "Add", () => { count++; }),
]);

const app = await Session.open(counter, 24, 4);
try {
  await app.click("add");
  console.log((await app.key("enter")).text);
} finally {
  await app.close();
}
```

For an interactive version, replace the session block with `run(Counter())`
in Python or `await run(counter)` in Node, import `run` and use the native
launcher above.

### Builders and events

Python takes children as positional arguments and options as keywords.
Node takes an array of children and a final options object. All interactive
controls accept `disabled`. Give each a nonempty accessible label and a
stable ID unique across the view, up to 128 ASCII letters, digits or
characters from `-_.:/`. The ID is used for reconciliation, focus, callbacks
and automation. Keep it with the item when a list changes order.

| Python | Node | Behavior |
| --- | --- | --- |
| `column(*items)` | `column(items)` | Vertical stack, fills available space. Default gap 0. |
| `row(*items)` | `row(items)` | Horizontal stack, content height. Default gap 1. Both stacks take `gap`, `padding` (0–255 cells) and `border`. |
| `text(value)` | `text(value)` | Optional `bold`, RGB hex `color` (such as `"#6ee7cf"`), or host theme `tone` (`"muted"`, `"accent"`, `"success"`, `"warning"`, `"error"`). `color` and `tone` are mutually exclusive. |
| `progress(value)` | `progress(value)` | Single-line progress bar for `value` in `0..1`. Optional `label` and host theme `tone`. |
| `button(id, label, on_press)` | `button(id, label, onPress)` | Click, Enter or Space calls the handler with no arguments. |
| `checkbox(id, label, checked, on_toggle)` | `checkbox(id, label, checked, onToggle)` | Handler receives the new boolean. |
| `tabs(id, label, items, selected, on_select)` | `tabs(id, label, items, selected, onSelect)` | Handler receives the selected tab label. Left and Right move between tabs. Home and End select the first and last. |
| `slider(id, label, value, on_change)` | `slider(id, label, value, onChange)` | Handler receives a number. The arrow keys adjust by `step` (default 1). Home and End move to `min` and `max` (defaults 0 and 100). |
| `input_field(id, label, value, on_change)` | `inputField(id, label, value, onChange)` | Single-line editor. Change and optional `on_submit` / `onSubmit` handlers receive the complete string. Options include `placeholder` and `masked`. The label supplies the accessible name. Add visible text separately. |
| `text_area(id, label, value, on_change)` | `textArea(id, label, value, onChange)` | Multi-line editor. Handler receives the complete string. Options: `placeholder`, `rows` (1–256 content lines, or flex when omitted), `wrap` (default true), `border` (default true) and `read_only` / `readOnly`. |
| `number_input(id, label, value, on_change)` | `numberInput(id, label, value, onChange)` | Editable numeric field (`float \| None` / `number \| null`). Draft edits, Escape cancellation and range validation stay local in Rust; handler runs on valid Enter, blur or Up/Down/PageUp/PageDown commits. Options: `min`, `max`, `step` (default 1), `placeholder` and `required`. |
| `select(id, label, options, selected, on_select)` | `select(id, label, options, selected, onSelect)` | Dropdown picker with unique nonblank options and optional `selected`. Click or Enter opens the popup list; closed-trigger arrows and typeahead pick directly. Options: `placeholder` (default `"Select..."`). |
| `radio(id, label, options, selected, on_select)` | `radio(id, label, options, selected, onSelect)` | Single-choice radio group with unique nonblank options and optional `selected`. Arrows, Home and End move selection and roving focus. Options: `horizontal` (default false). |

All form controls are controlled. Store the new value in the handler and pass it
back on the next view.

- Give `tabs`, `select` and `radio` a nonempty list of unique, nonblank strings.
  Each option doubles as its identity, so reordering keeps selection with the
  same label. If you remove the selected item, pass another item (or `None` /
  `null` for `select` and `radio`) in the same update.
- `slider` and `number_input` require finite numbers and a positive `step`.
  When both `min` and `max` are set, `min` must be strictly less than `max` and
  any non-null `value` must lie within `[min, max]`. Fractional steps work in
  both bindings.
- For `number_input`, an invalid draft sets `control.invalid` to `True` / `true`
  and leaves the committed value unchanged until the user fixes or cancels
  (`Escape`) it. Updating `value` externally from your component resets any
  in-progress draft and error.

The runtime keeps input and text-area caret and selection state.
Masking hides displayed characters on `input_field`. The application and bridge
still exchange the full value. Keep those pipes private and treat captures as
sensitive.

A handler can return nothing, request focus after the update with `Focus(id)`
or `focus(id)`, or end the session with `Quit()` or `quit()`. A quit returns
the last frame and sets `closed` on an offscreen session.

### Offscreen API

- `render(view, width, height)` captures one frame and closes the process.
  Dimensions default to 80 × 24. Await it in Node.
- Use `Session(view, width, height)` in a Python `with` block or
  `await Session.open(view, width, height)` in Node. Close Node sessions
  in `finally`. Await each action before starting another.
- Read `session.frame` or the frame returned by `focus(id)`, `click(id)`,
  `hover(id)`, `key("shift+tab")`, `type_text(value)` / `typeText(value)`
  or `resize(width, height)`. Keys use one [framework key binding](../../docs/keybindings.md)
  at a time. Typing dispatches individual characters. Use `key("enter")`
  to submit.
- A frame has `width`, `height`, `text` (rows with trailing spaces trimmed),
  `ansi` (styled rows), and `controls`. Use `frame.control(id)` for the
  accessible name, role (`button`, `checkbox`, `textbox`, `textarea`,
  `spinbutton`, `slider`, `tablist`, `combobox`, `radiogroup`), `enabled`,
  `focused`, `checked`, `invalid`, `expanded` (`combobox` only) and clipped
  cell bounds (`x`, `y`, `width`, `height`) from the committed semantic tree.
  For `tablist`, `radiogroup`, `combobox`, `slider` and `spinbutton`,
  `control.value` gives the selected label or committed numeric value
  (`None` / `null` when unset). Text inputs and text areas leave `value` unset
  (`None` in Python, `undefined` in Node).

## Embed in an app

Use the `lipan_bridge` library target (`lipan_bridge::embed`) to host small
extension views inside an existing `tui-lipan` application without letting the
extension block or crash the UI thread.

### Host side (Rust)

- Spawn a child process with `ExtensionProcess::spawn(command, init, on_event)`.
  `on_event` runs on background threads and delivers `ProcessEvent::Ready`,
  `View`, `Message`, `Stderr` (one line truncated to 2 KiB) and a single final
  `Exited { error }`.
- Send UI events or app-specific payloads with `ExtensionProcess::send(HostMessage)`.
  `send` never blocks; it returns `EmbedError::QueueFull` when the bounded
  outgoing queue is full or `EmbedError::Closed` after exit.
- Mount each surface with `tui_lipan::child(|| RemoteSurface, RemoteSurfaceProps { surface, scope, view, on_event })`.
  `scope` prefixes control IDs as `<scope>/<id>` and must be unique among mounted
  surfaces. Include the extension in it when several share a surface name.
  `RemoteSurface` takes its natural content height with wrapped text and applies optimistic local edits keyed
  by event sequence number (`seq`) until the extension's `ack` catches up.
- Dropping `ExtensionProcess` closes stdin without blocking the caller, allows
  250 ms for a clean exit, then terminates the child (and its whole process
  group on Unix) and reaps it.
- Before the host exits, call `ExtensionProcess::shutdown_all(processes, timeout)`. It waits until the
  processes are gone, so one that ignores its closed stdin cannot outlive the host.
- Protocol safety: `ready` must arrive first within 10 s on protocol version 1,
  each inbound line is capped at 1 MiB, views for the same surface coalesce to
  the newest, and an extension sending more than 200 messages/s for 5 s, or 1,000 within one second, is
  stopped.
- Host apps that scaffold new extensions can copy the bundled client files from
  `lipan_bridge::clients::{NODE, NODE_TYPES, PYTHON}`. Embedded mode checks
  only the wire `protocol` number, not the package version.

Try the interactive host example from the workspace root (requires Node.js):

```sh
cargo run -p lipan-bridge --example embed
```

See [examples/embed.rs](examples/embed.rs) and [examples/clock.mjs](examples/clock.mjs).

### Extension side (Node and Python)

In Node / TypeScript:

```js
import { button, column, connect, progress, text } from "@tui-lipan/bridge";

const app = await connect();
let count = 0;

app.surface("main", () => column([
  text(`Host: ${app.host.name}`, { tone: "accent" }),
  progress(Math.min(1, count / 10), { label: `${count}/10`, tone: "success" }),
  button("add", "Add", async () => { count += 1; }),
]));

app.onMessage(async (name, data) => {
  if (name === "reset") {
    count = 0;
    app.redraw("main");
  }
});
app.send("toast", { text: "Ready" });
```

Python offers the same API (`connect()`, `app.surface`, `app.redraw`,
`app.remove_surface`, `app.on_message`, `app.send`, `app.host`, `app.settings`)
using only the standard library. Handlers may be `async`; after each event
handler finishes, its surface redraws with the matching `ack`. Exceptions in
handlers are logged to stderr while the extension keeps running, `console.log`
and `print` are redirected to stderr so stdout stays valid JSON, and the
process exits when stdin closes.

Messages that arrive before the first `onMessage` / `on_message` handler are kept
and handed to it (the newest 256), so an extension can load its data after
`connect()`. End a Python extension with `app.wait()`: it runs until the host
closes stdin, and a script that ends or fails earlier exits. Python runs each
message handler one message at a time, in order.

## Release procedure

The crate is released with tui-lipan by the [release workflow](../../CONTRIBUTING.md#releasing-maintainers).
The binary archives and the Python and Node packages are manual and local-first:
no publish runs in CI or from these scripts without explicit maintainer action.

1. `scripts/bump_version.py` moves all five versions (`Cargo.toml`,
   `python/pyproject.toml`, `python/lipan/__init__.py`, `node/package.json`,
   `node/lipan.mjs`) with tui-lipan's. Confirm:
   ```sh
   python3 crates/lipan-bridge/scripts/build-artifacts.py --check-versions
   ```
2. Run the full Rust and client verification suite below.
3. Start with a clean output directory. Stage each target in that directory
   to include all archives of this version in the checksum list. Build each platform (`--binary --target <triple>
   --profile release-size`) plus `--python` and `--node`, generating `SHA256SUMS.txt`:
   ```sh
   python3 crates/lipan-bridge/scripts/build-artifacts.py --all --profile release-size --out-dir dist
   ```
4. Smoke-test fresh external installs against the built binary archive before
   publishing anything:
   ```sh
   python3 crates/lipan-bridge/scripts/smoke-install.py \
     --archive dist/lipan-bridge-v0.64.1-$(rustc -vV | sed -n 's/^host: //p').tar.gz \
     --checksums dist/SHA256SUMS.txt \
     --wheel dist/lipan_bridge-0.64.1-py3-none-any.whl \
     --tarball dist/tui-lipan-bridge-0.64.1.tgz
   ```
5. Publish in dependency order so installers always find the matching binary:
   1. Tag `lipan-bridge-v<version>` and upload platform binary archives + `SHA256SUMS.txt` to the GitHub Release.
   2. Upload `dist/lipan_bridge-<version>*` to PyPI (`twine upload`).
   3. Publish `dist/tui-lipan-bridge-<version>.tgz` to npm (`npm publish --access public`).

## Limits

- **Separate binary**: neither the Python wheel nor the npm tarball bundles a
  compiled Rust executable. Install the matching `lipan-bridge` binary alongside
  the package.
- **Matching versions**: the pipe protocol is internal; binary and client
  versions must match exactly.
- **Supported surface**: only the builders in the table above are supported.
  Standalone `run` and `Session` use synchronous event-driven updates; embedded
  mode (`connect()`) supports async handlers and unprompted background redraws.
  Browser execution and arbitrary Rust widgets are outside this binding.
- **Message and viewport bounds**: offscreen sizes range from 1 × 1 through
  1024 × 256 cells. Both terminal and offscreen modes limit inbound messages to
  1 MiB per line (including the newline) and views to 24 levels.
- **Error semantics**: invalid views, version mismatches and rejected actions
  end the session with a `BridgeError` offscreen or a nonzero launcher status in
  a terminal. Handler exceptions propagate to the caller.

## Verify

After building the binary and setting `LIPAN_BRIDGE` and `PYTHONPATH`, in
`crates/lipan-bridge` run:

```sh
cargo test -p lipan-bridge
python3 scripts/build-artifacts.py --check-versions
python3 tests/test_lipan.py
node --test tests/node.test.mjs
node tests/session.mts
python3 tests/native.py  # Unix, requires Python and Node, uses disposable PTYs
```

The Cargo tests check the executable protocol, version guard and validation
without requiring language tools. The Python, JavaScript and TypeScript tests
all run the same [mixer](tests/mixer.json) and [form controls](tests/form.json)
scenarios against the offscreen binary. With TypeScript and mypy available,
check the typed consumers separately:

```sh
tsc --strict --noEmit --module NodeNext --target ES2022 examples/greeting.mts tests/session.mts
mypy --strict python/lipan examples/greeting.py tests/test_lipan.py tests/native.py
```
