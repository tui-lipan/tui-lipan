# lipan-vt

A headless Rust terminal emulator. Feed it PTY output or recorded bytes and
read the resulting screen, styled cells, cursor and scrollback. It needs no
terminal window, renderer or PTY library.

```rust
use lipan_vt::{CellAttrs, Terminal};

let mut vt = Terminal::new(2, 40, 1000);
vt.feed(b"building\r\n\x1b[1;32mdone\x1b[m");
assert_eq!(vt.text(), "building\ndone");
let row = vt.row(1).unwrap();
assert!(row.cells()[0].attributes().contains(CellAttrs::BOLD));

let mut replies = Vec::new();
vt.feed_with(b"\x1b[6n", |bytes| replies.extend_from_slice(bytes));
assert_eq!(replies, b"\x1b[2;5R");
```

Rows and columns are zero-based. Row zero is the oldest retained row.
Use `history_size()` for the first live row. `text()` separates physical
rows with newlines, including soft wraps and trailing empty rows.
`row()` exposes the wrap bit and all columns, including wide spacers.
`set_grapheme_clustering(true)` enables DEC mode 2027 by default.

Use `feed_with` for interactive programs and queue replies back to the
child process. `feed` discards replies. Handle any pending OSC 52 writes
with `drain_clipboard_events` after each batch. The queue retains the first
1,024 requests up to 4 MiB of decoded text. It drops a write that exceeds
either limit and ignores subsequent writes until drained. The library never
touches the host clipboard.
Hosts choose a deadline for synchronized updates and call `flush_sync` if
the application leaves one open. Keyboard encoding, shell integration,
image rendering and session transport belong to the host.

The default build has no optional features. `serde` enables serialization
of the modifyOtherKeys mode. `image-placeholders` reserves Kitty's image
placeholder for a graphics-aware host.

## Integrating an engine

Use `Terminal` for direct emulation. Hosts that also support other engines
can use [`integration::TerminalEngine`] to read borrowed rows and receive
ordered events through [`integration::EngineObserver`]. The native
implementation is [`integration::NativeEngine`].

When upgrading from 0.1, replace `lipan_vt::engine` imports with
`lipan_vt::integration` and `lipan_vt::replay` with
`lipan_vt::integration::replay`. Remove the `alacritty` feature. The
Alacritty adapter now lives in tui-lipan under its `terminal` feature.

## Standalone benchmarks

The [four-engine benchmark](https://github.com/tui-lipan/tui-lipan/tree/main/benches/standalone-vt)
runs lipan-vt, alacritty_terminal, libghostty-vt and rio-vt in separate release
executables. It measures the engine directly, without PTY transport or rendering.

On Linux with a Ryzen 7 9700X, the local lipan-vt build at `4c140430` had the
highest median throughput in **52 of 67** ingestion cases where all four engines
were ranked. It also used the least active memory in both history tests.
Ghostty used less memory after idle compression. Rio led on 64-byte Japanese
reads and Alacritty led on one-byte ASCII writes.

See the [raw trials and summaries](https://github.com/tui-lipan/tui-lipan/tree/main/benches/standalone-vt/results)
for per-case medians, engine versions, verification and exclusions.
