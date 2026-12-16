# Fragmented reads and output recording

This follow-up (vt-boost) compares the [earlier standalone candidate](standalone-ingestion.md)
at `c1ade65` with `a16ceb1`. Both are local revisions. Native remains opt-in.
The measurements separate three kinds of work.

- **Standalone** feeds bytes to lipan-vt or rio-vt 0.5.32 with a listener that discards replies.
- **Framework** feeds bytes through a tui-lipan screen. The recording test also enables
  image storage, program status and drag and drop, then takes output transactions after each read.
- **Rozi** sends a key through an attached client to a producer and waits for its final
  marker in the client PTY. This includes server and client work up to terminal output.

Native led Rio on all 56 fixed-size medians and on nine of twelve
variable-size medians. **The clearest user-visible improvement was in
color-heavy output.** A Rozi client received the last marker of the random
RGB stream in 19.48 ms, down from 44.99 ms. Changing log lines improved
from 8.24 to 7.51 ms.

## Small reads

| Standalone feed, MiB/s | Previous | Native | Rio | Native wins vs Rio |
|---|---:|---:|---:|---:|
| Mixed ANSI, 8 B | 119 | 262 | 251 | 11/14 |
| Mixed ANSI, 16 B | 162 | 310 | 256 | 14/14 |
| Neovim, 16 B | 334 | 401 | 366 | 14/14 |
| Plain, 192 B | 549 | 1,516 | 1,163 | 14/14 |
| Plain, 256 B | 1,137 | 1,532 | 1,215 | 14/14 |
| Plain, 512 B | 1,336 | 1,313 | 1,287 | 9/14 |
| Changing logs, 4 KiB | 2,046 | 2,084 | 1,334 | 30/30 |
| Random RGB pairs, 4 KiB | 584 | 587 | 280 | 30/30 |
| Neovim once, 4 KiB | 314 | 330 | 305 | 29/30 |

On fixed reads Native won 836 of 848 pairs against Rio. It improved on
its own previous median in 48 of 56 cases. The largest relative loss
was numbered Japanese text in 4 KiB reads, down 2% from 650 to 636 MiB/s.
The plain 16-byte lead over Rio was just 1%. Integrated Native led both
Alacritty and Ghostty in all 294 pairs per engine on the 21 common cases.
It improved on the previous adapter in 20 of 21 medians. Plain 64-byte
reads fell from 612 to 608 MiB/s.

### Resume a split control without parsing the prefix again

`9787abd` and `d5aaf79` keep short runs in the parser when the previous control
finished in the ground state. `a16ceb1` resumes numeric color parameters at the
first new byte. Private markers and intermediate bytes still require ordinary control
dispatch. While synchronized output is buffered, a short read without the final
byte of the closing sequence cannot end the frame. The size limit still applies.

### Handle line endings in short ASCII reads

`1e59abf` scans a read shorter than 512 bytes before changing the grid. It saves
the lengths of runs separated by up to 16 carriage returns or line feeds. Other
controls, longer runs of line endings and non-ASCII input take the regular parser.
The tests split lines at every chunk size and check pending wrap and newline mode.

### Change the chunk size on every read

After freezing the code we drew each length uniformly from 1–31 or
1–8,191 bytes. Each round uses identical precomputed boundaries for the
three engines. The [variable-size trials](variable-reads.tsv) rotate
build order across twelve seeds per case. Native won 112 of 144 pairs.
Keep these tests alongside fixed reads. Small changes in read length
can change the ranking.

| Stream, MiB/s | Native 1–31 | Rio 1–31 | Native 1–8,191 | Rio 1–8,191 |
|---|---:|---:|---:|---:|
| Neovim | 321 | 294 | 535 | 452 |
| btop | 251 | 165 | 333 | 213 |
| Mixed ANSI | 209 | 226 | 485 | 296 |
| Plain | 333 | 416 | 2,755 | 1,325 |
| Numbered Japanese | 125 | 120 | 665 | 188 |
| Continuous grapheme clusters | 60 | 82 | 202 | 111 |

