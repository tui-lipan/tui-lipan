# Character shifts and backspaces in Bash

Bash Readline sent 96 consecutive backspaces when moving back over a SHA-384
digest in a long path. Handling the whole move at once helped more than speeding
up the command that inserts characters. Replaying nearly 4 MB of that session
took **0.77 ms instead of 8.30 ms** in the standalone engine. The attached Rozi
client reached its final marker in **8.63 ms instead of 19.68 ms**.

This comparison covers local `vt-boost/main` commits `9754182` and `7d2e803`.
The baseline contains the [insert mode changes](insert-and-redraw.md). Native
remains opt-in. All times below measure repeated output, excluding user think
time. They say little about latency for an individual keystroke.

## How Readline edits a line

### Move a word at a time

- **Idea** — in the parser's ground state, scan adjacent backspaces in eight-byte
  groups. Flush pending text and cancel the pending control once, move to the
  left with a floor at column zero and clear pending wrap. Stop at the first
  other byte or end of the read.
- **Where** — `crates/lipan-vt/src/engine/native/parser.rs`. The parser retains
  no bytes while waiting for a longer run. The same change set moves allocation
  for a second damaged row out of the common single-row path in `damage.rs`.
- **Result** — the longest recorded motion sped up 10.85× in 4 KiB reads and
  10.13× with one feed per editing action. The 64-character case gained 9.01×
  and 7.75× respectively. A synthetic 238-column cursor sweep gained 28.57×.
- **Verdict** — adopted. All 14 standalone pairs improved on each Bash capture.
  The short-read experiment below shows where the speedup disappears.
- **Revisit if** — one-byte input or single backspaces dominate a profile.
- **Evidence** — [paired trials](character-shifts-trials.tsv) and the frozen
  Bash recordings in the external archive.

For each of 40 paths the driver supplied an unexecuted `echo` command, moved
back a word with Alt+B, inserted `v2-`, and used Ctrl+E, Alt+B, Ctrl+E and Ctrl+U.
The digest and directory varied by iteration. The cases below used a 240-column
PTY except for the first row. The original runs used 4 KiB reads.

| Path ending | Backspaces per capture | Previous (ms) | New (ms) | Speedup |
|---|---:|---:|---:|---:|
| 32 hex characters, 120 columns (`bash-nav120`) | 2,560 | 8.81 | 1.46 | 6.02× |
| SHA-256, short directory (`bash-nav`) | 0 | 5.06 | 1.21 | 4.17× |
| SHA-256, long directory (`bash-hash`) | 5,120 | 8.69 | 0.97 | 9.01× |
| SHA-384, long directory (`bash-384`) | 7,680 | 8.30 | 0.77 | 10.85× |

Changing the directory length changed Readline's choice of cursor commands.
The two SHA-256 traces illustrate why a digest alone cannot predict performance.

### Insert and delete columns without expanding the whole row

- **Idea** — dispatch `CSI @` (insert characters) and `CSI P` (delete characters)
  directly. Shift only the occupied ASCII suffix and adjust its style boundaries.
  Discard an obsolete cell view and keep implicit blanks outside the byte buffer.
- **Where** — Native `control.rs`, `edit.rs` and `grid.rs`. The cell path still
  handles wide glyphs, colored blank cells and insertions that split a style run.
  A plain write can now fill a gap before a styled suffix.
- **Result** — at 240 columns, 45,000 paired 21-character inserts and deletes
  fell from 11.52 to 2.14 ms. Reading the row after every 4 KiB feed still
  allowed a 5.15× gain. A styled suffix gained 4.78×. A row containing wide
  characters gained only 1.09×.
- **Verdict** — adopted. The previous xterm Readline recording, which regressed
  in the insert-mode experiment, fell from 6.55 to 1.92 ms here. Its attached
  client time barely changed.
- **Revisit if** — a client profile points to suffix expansion or style splitting.
- **Evidence** — [paired trials](character-shifts-trials.tsv), cases `pair`,
  `pair-view`, `pair-style`, `pair-wide` and `xterm-256color`.

## Where the gain stops

Ten alternating pairs replayed the same SHA-384 bytes at three boundaries.
The action probe feeds the initial prompt and then each response to a driver
action separately. A paste counts as one action. Fresh captures matched the
frozen bytes. All three methods matched the 4 KiB output digest and cursor.

| Read boundary | Previous (ms) | New (ms) | Speedup |
|---|---:|---:|---:|
| Each action | 9.33 | 0.92 | 10.13× |
| Every 16 bytes | 12.06 | 3.90 | 3.09× |
| Every byte | 42.66 | 43.79 | 0.97× |

