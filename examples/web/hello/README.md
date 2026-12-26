# tui-lipan web hello

Edit the frame title, label, initial count, step and border style while the
counter runs in xterm.js. Each change restarts the count. Click the terminal
or tab into it to try the keyboard controls.

Use **Copy link** to share the editor settings with someone who can open the same
site. **Reset** returns to the defaults. See the [web guide](../../../docs/web-backend.md#web-examples-in-this-repo)
for link contents and browser checks.

## Prerequisites

- [wasm-pack](https://rustwasm.github.io/wasm-pack/installer/)
- Node (for npm - only needed to install xterm from node_modules)

## Build and run

```bash
cd examples/web/hello
npm install
wasm-pack build --target web
python3 serve.py
# open http://localhost:8080
```

Or from the repo root:

```bash
make -C examples/web hello
```

`serve.py` serves the shared editor and the example from the same origin,
with MIME types for JavaScript, WASM and the Rust source link.

## Fast iteration

```bash
cargo check --target wasm32-unknown-unknown
```

Optional watch loop:

```bash
cargo watch -w ../../.. -w src -s 'wasm-pack build --target web'
```

Checks the full wasm32 compile without the wasm-pack link step.

## Optional size optimization

After `wasm-pack build`, run:

```bash
wasm-opt -O2 -o pkg/tui_lipan_web_hello_bg.wasm pkg/tui_lipan_web_hello_bg.wasm
```

This usually reduces wasm size significantly for release/dev sharing builds.

## Controls

| Key | Action |
|-----|--------|
| `+` / `=` | Increment counter |
| `-` / `_` | Decrement counter |
| Resize window | Reflows layout |

## Why a separate workspace?

This crate uses `crate-type = ["cdylib"]` and `--features web`, which must not
leak into the root workspace's native `cargo check`. The `[workspace]` table in
this `Cargo.toml` declares it a standalone workspace, so `cargo check
--workspace` at the repo root never builds it.