The tiny variable reads improved over the previous Native on all six
medians. For larger variable reads, Japanese text fell from 704 to
665 MiB/s and btop fell from 336 to 333 MiB/s.

## Repeated rows and linking

### A whole-slice comparison got slower in the multi-engine binary

The slice comparison in `274a3ce` looked good in isolation. On the first integrated
candidate (`ceba101`), repeated 64 KiB plain reads improved from 8,660 to
14,653 MiB/s standalone but dropped from 8,518 to 3,614 MiB/s in the framework.
The standalone executable imported `bcmp`. Disassembly showed a local, byte-at-a-time
implementation in the executable that also linked Ghostty. The comparison ran
on Native in both cases.

`2c3d011` compares 128-byte blocks and pinpoints the first mismatch in the remaining
suffix. We kept the block comparison. Recheck both executables before changing
it, particularly if the linked libraries or compiler change.

In the final 14 rotations the same 64 KiB workload improved from 8,753
to 13,179 MiB/s standalone and from 8,601 to 9,830 MiB/s through the
framework. This comparison uses repeated identical rows.

## Output recording

### Skip scans only when the protocol state allows it

`7cb36a1` reuses a searcher for synchronized updates and skips the search on
plain reads outside an open frame. `4d12ad3` and `ceba101` check adjacent
escape bytes together. Color, character set and keypad changes can bypass
the program status and drag-and-drop scans when both observers are clear of
string controls. An incomplete escape, a reset or a possible query still
needs the full scan. This distinction matters for Neovim, which frequently
selects a character set between color changes.

All twelve recording cases improved in all ten pairs per case. We kept
the scan changes. Check the observer state tests before extending the list
of commands that can bypass the scan.

| Recording, MiB/s | Previous | Native | Ratio |
|---|---:|---:|---:|
| Plain, 256 B | 445 | 737 | 1.66× |
| Repeated plain, 64 KiB | 2,318 | 5,145 | 2.22× |
| Changing logs, 4 KiB | 1,056 | 1,415 | 1.34× |
| Mixed ANSI, 4 KiB | 223 | 349 | 1.57× |
| Neovim, 4 KiB | 231 | 294 | 1.27× |
| Synchronized frames, 4 KiB | 582 | 1,032 | 1.77× |
| Random RGB pairs, 4 KiB | 195 | 451 | 2.32× |

## Snapshots and damage

### Reuse spans after reverse scrolling

`d2f94a2` reuses span storage when a snapshot is released. It also checks
whether text displaced from one row can be reused on the next. Decorations
are computed again. A test moves a styled row and changes the styles without
changing the text.

Reverse-scroll snapshots fell from 5.57 to 4.25 µs and full redraw snapshots
from 13.70 to 10.66 µs. Both improved in all 14 pairs. Each trial timed
2,000 snapshots after 100 warmups and excluded input processing. In the
separate 50,000-row history test, process PSS grew by 17.36 MiB versus
17.37 MiB previously. Narrowing took 3.82 ms versus 3.73 ms and widening
1.11 ms versus 1.08 ms. See `vt-boost-results/bench/candidate-raw.tsv`.

### Reject a second inline damage row

A separate prototype kept two dirty rows inline. In a focused test it improved
cursor updates from 91 to 104 MiB/s but reduced plain 64-byte throughput from
587 to 532 MiB/s. We dropped it. Revisit if profiles of the target host show
that tracking two rows dominates. The external archive includes the patch
and `server/damage.results`.

## Live sessions

The Linux comparison uses two builds of the same Rozi 0.3.1 integration
checkout with Native selected, a 120 × 40 PTY and 50,000 rows of scrollback.
We alternated build order across six rounds. Each fresh session warmed up
once per input, followed by two timed passes in rotating order.