The [original probe](character-shifts-actions.tsv) used `rustc -O` with release
libraries. The [packaged Cargo consumer](character-shifts-cargo.tsv) measured
9.48× at action boundaries. Treat 10× as an approximate gain on this trace.
All four navigation traces slowed down with one-byte reads, by 3–8%.

## What reached Rozi

Six rounds alternated the old and new builds. Each round had a warmup and two
timed passes per case and build. Timing started at a trigger sent to an attached
client and stopped when its PTY received the final marker. Both client and
server had to contain that marker after timing. The 120- and 240-column cases
used separate sessions, each 40 rows high with 50,000 history lines.

| Workload | Previous (ms) | New (ms) | Faster pairs |
|---|---:|---:|---:|
| Original xterm recording | 14.76 | 14.92 | 4/12 |
| Same edit with a colored prompt | 21.19 | 11.32 | 12/12 |
| Edit a word, 120 columns | 20.12 | 15.11 | 12/12 |
| Edit a word, 240 columns | 15.00 | 15.77 | 3/12 |
| 32-character navigation | 20.90 | 10.10 | 12/12 |
| SHA-256, long directory | 20.71 | 9.84 | 12/12 |
| SHA-384, long directory | 19.68 | 8.63 | 12/12 |
| Paired inserts and deletes | 23.87 | 22.17 | 12/12 |
| Synthetic cursor sweep | 52.79 | 14.84 | 12/12 |
| Changing logs | 6.23 | 5.65 | 7/12 |

The original xterm and wide word recordings are useful for profiling next.
Both sped up substantially in isolation. The client measurements include PTY
transport, server work and rendering, and cannot attribute the remaining time.

## Broader comparisons and regressions

Native led standalone rio-vt 0.5.32 on all 56 [fixed](character-shifts-feed.tsv)
and 24 [variable](character-shifts-variable.tsv) read medians, winning 845/848
and 285/288 pairs. Variable emoji reads of 1–15 bytes were close at 76.09 and
75.65 MiB/s. Integrated Native led Alacritty and Ghostty in all 294 pairs each
across the 21 common adapter cases. These comparisons measure throughput only.

Against the previous Native, 31/56 fixed, 15/24 variable and 14/21 integrated
medians improved. Distinct truecolor in 4 KiB reads fell from 782 to 717 MiB/s
standalone. Integrated Neovim at 4 KiB fell from 511 to 470 MiB/s, despite a
small standalone gain. The ncurses progress capture took 19.78 ms, up from
18.21 ms. Both widths of the colored log with erase slowed by about 4%.
Git and Rich playback changed little.

## Correctness and reproduction

- 80,000 fragmented streams matched the baseline on 480,000 reply batches and
  213,424 full-state comparisons. Another 20,000 streams matched published
  lipan-vt 0.1.0. All 16,128 additional shift, scroll and resize cases matched.
- All 7,733 intermediate views across 15 captures matched in text, cell styles,
  links, wraps, cursor and damage. Reads used 1, 15, 37 and 4,096 bytes.
- Both feature sets passed 36,330 historical splits, one million malformed
  streams, 50,000 structured Unicode streams, 8,502,396 edit cuts and 50,907
  recording cuts each. All three engines passed the 27 recorded programs.
- All 45 live flood checks matched. Two Kitty reconnects under headless Sway
  preserved every tested pixel. Vim and Neovim retained the end marker after
  resizing. In less, directly and under tmux, all three engines needed another
  `G` after the resize to show the marker again.

## Measurement pitfalls

Linux on a Ryzen 7 9700X, Rust 1.96.1, release builds. Standalone probes used
CPU 6 and 2,000 history rows. The edit trials alternated builds for 14 pairs.
Times are medians and ratios use unrounded values. Each Bash capture repeats to
just under four million bytes. The external Rozi 0.3.1 integration uses protocol
52, compatibility changes, Native on both sides and CPUs 1–6. Physical display
latency, loaded typing, Windows and macOS were outside this run.

The external archive `vt-boost-ich/lipan-vt-7d2e803.tar.gz` includes standalone
sources, fixtures, read boundaries, generators and lockfiles. On an available
core run `CPU=6 ./edits.sh`, then `CPU=6 ./actions.sh`, `CPU=6 ./run.sh` and
`CPU=6 python3 vary.py` separately. The portable probes exclude Rozi and the
framework adapters.
