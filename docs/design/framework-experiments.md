# Framework experiments after the renderer

The native renderer prompted a question about the next dependency to replace. Two early probes
changed how we chose candidates. Keybindings already disagreed across hosts. A fast SIXEL
prototype worked well on icons but still needed the old encoder when it encountered a 257th
color. Discovering that color late could slow down the entire encode.

This log covers framework work around #575–#605. The [terminal experiments](../terminal/README.md)
follow the separate decision to own the emulator inside a pane.

## Keybindings and terminal input

The original probe started from the user's spelling. On the web path, `Ctrl-Shift-Tab` lost Ctrl
and `Ctrl-minus` could expand to an event that failed to match its own binding. A test starting
from a native canonical string could miss both errors.

[#575](https://github.com/tui-lipan/tui-lipan/pull/575) replaced Crokey with a shared step built
from `KeyCode` and `KeyMods`. Recording, matching, replay and source round trips covered 9,728
key and modifier combinations on each of Linux and WebAssembly under Node. Live browser event
delivery was outside that probe. The Linux default graph fell from 112 to 106 packages.

Three layers changed independently. This matters when reproducing a key bug.

| Layer | What to check | Evidence |
|---|---|---|
| Binding | Parse the original spelling, expand it, then match the resulting event on both hosts. | [#575](https://github.com/tui-lipan/tui-lipan/pull/575) |
| Unix input | Split bytes inside UTF-8, escape sequences and paste. Check that real keys survive cursor queries and pasted replies stay text. | [#580](https://github.com/tui-lipan/tui-lipan/pull/580) removed Termina and nine Linux packages in total. |
| Host terminal | Compare output bytes, raw mode, suspend and resume. Windows still needs console mode and input record handling. | [#583](https://github.com/tui-lipan/tui-lipan/pull/583) kept Crossterm on Windows. Indexed output was 3.72–3.93× faster in the buffer benchmark. Plain output slowed slightly. |

## Where a partial replacement fell short

The first SIXEL experiment sampled colors, encoded limited palettes directly and fell back to
`icy_sixel` on overflow. A standalone Ryzen 7 9700X probe alternated 30 measured pairs per input.

| Synthetic input | Original | Prototype with fallback |
|---|---:|---:|
| 640 × 360, 16-color tiles | 5.07 ms | 0.46 ms |
| Gradient | 6.11 ms | 6.12 ms |
| Extra colors four rows from the end | 4.89 ms | 5.75 ms |

Late overflow paid for both attempts. The original measurements are in the external audit at
`898f00d`, `dependency-audit/sixel/sampled.txt`. They cover encoding alone.

[#579](https://github.com/tui-lipan/tui-lipan/pull/579) added adaptive quantization and ordered
dithering for richer inputs. That removed 21 packages from the Linux image build. In its own
256-color case, encoding fell from 6.92 to 0.71 ms and output from 101,567 to 35,590 bytes.
Foot captures of all eight fixtures agreed with the reference decoder to within one 8-bit channel
value. A separate gray-background check preserved all 76,800 transparent pixels.

## What the smaller dependency graph cost

The [combined audit in #585](https://github.com/tui-lipan/tui-lipan/pull/585) counted distinct
package versions reached by normal and build edges, including the root and excluding dev edges.
These are combined checkouts. Adding each PR's savings double-counts shared dependencies.

| Build | After #575–580 | After #581–586 |
|---|---:|---:|
| Linux without defaults | 66 | 38 |
| Linux default | 91 | 62 |
| Linux with images | 113 | 84 |
| Linux with terminal | 113 | 84 |
| Linux all features | 248 | 227 |
| Windows GNU default | 72 | 56 |
| macOS ARM default | 69 | 45 |
| WebAssembly web only | 52 | 49 |

For a local comparison, use the same lock resolution, target and features in both trees.
Inspect `cargo tree -e normal,build --prefix none --format '{p}'`, remove repeated-node markers
and count unique entries. The initial exploratory audit excluded the root. Package counts alone
say little about build time or binary size.

| Decision | Evidence and tradeoff |
|---|---|
| Narrow features first | [#576](https://github.com/tui-lipan/tui-lipan/pull/576) used the matcher directly and retained Syntect's bundled grammars and plist themes. [#585](https://github.com/tui-lipan/tui-lipan/pull/585) isolated formatter, platform and serialization dependencies. [#587](https://github.com/tui-lipan/tui-lipan/pull/587) removed ordinary macro manifest lookup and fixed downstream re-exports. |
| Compute word differences on demand | [#577](https://github.com/tui-lipan/tui-lipan/pull/577) cut preparation of 512 pairs from 967 to 239 µs. Including first render, 6.47 ms became 6.15 ms. The bounded search can produce longer edit scripts on divergent files. |
| Share bounded undo history | [#578](https://github.com/tui-lipan/tui-lipan/pull/578) cut undo/redo from 67 to 22 ns per step. A 100,000-action replay matched text, cursor, selection and undo/redo availability. |
| Own small, well-defined operations | [#581](https://github.com/tui-lipan/tui-lipan/pull/581) delegates approved URL schemes to platform handlers. [#584](https://github.com/tui-lipan/tui-lipan/pull/584) writes local timestamps directly into DevTools rows. |
| Keep FileTree traversal enabled | [#582](https://github.com/tui-lipan/tui-lipan/pull/582) shared directory scans and matched Git across 169 rule sets × 748 paths. Git index state and configuration includes remain outside the filesystem search. |
| Limit clipboard ownership to supported Wayland protocols | [#586](https://github.com/tui-lipan/tui-lipan/pull/586) cut mixed-content text reads from 472 to 143 µs. Plain text was flat at 142 vs 143 µs. X11 fallback, macOS and Windows kept their platform libraries. |

## When repeated work mattered more

### Preserve existing highlighting

A prototype Rust lexer disagreed with Syntect on 1.16–6.87% of covered non-whitespace bytes on
four held-out files, even with just six coarse categories. [#590](https://github.com/tui-lipan/tui-lipan/pull/590)
kept the grammars and cached spans and parser checkpoints per editor. Across three runs of
15 middle edits, median thread CPU fell from 50.11 to 1.93 ms for Rust and 128.15 to 1.44 ms
for Markdown. Initial Rust load stayed around 43 ms. An edit that changes the rest of the
document can still require parsing to the end. All 384 frame and span comparisons matched.

[#599](https://github.com/tui-lipan/tui-lipan/pull/599) protected editing and wrapping by
comparing allocated bytes per dispatch. Deliberately reversing the improvements raised the
medians by 6.43× and 50.26×. In a separate streaming chat case, [#601](https://github.com/tui-lipan/tui-lipan/pull/601)
shared formatting between layout and display and used weak references to avoid retaining old
replies. Peak RSS for 32 messages and an 82 KiB reply fell from 157,108 to 20,228 KiB.

### Keep the image codecs

Direct codec trials gave inconsistent gains and faster PNG filters could increase file size.
[#589](https://github.com/tui-lipan/tui-lipan/pull/589) reused pixel ranges during scaling,
avoided cell copies and shared the system font catalog. A warm PNG snapshot with a 1920 × 1088
WebP overlay fell from 52.22 to 17.33 ms across five alternating runs. All 207 comparison PNGs
were byte-identical. Newly installed fonts may require a restart.

### Separate browser dispatch from presentation

[#605](https://github.com/tui-lipan/tui-lipan/pull/605) reused the frame prepared by the event
handler. In three paired Chromium runs, immediate edit dispatch to ANSI fell from 0.795 to
0.635 ms. All 421 displayed states per trial matched.

The larger Rozi WebSocket test measured a different interval. Parsing finished within 1.77 ms,
then the animation callback took another 13.76 ms to arrive. Staggering input relative to
refresh moved the median keydown-to-render time from 16.62 to 6.11 ms. Record the input phase
and the presentation callback when comparing future browser results.
