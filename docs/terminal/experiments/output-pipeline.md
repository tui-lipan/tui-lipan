# Rozi output and terminal row edits

Why did [faster Bash playback](character-shifts.md) leave an attached client
waiting? The standalone probe started with a blank row. The Rozi probe started
most timed passes on a row containing the previous pass's Unicode marker.
A resize or a Unicode prompt could have the same effect. Even after Bash
replaced the old text, Native kept moving full cells for the rest of the line.

On the two affected recordings, time to the attached client's final marker fell
from **15.03 to 5.29 ms** and **15.42 to 5.66 ms**. Both improved in all 12
paired passes. Fresh ASCII rows and ordinary typing changed little.

The comparison uses local branch `vt-boost/main` at `3e6acb6` and `c3dbbf6`.
Both builds use the same Rozi 0.3.1 integration checkout with compatibility
changes, protocol 52 and Native selected on the client and server. Native
remains opt-in.

## Finding the missing speedup

### Vary the previous contents of the row

- **Idea** — profile both processes, then feed the same bytes to the standalone
  emulator after different prompts, a viewport resize or an explicit line erase.
- **Where** — external `vt-boost-pipeline/rozi/profile.py` and `prefix.rs`.
  The baseline xterm profile attributed 32.5% of sampled user cycles to ASCII
  printing, 9.2% to erasing and 8.6% to slice rotation. The profile used longer
  replays than the timed comparison.
- **Result** — on the old engine, adding a full line erase before the longer
  xterm replay cut its median from 53.04 to 25.72 ms. The same effect was
  reproducible without IPC or a renderer. The original timing marker made a
  real slowdown visible, but overstated its relevance to a fresh prompt.
- **Verdict** — keep both the uninterrupted workload and independent controls.
  Capturing the current state after timing avoids charging verification to
  the client.
- **Evidence** — [standalone starting states](output-pipeline-prefix.tsv),
  14 pairs per case. Each recording repeats to just under 4 MB, in 4 KiB reads.
  Preparation and final output checks are outside the timer.

| Standalone feed | Initial state | Previous (ms) | Final (ms) | Speedup |
|---|---|---:|---:|---:|
| xterm, 120 columns | Blank | 1.96 | 1.99 | 0.98× |
| xterm | Previous Unicode marker | 6.41 | 1.97 | 3.26× |
| xterm | Resize and restore dimensions | 6.47 | 1.85 | 3.50× |
| Wide word, 240 columns | Blank | 1.39 | 1.39 | 1.00× |
| Wide word | Previous Unicode marker | 6.64 | 1.38 | 4.82× |
| Wide word | Resize and restore dimensions | 6.60 | 1.33 | 4.97× |
| Wide word | Unicode marker followed by CRLF | 1.43 | 1.42 | 1.01× |

### Recover the compact row after erasing to the right margin

- **Idea** — when an ordinary erase reaches the right edge with the default
  background, inspect the surviving prefix. Reuse the history encoder to
  preserve styles and hyperlinks. Limit the scan to the size of the erase.
- **Where** — `9246335`, Native `edit.rs` and `Grid::cache_erased_line`.
  The cell path still handles retained Unicode, tabs, combining marks, wide
  spacers, selective erase and colored blanks.
- **Result** — accent and CJK prompt controls improved in all 12 pairs at
  both widths. The 240-column blank control got 0.51 ms slower in the median.
- **Verdict** — adopted. Only the surviving characters determine eligibility.
  The code never injects an extra erase into application output.
- **Evidence** — [independent Rozi controls](output-pipeline-controls.tsv).
  Every trial clears the row and supplies the indicated prefix. All 180 pairs,
  including warmups, matched on the last two text rows between builds. Each
  build also compared the client and server after each pass.

| Prefix | xterm at 120 columns, before → after (ms) | Wide word at 240 columns, before → after (ms) |
|---|---:|---:|
| Blank | 5.28 → 5.02 | 4.93 → 5.44 |
| Plain ASCII | 5.64 → 5.29 | 5.17 → 4.91 |
| Accented text | 15.20 → 5.57 | 15.66 → 5.33 |
| CJK text | 15.15 → 5.21 | 15.65 → 5.23 |
| Bold green ASCII | 15.13 → 5.35 | 5.23 → 5.20 |

### Move the surviving cells once

- **Idea** — for insert and delete commands that still need full cells, discard
  the clipped portion and move the surviving suffix once in the row allocation.
  First break wide glyphs at both cut points.
- **Where** — `9246335`, `Grid::shift_cells`. In `c3dbbf6` the compact ASCII
  check runs before calling the full cell handler.
- **Result** — 40,000 insert/delete pairs of 21 cells at 240 columns fell from
  8.73 to 4.22 ms. The 80-column version fell from 4.00 to 3.62 ms. A prototype
  using this approach on every shift slowed a 64-cell colored gap at 80 columns
  from 4.41 to 13.48 ms in four exploratory pairs.
- **Verdict** — adopted only for default blanks and gaps larger than 16 cells
  and at most one third of the remaining row. Small rotations and reusing
  background references remain worthwhile. The thresholds are empirical.
- **Evidence** — [gap widths and backgrounds](output-pipeline-shifts.tsv),
  ten pairs per case, and `crates/lipan-vt/tests/streams.rs`.

## What reached an attached client

