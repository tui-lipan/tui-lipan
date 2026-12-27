# @tui-lipan/web

Mount a tui-lipan WebAssembly application in React or Solid. Install the package
and `@xterm/xterm@6.0.0` alongside React 18+ or Solid 1.9. Only the framework you
use is required. This is a client-side component.

```tsx
import { LipanTerminal } from "@tui-lipan/web/react";
// For Solid, use "@tui-lipan/web/solid".
import "@xterm/xterm/css/xterm.css";
import init, { WebHelloHandle } from "./pkg/tui_lipan_web_hello.js";

await init();

export function Counter() {
  return <LipanTerminal className="counter" handle={WebHelloHandle} />;
}
```

Give the container a height, for example `.counter { height: 18rem }`.
The component fits its terminal to the container and frees the WASM handle
on unmount. An optional `update` callback receives the live handle for applying
props. Changing the handle constructor starts a fresh app.

See the [web guide](https://github.com/tui-lipan/tui-lipan/blob/main/docs/web-backend.md#react-and-solid)
for the Rust handle, input handling and a runnable counter.
