# Scrolling through styled history and replaying Unicode at the margin

This experiment compares Native at `80f5737` with the [previous candidate](reattach-and-redraw.md)
at `72b364f`. Both versions use the same Rozi code at `30ab1c03`. Native remains
opt-in. There are no configuration or API changes.

The [next experiment](history-search-and-resize.md) measures search, selection,
resize and replay on this baseline.

For a changing synchronized redraw, ingesting a frame and taking a snapshot
together took 46% less time. Making 100 scroll jumps through a 50,000-line
styled history took 66% less time. On 100,000 changing log lines, ingestion improved just 2%.

## Redrawing a frame

Native can now build a snapshot directly from a row's text and style runs.
That avoids reconstructing every editable cell when scrolling. A long colored
ASCII run on a blank line can also stay in compact form while it is live.
A cell read expands the row on demand. An edit takes ownership of those cells.
The backing blank row can coexist with the expanded copy until an edit or erase,
at a cost of up to one additional visible grid. History stays compact.

Hyperlinks, combining marks, underlines, hidden text and glyphs requiring
individual placement still take the cell path. An incomplete escape or a
synchronized update still takes the full metadata path. A plain read starting
in the parser's Ground state can skip copying the title and directory. It
still tracks damage, cursor movement, replies, program status and evictions.

The first two cases time ingestion and snapshots together to include the
cost of reading deferred rows. They feed 16 MiB of changing frames.
The other three time ingestion alone. The Han rows each contain 37
independently generated ideographs. The log
changes its counter, color and task ID each line. The final case uses 4 MiB
of repeated plain output. Each row gives the median of eight alternating pairs.
The replay and final frame digests agreed between builds in each workload.

| Workload, ms ↓ | Previous Native | Native | Speedup |
|---|---:|---:|---:|
| Snapshot after every frame | 56.28 | 30.51 | 1.84× |
| Snapshot after eight frames | 33.47 | 20.61 | 1.62× |
| 100,000 random Han rows | 14.10 | 14.06 | 1.00× |
| 100,000 changing styled lines | 6.94 | 6.79 | 1.02× |
| 64-byte reads with title and directory set | 12.14 | 6.75 | 1.80× |

## Input throughput

