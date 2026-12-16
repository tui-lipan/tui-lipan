# Standalone terminal ingestion against rio-vt

The unreleased `lipan-vt` at `aa30926` led rio-vt 0.5.32 on all 36 median
feed rates measured here. The published [lipan-vt 0.1.0](https://crates.io/crates/lipan-vt/0.1.0)
led on 18 of the [original 21 cases](native-replay-and-throughput.md#ingestion).
The three losses were plain text in small reads, a Neovim recording and a
stream that changed foreground and background colors on every cell.

| Standalone feed throughput in MiB/s | Published | Candidate | rio-vt | Candidate vs rio-vt |
|---|---:|---:|---:|---:|
| Plain text, 64 B | 906 | 1,281 | 1,079 | 1.19× |
| Neovim repeated 128 times, 4 KiB | 331 | 531 | 442 | 1.20× |
| Changing RGB pairs, whole | 226 | 798 | 318 | 2.51× |
| Mixed ANSI, 64 B | 306 | 315 | 263 | 1.20× |
| Numbered Japanese, 4 KiB | 627 | 649 | 188 | 3.46× |
| Continuous clusters, 4 KiB | 202 | 197 | 110 | 1.78× |

The [per-trial results](standalone-ingestion.tsv) include 14 rotations per
case. Native won all 294 pairs against Rio on the original suite. With 11
additional read sizes and input combinations it won 153 of 154 pairs.
Rio won one Neovim trial in 127-byte chunks.

## What happens when the data changes?

The original suite repeats several inputs. To test how much that matters,
we generated 60,000 log rows with changing IDs, paths and timings, then
24 frames with independent foreground and background colors for every cell.
We also fed the Neovim recording once per fresh process. The first candidate
(`86d08b2`) lost three of these four cases to Rio. After optimizing distinct
lines and the first synchronized update, Native won 121 of 128 pairs.

| Standalone MiB/s | Published | First candidate | Final candidate | rio-vt | Final wins |
|---|---:|---:|---:|---:|---:|
| Changing logs, 64 B | 790 | 987 | 1,154 | 1,072 | 32/32 |
| Changing logs, 4 KiB | 985 | 1,285 | 1,730 | 1,330 | 32/32 |
| Random RGB pairs, 4 KiB | 215 | 596 | 582 | 281 | 32/32 |
| Neovim once, 4 KiB | 157 | 206 | 314 | 306 | 25/32 |

The single recording is close. Rio won seven trials and the median gap
was only 2.6%. A different host or compiler could change the order.

## Through the framework

Standalone measures `lipan_vt::Terminal::feed` or Rio's `Processor::advance`
with a void listener. The adapter columns measure `TerminalScreen::process_bytes`
with `terminal-native`, `terminal-ghostty` and `terminal-images`. Those calls
also track damage, program state, replies and graphics. The framework baseline
was `4363895`, which extracted the parser, grids, compact history and replay
implementation into `crates/lipan-vt`.

| Integrated feed throughput in MiB/s | Native before | Native after | Alacritty | Ghostty |
|---|---:|---:|---:|---:|
| Plain text, 64 B | 529 | 595 | 139 | 31 |
| Neovim repeated 128 times, 4 KiB | 299 | 487 | 169 | 160 |
| Changing RGB pairs, whole | 215 | 752 | 185 | 165 |
| Mixed ANSI, 64 B | 183 | 182 | 90 | 24 |

Integrated Native led the other two adapters on all 21 medians. It trailed
standalone Rio for both 64-byte cases. Feed timings exclude input generation,
PTY transport and drawing. See the [release criteria](../../native-terminal-readiness.md)
for the separate default-engine decision. Native remains opt-in.

## Changes retained

### Short reads and scrolling ASCII

`900eda0` checks a short read for printable text and at most one CRLF before
touching the grid. A partial control or character takes the normal parser path.
`848a197` keeps ASCII in its compact representation until a reader or edit
needs the cells. Cursor damage can check for a wide spacer without decoding
the row. A regression test covers a narrow Unicode suffix followed by reflow,
with and without an intervening read.

`38885d2` validates ASCII batches of up to 8 KiB once per read. `aa30926`
counts differences in 32-byte blocks to reject unrelated rows before
locating individual edits. A full history ring can reuse the oldest slot
in place. The reflow test checks that eviction still tracks the widest row.

### Editor redraws

`ec37e8f` reuses alternate-screen storage, resets saved state on entry and
dispatches complete short controls through existing handlers. Two independent
profiles identified redundant reference-count updates when the editor erases
a line with its existing background. The same shared blank handling now
covers shifts and selective erases. `58a3283` recognizes synchronized updates
that start while probing a prefix, initializes the style cache directly on
the heap and treats freshly allocated live rows as empty.

### Frequent color changes

`037a543` keeps the small shared style palette and reuses an evicted allocation
only when uniquely owned. `86d08b2` combines consecutive complete RGB settings
before inserting the resulting style. Compound attributes, incomplete sequences
and hyperlinks retain their usual handling. The changing RGB case improved
3.53× over the published crate. A separate prototype stored both colors inline.
It reached about 1,045 MiB/s on this case in a different run, but increased
cells and style runs from 16 to 24 bytes and lost about 11% on some emoji cases.

### Styled history export

`707600d` encodes decimal color components directly. A test checks every
value from 0 through 255. In the 50,000-row framework history workload,
export fell from 6.71 to 4.83 ms, reimport from 11.26 to 10.20 ms and
widening took 1.10 ms on both builds. Retained process PSS grew by
17.36 MiB on both builds after 350,000 lines. All replay outputs were
6,556,306 bytes and restored the expected text.

## Regressions and limits

- Standalone continuous clusters in 4 KiB reads fell from 202 to 197 MiB/s.
  Integrated whole-buffer Latin, Cyrillic and East Asian text lost 4–6%.
  The largest drop was Latin at 1,891 to 1,782 MiB/s.
- In the framework, a snapshot after reverse scrolling went from 4.92 to
  5.57 µs. A hundred history scrolls and snapshots took 0.64 ms versus
  0.60 ms. Full redraw snapshots took about 13.7 µs on both builds.
- These runs cover Linux on one machine. They do not measure display latency,
  loaded typing, reconnects in Rozi or behavior on Windows and macOS.

## Reproduction and correctness

- Ryzen 7 9700X, Rust 1.96.1, release builds pinned to logical CPU 6.
  Each fresh process constructed a 120 × 40 grid with 2,000 history rows
  before timing. The seven builds rotated order. Extra chunk sizes used
  just the three standalone builds. The four additional tests rotated four
  standalone builds 32 times with Python random seed 236. The TSV omits
  the intermediate build and uses a dash for unmeasured adapters.
- The [input definitions](native-replay-and-throughput.md#ingestion) use the
  [Rio generators](https://github.com/raphamorim/rio/tree/2956580a62e1b3fd68b276cb6b35488bdfe41586/rio-vt/benches)
  and repository recordings. Chunk size 9999999 delivers the whole buffer.
  The highest numbers reflect repeated records that can be batched.
- All Native builds agreed on input size, history count and exported text
  length. The two engines export different text for some inputs. For example,
  the blank screen after Neovim exports 39 newline bytes on Native and zero
  bytes on Rio. The comparison measures equal input work in bytes and does
  not establish equivalent terminal behavior. Separate comparisons against
  the published Native crate covered 20,000 generated streams, 120,000 reply
  batches and 53,377 state checks including styles, cursor, damage and wraps.
- Both bare and image-enabled builds passed all 36,330 splits of the 1,033
  historical traces. Each also passed a million malformed streams, 50,000
  structured Unicode streams, 8,502,396 edit cuts and 50,907 recording cuts.
  The all-feature workspace suite passed 5,895 tests with 29 ignored.
- The external archive `vt-rio-results/standalone-rio-comparison.tar.gz`
  contains the standalone sources, generators, recordings and lockfiles.
  Extract it and run `CPU=6 ./run.sh` in `reproduce/` on an available core.
  It rotates three executables and omits the framework and intermediate build.