The [uninterrupted trials](output-pipeline-trials.tsv) retain the original
marker and workload order. Timing starts at a trigger sent through the client
and ends at the final marker in its outer PTY. Six rounds alternated builds,
with one warmup and two measured passes per case and build in each round.
These are repeated output workloads. They exclude physical display latency.

| Workload | Previous (ms) | Final (ms) | Faster pairs |
|---|---:|---:|---:|
| Bash xterm | 15.03 | 5.29 | 12/12 |
| Bash colored prompt | 11.17 | 4.90 | 12/12 |
| Word edit, 120 columns | 14.92 | 5.26 | 12/12 |
| Word edit, 240 columns | 15.42 | 5.66 | 12/12 |
| 32-character navigation | 9.92 | 5.45 | 12/12 |
| SHA-256 navigation | 9.73 | 5.91 | 12/12 |
| SHA-384 navigation | 8.27 | 5.62 | 12/12 |
| Paired inserts and deletes | 22.03 | 14.18 | 12/12 |
| Changing logs | 5.55 | 5.73 | 4/12 |
| Synthetic cursor sweep | 13.59 | 13.99 | 3/12 |

[Idle key echoes](output-pipeline-echo.tsv) showed no consistent advantage.
Across six rounds, median single-key p99 moved from 134 to 128 µs and eight-key
p99 from 138 to 143 µs. Each round timed 2,000 single keys and 1,000 bursts
after warmup. Loaded typing was outside this comparison.

## Throughput and tradeoffs

Native led standalone rio-vt 0.5.32 on 55/56 [fixed](output-pipeline-feed.tsv)
and 24/24 [variable](output-pipeline-variable.tsv) read medians. Among 21 shared
adapter cases it led Alacritty and Ghostty in all 294 pairs each. Against the
previous Native, 35/56 fixed, 13/24 variable and 17/21 integrated medians improved.
These comparisons measure ingestion throughput in MiB/s.

Some regressions were consistent. With 120 columns, synthetic logs that shift
characters on every row took 6.35 ms for insertion and 5.95 ms for deletion,
up from 5.96 and 5.49 ms. Separating the compact path reduced the penalty seen
in the intermediate build, but the smaller exploratory comparison understated
what remained. The ncurses recording rose from 18.49 to 19.59 ms. A single
Neovim trace lost 7% in standalone throughput while repeated Neovim improved.

### Why the 512-byte result changes

- **Idea** — test either side of the threshold where Native switches from
  scanning a short ASCII read to batching complete lines.
- **Where** — `engine/native/parser.rs`, `MIN_LINE_BATCH_BYTES`. The
  experimental build allowed short ASCII dispatch through 640 bytes.
- **Result** — on a repeated 83-byte record, the 16 MiB sweep measured Native
  at 1,690 MiB/s at 511 bytes and 1,280 at 512. Rio held near 1,330. All three
  Native revisions showed this drop. Changing the cutoff helped numbered
  80-character lines by 12% at 512 bytes, but 180-character lines wrapping
  across the viewport fell from 856 to 482 MiB/s.
- **Verdict** — rejected. The broader comparison also exposes Rio's advantage
  on many short and wrapped records. Native led in 6 of 36 additional
  numbered-line cases. The 79/80 result applies only to the original matrix.
- **Revisit if** — a dispatch rule can account for record density and wrapping
  without rescanning the input.
- **Evidence** — [seven neighboring sizes](output-pipeline-plain.tsv), 24
  rotations each, and [18 numbered line widths](output-pipeline-widths.tsv)
  in two read sizes, six rotations each. The latter uses a file consumer and
  checks input lengths. An initial file experiment used a Rio binary without
  file support. The table excludes that invalid comparison.

## Correctness and reproduction

- 5,906 all-feature workspace tests and 84 example tests passed. Both feature
  configurations passed 36,330 historical splits, one million malformed streams,
  50,000 structured Unicode streams, 8,502,396 edit cuts and 50,907 recording
  cuts each. All 27 recordings passed across all three engines.
- 80,000 fragmented streams, 28,224 shift, scroll and resize cases, and 7,733
  intermediate views of 15 recordings matched the previous engine. Another
  20,000 streams matched published lipan-vt 0.1.0.
- Real Bash editing, resizing and reconnecting matched expected prompt text
  on both ends across two widths, both builds and all three engines. With
  default shortcuts the driver used arrow keys and Home. An initial Alt+B
  attempt failed to move the cursor. Disabling modifier shortcuts in a private
  configuration let Readline receive Alt+B on both Native builds.
- Two Kitty reconnects under headless Sway had zero changed pixels. The
  pre-existing less resize issue persisted on all three engines, directly and
  under tmux. Pressing `G` restored the end marker. Vim and Neovim retained it.

Linux on a Ryzen 7 9700X, Rust 1.96.1, release builds. Engine probes used CPU 6
and 2,000 history lines. Rozi used CPUs 1–6, 40 rows and 50,000 history lines.
Windows and macOS were outside this run. The external archive
`vt-boost-pipeline/lipan-vt-c3dbbf6.tar.gz` includes the two engine versions,
frozen recordings and the standalone runners. Extract it and run
`CPU=6 ./pipeline.sh` on an available core. This builds Cargo consumers, so
close timings can differ from the original `rustc -O` probes. Rozi, framework
adapters and the experimental cutoff are separate from that archive.