We used the [same workload generators](native-replay-and-throughput.md#ingestion)
and feature sets on a Ryzen 7 9700X with Rust 1.96.1. Each case rotates five
engine configurations through five positions on CPU 6. The integrated engines run
through `TerminalScreen` at 120×40. The references use alacritty_terminal
0.26.0 and libghostty-vt 1.0.2. Standalone rio-vt 0.5.32 uses its own grid
and skips the framework observers. On the frame tests Ghostty retained no
scrollback where Native retained 2,000 rows.

Native led both integrated alternatives on 21 of 21 inputs. Including standalone
rio-vt, Native led 17. Each row counts once, regardless of how often real users
encounter it. The gain column compares the two Native builds.

| Input, MiB/s ↑ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| Plain, whole | 2,053 | 4,368 | 163 | 896 | 1,361 | 2.13× |
| Mixed ANSI, whole | 3,634 | 4,196 | 133 | 155 | 293 | 1.15× |
| Two styles, whole | 3,312 | 4,258 | 123 | 132 | 233 | 1.29× |
| Bare CSI, whole | 2,861 | 4,381 | 132 | 190 | 296 | 1.53× |
| Changing RGB pairs, whole | 230 | 230 | 181 | 169 | 319 | 1.00× |
| Latin, whole | 1,159 | 1,883 | 156 | 663 | 250 | 1.62× |
| Cyrillic, whole | 1,381 | 2,135 | 161 | 639 | 170 | 1.55× |
| Multilingual CJK, whole | 665 | 2,026 | 78 | 615 | 189 | 3.05× |
| Emoji status, whole | 2,656 | 4,433 | 134 | 339 | 149 | 1.67× |
| Synchronized frames, whole | 670 | 1,372 | 170 | 504 | 959 | 2.05× |
| Plain, 64 KiB | 1,966 | 1,836 | 163 | 853 | 1,376 | 0.93× |
| Mixed ANSI, 64 KiB | 1,438 | 1,438 | 131 | 151 | 292 | 1.00× |
| Emoji status, 64 KiB | 1,775 | 1,791 | 132 | 322 | 149 | 1.01× |
| Plain, 64 B | 456 | 590 | 131 | 29.94 | 1,091 | 1.29× |
| Mixed ANSI, 64 B | 175 | 171 | 93 | 23.29 | 263 | 0.98× |
| Synchronized frames, 4 KiB | 659 | 1,217 | 166 | 363 | 943 | 1.85× |
| Ordinary frames, 4 KiB | 656 | 1,153 | 167 | 363 | 948 | 1.76× |
| Numbered Japanese, 4 KiB | 408 | 528 | 113 | 373 | 189 | 1.29× |
| Continuous clusters, 4 KiB | 205 | 208 | 103 | 59 | 112 | 1.01× |
| Neovim, 4 KiB | 300 | 308 | 160 | 163 | 441 | 1.03× |
| btop, 4 KiB | 292 | 301 | 171 | 157 | 210 | 1.03× |

Identical whole records can benefit from row reuse. Native now limits the
number of identical copies it writes to what the history can actually hold.
Eviction counts and viewport offsets include every input row. For changing
timestamps and counters followed by the same Unicode message, it reuses
widths only after checking the suffix byte for byte and confirming a printable
ASCII prefix of equal length. An unrelated suffix requires fresh measurement.

Input lengths, retained row counts and exported text lengths agreed in all
105 Native pairs. Those counts cannot detect substitutions. In ten additional
pairs with 16 MiB of multilingual CJK, throughput rose 12% for 64-byte
reads, 70% at 4 KiB and 214% in a single read. Changing only the row number
still let Japanese text reuse its widths. The 100,000 unrelated Han rows
above took nearly the same time as before. No general 3× Unicode speedup
follows from the repeated case.

Three median regressions exceeded 5%. Repeated plain text at 64 KiB lost
6.6% throughput and cursor-only snapshots took 137 ns instead of 130 ns.
Both were slower in all five pairs. Widening a full history took 1.058 ms
instead of 1.002 ms and was slower in three pairs. Native still led the
three integrated engines on all three measures.

To locate the plain-text regression we swept 16 MiB of repeated lines across
eight read sizes, with nine rotations of three binaries. The intermediate
build predates both the repeated-line optimization and the variation
selector correction. All three builds retained the same number of rows
and text bytes.

| Plain text, MiB/s ↑ | Previous Native | Intermediate | Native |
|---|---:|---:|---:|
| 512 B | 742 | 778 | 708 |
| 4 KiB | 1,131 | 1,114 | 1,090 |
| 16 KiB | 1,747 | 1,723 | 1,589 |
| 64 KiB | 1,964 | 1,898 | 1,834 |
| 128 KiB | 1,998 | 1,918 | 1,879 |
| 256 KiB | 2,063 | 1,933 | 2,369 |
| 512 KiB | 2,071 | 1,963 | 3,165 |
| 1 MiB | 2,058 | 1,965 | 3,838 |

The crossover lies between 128 and 256 KiB, where a single read begins
to exceed the 2,000-row history. At 83 bytes per line it takes about
162 KiB to fill that history. Smaller batches still have to archive the
copies. The exact crossover depends on row length and history capacity.

## Snapshots and history

Here we time snapshot creation separately from writing the input. Rio updates
its own visible grid from damage and omits the framework text view. The
history test keeps 50,000 rows. Fixed and distinct rows refer to CJK resize
with spare capacity in the history buffer.

| Snapshot, ns ↓ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| Cursor only | 130 | 137 | 2,002 | 4,238 | 72 | 0.95× |
| Typing | 1,236 | 1,228 | 1,415 | 2,704 | 186 | 1.01× |
| Status row | 1,937 | 1,706 | 2,229 | 5,175 | 197 | 1.14× |
| Reverse index | 7,571 | 4,872 | 12,427 | 39,473 | 6,146 | 1.55× |
| Full repaint | 14,204 | 13,407 | 15,970 | 50,729 | 8,161 | 1.06× |

| History, ms unless noted ↓ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| PSS delta, MiB | 17.52 | 17.41 | 18.55 | 53.91 | 54.82 | 1.01× |
| 100 scroll jumps | 1.66 | 0.56 | 1.92 | 5.25 | — | 2.95× |
| Replay export | 7.90 | 8.08 | 45.44 | 87.98 | — | 0.98× |
| Import | 11.28 | 11.04 | 40.71 | 19.26 | — | 1.02× |
| Full 120 → 70 | 3.90 | 4.04 | 85.31 | 9.30 | 13.18 | 0.97× |
| Full 70 → 120 | 1.00 | 1.06 | 30.52 | 3.20 | 1.39 | 0.95× |
| Fixed 120 → 72 | 0.57 | 0.54 | 27.84 | 1.47 | 1.82 | 1.04× |
| Fixed 72 → 120 | 0.38 | 0.38 | 14.62 | 1.03 | 0.55 | 0.99× |
| Distinct 120 → 72 | 0.77 | 0.73 | 28.16 | 1.45 | 1.76 | 1.04× |
| Distinct 72 → 120 | 0.37 | 0.37 | 14.65 | 1.03 | 0.55 | 1.00× |

## Editing at the right margin

- A horizontal tab at a pending right margin preserves the pending wrap.
  A subsequent print commits it. Cursor movement or erase can still cancel it.
- At three columns, `中中 ESC [ 2 D ESC [ K` left a real trailing space in copied
  text after the wrapped glyph was erased. Native now retains the previous
  row's padding. Replaying a blank continuation creates the wrap with a
  temporary wide glyph, then erases it in place.
- An early version at `306f82b` disagreed on seven of 100,000 generated Unicode
  streams. At column zero an incoming narrow character can release the
  previous row's padding before a variation selector widens it. The whole-read
  path must apply that effect in the same order as two separate reads.
  The permanent test exercises every split in the reduced example.

We separated the two compatibility changes from the optimizations and applied
them to the previous implementation. This build (`9582007`) matched the final
build on **every digest** in four comparisons.

| Comparison | Seeds | What we compared |
|---|---:|---|
| Edits | 5,000 | Damage, mutation, history, replies and display after 30 operations |
| Scroll and resize | 10,000 | Six views per history, exported text, eviction counts, replies and replay bytes |
| Mixed Unicode | 100,000 | One byte at a time and whole reads, followed by input and three resizes |
| Agreement with both references | 100,000 | Text, cursor, history, wraps and replies on grids two to nine columns wide |

Compared with the previous build, one edit digest changed. Of 10,000 scroll
cases, 4,096 changed only the replay encoding and 26 also changed another
observation. Separating the fixes attributes these changes to compatibility
work. It cannot establish the expected behavior of each terminal.

We flagged a seed when Ghostty and Alacritty agreed on a check and Native
differed. The count fell from 1,451 to 1,419. Forty flags disappeared and
eight appeared. All eight first changed at a tab on a pending wrap. Five now
expose a stored tab where both references report a space. Three expose an
existing difference in whether deleting the top line saves it to history.
Their final viewport text and cursor agree. These differences remain visible
in the totals. Of the 1,419 flags, 28 still fall outside the classifications
for tabs, origin mode, line insertion or deletion and trailing padding.

One low-level case still requires care. Exporting replay bytes in the middle
of a synchronized update captures the committed screen. In the
[`HELLO` example](reattach-and-redraw.md#what-the-client-receives), replay
alone still misses the pending text. Rozi waits for a boundary or sends a
checkpoint. The live reconnect tests cover that path.

## Rozi input latency

| Median session p99, µs | Native | Alacritty | Ghostty | Native over 1.10× |
|---|---:|---:|---:|---:|
| Initial control, single | 115.3 | 112.0 | 126.3 | 3/10 |
| Initial control, eight keys | 125.5 | 129.9 | 129.9 | 3/10 |
| Idle, single | 111.1 | 110.5 | 118.8 | 2/10 |
| Idle, eight keys | 119.8 | 120.1 | 139.8 | 3/10 |
| Compiling, single | 736.8 | 853.1 | 762.7 | 5/10 |
| Compiling, eight keys | 735.1 | 862.2 | 813.5 | 5/10 |
| Pinned, single | 233.8 | 235.8 | 255.8 | 2/10 |
| Pinned, eight keys | 312.9 | 315.7 | 318.6 | 2/10 |

These are medians of ten session p99 values per engine and condition, from
the key write through the end of the client frame. Each session measures
2,000 paced inputs and 1,000 eight-key bursts after warm-up. The last column
counts rounds where Native took over 110% of the faster reference's p99.
The initial control was intended to overlap a build.
The build ended before sampling began, leaving zero active compiler samples
out of 338. We kept it separate from the idle trial. Both compilation tests
use eight Rust compiler workers on logical CPUs 0–7. The unpinned test saw
compiler activity in 403 of 407 quarter-second samples. The pinned test
confines Rozi, the driver and echo child to 10–13 on the same physical cores
as four workers.

All Native idle session p99s stayed below 161 µs. During compilation, with
unrestricted CPU placement, the median paired ratios to the faster
reference were 1.082 for single keys and 1.064 for bursts. Their 95%
bootstrap intervals across ten pairs were 0.87–1.26 and 0.75–1.20.
Five of ten pairs missed the 1.10 limit for each workload. Pinning the
application reduced both counts to two. The pinned run still had one
Native session with burst p99 of 2.29 ms.

The direct PTY control also varied. Median session p99 for single keys was
21 µs idle, 166 µs under compilation and 41 µs when pinned. Placement
matters even without an emulator. These measurements do not identify
the cause of individual spikes. We left scheduling and the thresholds
unchanged. Native remains opt-in because the paired latency criterion
has yet to pass consistently.

## Validation and release decision

The framework workspace passed 5,882 tests with 29 ignored. The Native and
Ghostty overrides each passed 5,021 library tests with five ignored. Default
build and tests, formatting, strict Clippy and rustdoc passed. We also checked
`terminal`, `terminal-rust` without defaults, Windows GNU, macOS Arm, NetBSD
and WebAssembly.

For each of two builds, with and without images and serialization, we checked
one million malformed streams, 50,000 structured Unicode streams, 8,502,396
edit cuts, 50,907 recording cuts and all 36,330 historical splits of 1,033
traces. All 27 recordings passed on each integrated engine. An additional
100,000 structured streams agreed across read sizes. Whole and single-byte
reads agreed on all 100,000 mixed Unicode streams. The 3,944 clustered emoji
width results stayed unchanged. Across 100,000 editing sequences, Native
agreed with its restored session immediately, after printing, after widening,
and after restoring the cursor and printing.

The Linux Rozi release build used both optional engines, 16 codegen units and
no LTO. All three engines passed the reconnect probes. We checked delayed
synchronized output, OSC, DEC character sets and a local stand-in for the
remote connection. Across 36 Latin floods and nine split-write cases, each
with 50,000 rows, the original text, server and client agreed. After a million
truecolor lines Native retained rows 949,966 through 999,999 at both ends.
Combined PSS rose from 69.14 to 69.60 MiB over the last six rollovers (+0.66%).

Vim, Neovim, less and less inside tmux accepted input and the shell reattached
on each engine. In both less cases the last marker moved out of view after
shrinking the PTY and returned on `G` on all engines. The driver now waits for
a shell marker after each program exits and for a populated pane list before
desktop capture. Fixed delays had allowed the drivers to race startup and
exit. In headless Sway and Kitty on Linux, two Native reconnects each changed
zero pixels at 960×600 with DEC drawing, Unicode and an image present. Typing
between reconnects changed 200 pixels. We did not test desktop pixels on
macOS or Windows.

All nine [framework jobs](https://github.com/tui-lipan/tui-lipan/actions/runs/49631314295)
passed on `80f5737`, including PTY, client reconnect and image replay on
macOS and Windows. [Rozi CI](https://github.com/tui-lipan/rozi/actions/runs/49631420762)
used `e075288d`, which pins the framework at the same commit and selects
Native in dedicated session tests. These totals include shared tests.

| Native session job | Passed | Ignored |
|---|---:|---:|
| [Linux](https://github.com/tui-lipan/rozi/actions/runs/49631420762/job/152853258202) | 3,850 | 5 |
| [macOS](https://github.com/tui-lipan/rozi/actions/runs/49631420762/job/152870723271) | 3,825 | 5 |
| [Windows](https://github.com/tui-lipan/rozi/actions/runs/49631420762/job/152853258212) | 3,211 | 4 |

GitHub cancelled the first request for a Native macOS worker before it ran
any steps. We requested only that missing job. The separate localhost SSH
job exercised the regular engine configuration.

The [Rozi package job](https://github.com/tui-lipan/rozi/actions/runs/49631420762/job/152853258278)
failed before it could check the package size. Cargo drops the Git patch
when preparing the crate and published tui-lipan 0.55.0 lacks
`terminal-native`. A framework release must supply the feature. Rozi then
needs to update its manifests and both lockfiles and remove the temporary pin.

The [raw measurements](scrolling-and-unicode-replay.tsv) use B for previous
Native, N for Native, A for Alacritty, G for Ghostty, R for standalone rio-vt
and D for the direct PTY control. The code I marks the intermediate `306f82b` in the
plain-text diagnostic only. The [release criteria](../../native-terminal-readiness.md)
apply to the full candidate.
