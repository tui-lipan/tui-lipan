# @tui-lipan/bridge

Declarative [tui-lipan](https://tui-lipan.dev) terminal UI components for Node.js and TypeScript.
Pure ESM with zero runtime dependencies and bundled `.d.mts` declarations.

## Requirements

- Node.js 20+ (Node 26+ for running `.mts` files directly without a compile step).
- The matching `lipan-bridge` standalone binary (same version as `VERSION`) on `PATH`,
  or `LIPAN_BRIDGE` pointing at the executable path.

```sh
lipan-bridge --version
```

## Quick example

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
  console.log(app.frame.text);
} finally {
  await app.close();
}
```

For interactive terminal sessions, replace `Session` with `await run(counter)` and start it with
`lipan-bridge run node app.mjs`.

See the [lipan-bridge README](../README.md) for the full builder reference, version matching
rules, release procedure and limits.
