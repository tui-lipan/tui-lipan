# Should Native become the default after the replay repairs?

**Keep Native opt-in at [af4cf10](https://github.com/tui-lipan/tui-lipan/commit/af4cf1030a0b62d5608f429135872019850cf818).**
Native led the two integrated reference engines on every measured ingestion
and resize case. Reconnecting can still lose text, and rapid typing under
compilation missed the [latency target](../../native-terminal-readiness.md).
The separate crate also needs a compatible release before the framework ships.

## What still loses text

Start a Native screen with 40 rows, 120 columns and 2,000 history rows.
The program enables clustering, writes four letters, homes the cursor and
overwrites the first two cells with a wide character.

```rust
let new = || TerminalScreen::with_engine(TerminalEngineKind::Native, 40, 120, 2000);
let mut server = new();
let mut client = new();
server.process_bytes("\x1b[?2027habcd\x1b[H⚡".as_bytes());
assert!(!server.replay_pending());
client.process_bytes(&server.export_replay_bytes());
for screen in [&mut server, &mut client] {
    screen.process_bytes("\u{fe0e}".as_bytes());
}
```

The text presentation selector makes the glyph one column wide. The server
recovers the displaced `b`, yielding `⚡︎bcd`. The client shows `⚡︎ cd`.
Feeding the entire stream in a single read gives the same final text as
the uninterrupted server. The replay contains the
painted glyph but omits the cell it displaced. A fix needs to carry the
provisional state through the checkpoint or reconstruct it on the receiver.
Check history, attributes, links and the first subsequent print as well.

At one row, four columns and zero history, use `abc⚡` after enabling
clustering. Reconnecting before U+FE0E loses `abc`. Even without a reconnect,
separate reads report one eviction while a single read reports zero.
Both uninterrupted runs end with the same text. Test the host's scrollback
lineage separately from the visible grid.

## Engine comparisons

The [repair run](native-replay-repairs.md) passed all four self-replay trials,
the historical split corpus, malformed and structured inputs, application
recordings and the long-session memory check. Those inputs did not cover
the checkpoint above. Alacritty and Ghostty also retain their separate
REP limitation after reconnect.

The [reference records](qualification-disagreements.tsv) still include 70
viewport and 55 consensus observations over 86 distinct seeds. They were
unchanged by the repairs. We fed both the original and the minimized input
to xterm.js headless 6.0.0 with its Unicode 11 addon, four rows and 20 history
rows. For this comparison only, treat a tab marker as a blank cell and clamp
a pending cursor advance to the last column. Preserve trailing spaces.

| Agreement with xterm.js on visible text and cursor | Original seeds |
|---|---:|
| All three engines | 41 |
| Native alone | 20 |
| Alacritty and Ghostty alone | 7 |
| None | 18 |

These counts exclude physical history, wraps, styles and replies. They
cannot resolve all 125 observations. In particular, seeds 25573 and 33803
differ in trailing padding. Inspect 9328, 12908, 22197, 43910 and 46854
for differences in character placement.

Seed 9328 shows why the final screen alone can mislead. The first difference
in the reduction occurs after filling the right margin and sending
`CSI K`. Native and Ghostty erase the final character. Alacritty and
xterm.js keep it. After further printing and scrolling, Ghostty agrees with
Alacritty. In a separate check at 2, 80 and 120 columns, fill the last cell
with `B`, send `CSI K`, then print `C`. Native and Ghostty put `C` in the
last cell. Alacritty and xterm.js leave `B` there and wrap `C` to the next
row. Keep this margin behavior under review.

A reduction can expose a different issue. For seed 71413, xterm.js agrees
with Native on the original stream and with both references on the reduction.

## Throughput and resize

Linux x86-64, Ryzen 7 9700X, Rust 1.96.1, release profile, CPU 5.
The previous Native binary comes from the [output pipeline run](output-pipeline.md)
at `c3dbbf6`. The three current engines use the same `TerminalScreen` executable
with Alacritty 0.26.0, Ghostty bindings 0.3.2 and terminal images enabled.
Rotate the four entries over eight rounds. Use a 120 × 40 viewport with
2,000 history rows for ingestion. Time feeding the bytes, excluding input
generation and text export. [All 544 trials](qualification-throughput.tsv)
include 14 ingestion cases, two CJK histories and a saturated history.

| Median MiB/s | Previous Native | Native | Alacritty | Ghostty |
|---|---:|---:|---:|---:|
| Plain, 64 B | 692 | 712 | 133 | 31 |
| Plain, 4 KiB | 1,650 | 1,692 | 171 | 585 |
| Mixed ANSI, 64 B | 234 | 231 | 88 | 24 |
| Mixed ANSI, 4 KiB | 449 | 449 | 131 | 128 |
| Neovim, 4 KiB | 479 | 450 | 167 | 165 |
| Synchronized frames, 4 KiB | 1,678 | 1,493 | 168 | 369 |
| Clustered emoji, 64 B | 124 | 122 | 76 | 9 |

Neovim throughput fell 6.1% and synchronized output fell 11.0% against
previous Native. The [standalone comparison](native-replay-repairs.md)
also found regressions on these inputs. Profile both before changing the
replay safeguards. The integrated comparison excludes standalone rio-vt.

| Median milliseconds, narrow / widen | Native | Alacritty | Ghostty |
|---|---:|---:|---:|
| Repeated CJK | 0.55 / 0.39 | 29.73 / 15.28 | 1.38 / 0.95 |
| Distinct CJK | 0.79 / 0.38 | 29.23 / 15.59 | 1.43 / 0.99 |
| Saturated truecolor | 3.83 / 1.15 | 87.24 / 38.49 | 9.47 / 3.40 |

Both CJK cases used 10,000 numbered rows with 50,000 history slots.
After going from 120 to 72 columns and back, the complete exported text
matched on every trial. After 350,000 truecolor lines, all engines kept
the expected 50,000 history rows and replayed the same text. Narrowing to
70 columns evicts more rows. Widening preserved a suffix on every trial,
with different retained lengths. The median PSS increase before export
was 17.49 MiB for Native, 18.55 for Alacritty and 53.92 for Ghostty.

## Input through a live Rozi client and server

Use the [Rozi qualification source](https://github.com/tui-lipan/rozi/commit/3c81192451634254fd9b7b5bea6b51b58f510f9d)
with protocol 52. The Linux release binary enabled both optional engines,
disabled LTO and used 16 codegen units. Each private session attached
through a 120 × 40 PTY with animations disabled. The child checked every
byte, then emitted a distinct Unicode echo. Measure a write through the
end of the client frame containing its echo. This excludes display delay.

Rotate the engine order for ten rounds. Discard 80 warm-up keys per mode.
Each trial measures 2,000 immediate writes, 2,000 writes with a 0.5 ms
pause after each response and 1,000 eight-key bursts. Compute nearest-rank
p99 per session. The last column counts trials exceeding 1.10 times the
faster reference in that round. See [individual trials](qualification-latency.tsv).

| Median session p99, µs | Native | Alacritty | Ghostty | Direct PTY | Relative misses |
|---|---:|---:|---:|---:|---:|
| Idle rapid | 104 | 101 | 108 | 9 | 2/10 |
| Idle paced | 143 | 144 | 157 | 22 | 0/10 |
| Idle burst | 177 | 168 | 177 | 9 | 3/10 |
| Loaded rapid | 905 | 668 | 901 | 26 | 9/10 |
| Loaded paced | 1,240 | 1,371 | 1,462 | 208 | 1/10 |
| Loaded burst | 1,199 | 1,465 | 1,226 | 44 | 4/10 |

All idle Native sessions met the absolute 1 ms goal. Under ten concurrent
single-codegen-unit rustc workers compiling lipan-vt, the median paired
rapid ratio reached 1.41. Restricting only the compiler workers to logical
CPUs 0–4 and 8–12 brought it to 0.98. The burst ratio then rose from
1.01 to 1.30. Rozi remained free to run on all CPUs. Workers ran throughout
the loaded trials. The raw PTY control also slowed down. These observations
show sensitivity to contention. Measure thread scheduling and per-stage
time before changing the engine or PTY batching.

## Platform and package checks

[Framework CI](https://github.com/tui-lipan/tui-lipan/actions/runs/49779205762)
passed all nine jobs, including the real macOS PTY and Windows ConPTY
checks for input, paste, resize, shell exit and reconnect.

[Rozi CI](https://github.com/tui-lipan/rozi/actions/runs/49779320842)
passed its Native session and restart integration suites on all three
platforms. Each Native library job failed the same writer assertion.
For each empty pane Native appends the 16-byte `DCS =1pLIPAN;0;0 ST`
record for REP and origin mode. The test now requires those exact bytes
on Native and still compares every shared fixture byte. The original
snapshot files and production code stayed unchanged. The two
[focused tests](https://github.com/tui-lipan/rozi/actions/runs/49781730801)
passed on all three hosts at `c4cdcee6`. Both tests passed locally with
each engine selected. These jobs exercise terminal behavior and process
recovery. They do not measure display latency.

Eleven of the fifteen original Rozi jobs passed, including the Linux release
build. The full workflow remains red. Cargo drops the qualification patch
when preparing the crate for publication. The released tui-lipan 0.55.0
lacks the `terminal-native` feature, so packaging cannot resolve it.

A separate offline build removed the workspace path from the framework's
`lipan-vt` dependency. With the published `=0.1.0`, `cargo check --lib
--features terminal-rust` failed on `write_continuation`,
`write_retained_alternate`, `write_saved_modes` and `write_keyboard_stack`.
A disposable local package of the candidate labeled `0.1.1` passed the
same check after extraction and substitution. This was a dry run. Choose
a compatible crate version, ship it first, update the exact pin and check
the framework against the registry before releasing it.
