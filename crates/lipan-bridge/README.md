# lipan-bridge

Build a terminal UI in Python, TypeScript or JavaScript. Keep state and callbacks
in your language. Rust mounts one tui-lipan component, handles layout, focus,
mouse and keyboard input, and paints the screen. The same view can run offscreen
in tests with no TTY. Communication uses private process pipes and UTF-8 JSON.
There is no native extension to install.

## Try it

Run from the workspace root with Rust 1.96 and Python 3.10+ or Node.js.
Use a Node version with built-in TypeScript support for the `.mts` files
(tested with Node 26). Both bindings use only standard runtime libraries.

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
using `LIPAN_BRIDGE` or `lipan-bridge` on PATH. If you move the Node module,
keep [its declarations](node/lipan.d.mts) next to [lipan.mjs](node/lipan.mjs).

## Components

A `Component` is a synchronous function or callable object returning an
`Element`. Compose functions freely and keep state outside the view. Construct
stateful child instances once and call them from the parent view. Each event
runs the handler from the current view, then sends a complete new view before
the next input. Keep handlers brief since the UI waits for the response.

From the crate directory, try this in Python with the environment above.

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

In a Node ES module in the same directory, the equivalent is

```js
import { Session, button, column, text } from "./node/lipan.mjs";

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
| `text(value)` | `text(value)` | Optional `bold` and RGB hex `color`, such as `"#6ee7cf"`. |
| `button(id, label, on_press)` | `button(id, label, onPress)` | Click, Enter or Space calls the handler with no arguments. |
| `checkbox(id, label, checked, on_toggle)` | `checkbox(id, label, checked, onToggle)` | Handler receives the new boolean. |
| `tabs(id, label, items, selected, on_select)` | `tabs(id, label, items, selected, onSelect)` | Handler receives the selected tab label. Left and Right move between tabs. Home and End select the first and last. |
| `slider(id, label, value, on_change)` | `slider(id, label, value, onChange)` | Handler receives a number. The arrow keys adjust by `step` (default 1). Home and End move to `min` and `max` (defaults 0 and 100). |
| `input_field(id, label, value, on_change)` | `inputField(id, label, value, onChange)` | Single-line editor. Change and optional `on_submit` / `onSubmit` handlers receive the complete string. Options include `placeholder` and `masked`. The label supplies the accessible name. Add visible text separately. |

Inputs, checkboxes, tabs and sliders are controlled. Store the new value in
the handler and pass it back on the next view.

- Give `tabs` a list of unique, nonblank strings. The `label` names the strip
  for accessibility. Each item doubles as its identity, so reordering keeps
  the selection with the same label. If you remove the selected item, pass
  another item as `selected` in the same update. Render the content for that
  selection separately.
- A slider shows its label and value. Use finite numbers, a positive step
  and a value within the inclusive range. The minimum must be less than the
  maximum. Fractional steps work in both bindings.

The runtime keeps the input caret and selection.
Masking hides displayed characters. The application and bridge still exchange
the full value. Keep those pipes private and treat captures as sensitive.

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
  accessible name, role, enabled, focused and checked states, and clipped
  cell bounds (`x`, `y`, `width`, `height`) from the committed semantic tree.
  For `tablist` and `slider`, `control.value` gives the selected label and
  numeric value respectively. Other roles leave it unset (`None` in Python,
  `undefined` in Node). Input contents never appear in this field.

Rust uses [AutomationSession](../../docs/automation.md) for offscreen input and
capture. Offscreen sizes range from 1 × 1 through 1024 × 256 cells. Both modes
limit inbound messages to 1 MiB per line, including the newline, and views to
24 levels. Invalid views and rejected actions end the session with a
`BridgeError` offscreen or a nonzero launcher status in a terminal. Handler
exceptions propagate to the caller. The pipe protocol is internal. Keep
the bindings and binary at the same revision.

The supported surface is the builders above and synchronous event-driven
updates. This Node module uses child processes and targets Node applications.
Browser execution, independent background redraws and arbitrary Rust widgets
are outside this binding.

## Verify

After the setup above, in `crates/lipan-bridge` run

```sh
cargo test -p lipan-bridge
python3 tests/test_lipan.py
node --test tests/node.test.mjs
node tests/session.mts
python3 tests/native.py  # Unix, requires Python and Node, uses disposable PTYs
```

The Cargo tests check the executable protocol without requiring language tools.
The Python, JavaScript and TypeScript tests all run the [same mixer
scenario](tests/mixer.json) against the offscreen binary. It checks focus
after a disabled slider becomes enabled, tab selection across item removal,
fractional steps, bounds, resizing and a mouse click. With TypeScript and
mypy available, check the typed consumers separately.

```sh
tsc --strict --noEmit --module NodeNext --target ES2022 examples/greeting.mts tests/session.mts
mypy --strict python/lipan.py examples/greeting.py tests/test_lipan.py tests/native.py
```