| Trigger to final marker, ms | Previous | Native | Faster pairs |
|---|---:|---:|---:|
| 60,000 changing log lines | 8.24 | 7.51 | 10/12 |
| 12,000 rows with per-character colors | 41.63 | 30.07 | 12/12 |
| 1,100 synchronized updates | 12.89 | 9.69 | 12/12 |
| 24 frames with independent RGB pairs | 44.99 | 19.48 | 12/12 |

The same random RGB input improved by less than 1% in standalone parsing.
Recording and host processing account for much of the opportunity here.
See `vt-boost-results/rozi/perf.py` and `rozi/live-perf.tsv` in the archive.

## Correctness

- The workspace passed 5,898 tests with 29 ignored. Both bare and image-enabled
  release checks passed 36,330 historical splits, one million malformed
  streams, 50,000 structured Unicode streams, 8,502,396 edit cuts and
  50,907 recording cuts each. Against published lipan-vt 0.1.0, 20,000
  generated streams matched on 120,000 reply batches and 53,377 state checks.
- Tests for split colors and synchronized updates check private controls,
  reflow, response order and when text becomes visible.
- In the recording harness, 20,586 original and 60,152 additional cases matched
  the earlier revision. The additional cases cover every pair of cuts in nine
  traces with all four combinations of status and drag-and-drop observers.
  The hashes cover replies, mutations, observer output, transaction bytes and
  classes, exported text and replay.
- All 45 flood comparisons across Native, Alacritty and Ghostty matched the
  expected 50,000 lines on client and server. Nine of those split a Unicode
  scalar during the flood. Both ends retained the expected tail after one
  million lines on Native.
- Vim and Neovim kept the last-line marker visible across resize. In less
  and less inside tmux it became visible again after pressing `G` on all
  three engines. With Native in Kitty on headless Sway, the two reconnects
  each changed zero pixels. Typing between reconnects changed 200 pixels.

## Measurement pitfalls

- Linux, Ryzen 7 9700X, Rust 1.96.1, release builds. The engine benchmarks ran
  on logical CPU 6 in fresh processes with 120 × 40 cells and 2,000 history
  rows. The [input definitions](native-replay-and-throughput.md#ingestion)
  explain the synthetic streams. A chunk size of 9999999 delivers the input
  in one call. Repeated data can skip much of the grid work.
- The [feed trials](fragmented-reads-and-recording.tsv) use MiB/s and rotate
  seven builds for the 21 original cases, three for 31 more chunk and input
  combinations, all for 14 rounds. Four further cases rotate three builds 30
  times. Dashes mark unmeasured adapters. Equal input sizes do not establish
  semantic parity across engines. For example, the single Neovim recording
  ends with 39 exported newline bytes on Native and zero bytes on Rio.
- The [recording trials](recording-trials.tsv) rotate five configurations
  ten times. The recording flag also controls the protocol observers.
  Each recorded stream reconstructs the original bytes. We compared transaction
  counts, classes and boundaries as well as replay and text hashes.
- A repeated marker in an early flood test did not reliably signal completion.
  A redraw can also split a marker across multiple writes. The final flood
  check waits for a distinct marker in the captured pane before reading
  client and server history. The separate timing test uses a different
  repeated character for each batch.
- Rozi timings end at the client PTY. Desktop presentation latency, loaded
  typing, Windows and macOS remain unmeasured in this round. The Rozi build
  uses the integration checkout, so these results do not qualify a release.
- The external archive `vt-boost-results/lipan-vt-a16ceb1-reproduce.tar.gz`
  includes standalone sources, generators, recordings and lockfiles. Run
  `CPU=6 ./run.sh` from the extracted `reproduce/` directory on an available
  Linux core. The portable runner combines the file and synthetic inputs
  in one executable per engine. The original measurements built separate
  file readers. Code layout can shift close results. For variable reads run
  `CPU=6 python3 vary.py` separately from the same directory.
