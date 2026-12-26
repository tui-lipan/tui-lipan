# tui-lipan web search_palette

Browser/WASM port of `examples/search_palette_hub.rs` (Palette tab) using xterm.js and the `web`
backend. Edit the modal title, width and entries to open a fresh search.
Enter one path per line, optionally followed by `| description`. Use `# Heading`
for group headers and blank lines for spacers. Click the terminal or tab into
it to filter results.

Use **Copy link** to share the editor settings with someone who can open the same
site. **Reset** returns to the defaults. See the [web guide](../../../docs/web-backend.md#web-examples-in-this-repo)
for link contents and browser checks.

## Prerequisites

- [wasm-pack](https://rustwasm.github.io/wasm-pack/installer/)
- Node (for npm - only needed to install xterm from `node_modules`)

## Build and run

```bash
cd examples/web/search_palette
npm install
wasm-pack build --target web
python3 serve.py
# open http://localhost:8080
```

Or from the repo root:

```bash
make -C examples/web search-palette
```

`serve.py` serves the shared editor and the example from the same origin,
with MIME types for JavaScript, WASM and the Rust source link.

## Measure browser latency

After building and starting the server, open
[the latency page](http://localhost:8080/search_palette/latency.html) in a visible tab.
It opens the palette at 116 × 36, alternates typing `a` and pressing Backspace, and
checks the displayed result count after each edit. Each run discards ten warmups
and reports 200 samples. The second run varies the delay by 0–16 ms to sample
different points in the display refresh cycle.

All timings start when a synthetic keydown enters the WASM handle. The page measures
when the application writes ANSI, when xterm.js finishes parsing it and when its
`onRender` callback runs. Hardware input, browser key routing and physical display
latency are outside these measurements. Keep the browser version, display refresh
rate and build settings fixed across comparisons.

## Optional size optimization

After `wasm-pack build`, run:

```bash
wasm-opt -O2 -o pkg/tui_lipan_web_search_palette_bg.wasm pkg/tui_lipan_web_search_palette_bg.wasm
```

This usually reduces wasm size significantly for release/dev sharing builds.

## Fast iteration

```bash
cargo check --target wasm32-unknown-unknown
```

Optional watch loop:

```bash
cargo watch -w ../../.. -w src -s 'wasm-pack build --target web'
```

## Controls

| Input | Action |
|---|---|
| `/` | Open search palette |
| `Esc` | Close palette |
| `↑`/`↓` | Move selection |
| `Enter` | Activate selected item |
| `t` or `Ctrl+t` (while open) | Toggle transparent modal frame |

## Why a separate workspace?

This crate uses `crate-type = ["cdylib"]` and `--features web`, which must not
leak into the root workspace's native `cargo check`. The `[workspace]` table in
this `Cargo.toml` declares it a standalone workspace, so `cargo check
--workspace` at the repo root never builds it.
