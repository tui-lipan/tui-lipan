# Searching, resizing and replaying long terminal histories

Searching 50,000 rows of changing styled logs in Rozi fell from **26.09 ms to
3.25 ms**. Native now computes text positions only when asked. Rozi also
scans a chunk at a time. Both changes matter for the application result.

The [previous Native build](scrolling-and-unicode-replay.md) was `80f5737`.
The candidate was `1257f61` plus a test correction in `a6d9f11`. Both sides
used Rozi `30ab1c03`. Only the candidate used a local Rozi search patch.
Native remains opt-in. The public API and configuration are unchanged.

## Search and selection

We loaded 50,000 generated records into a 120 × 40 pane with 50,000 rows of
history. Every 101st record contained `Target`. Soft wrapping reduced the
number of records that fit. We timed Rozi's release-mode search code from
the start of the scan through the final result list, draining chunks
synchronously. The times exclude input, scheduling, painting and PTY traffic.

| Rozi search | Hits | Before | After | Speedup |
| --- | ---: | ---: | ---: | ---: |
| Changing styled logs | 496 | 26.09 ms | 3.25 ms | 8.04× |
| Plain logs | 496 | 23.78 ms | 3.78 ms | 6.30× |
| CJK | 496 | 26.01 ms | 3.87 ms | 6.72× |
| Joined emoji and accents | 496 | 34.96 ms | 7.51 ms | 4.65× |
| Wrapped records | 248 | 24.09 ms | 1.96 ms | 12.30× |
| Wrapped records, absent query | 0 | 23.41 ms | 1.60 ms | 14.67× |
| Styled logs, query `0` | 2,000 capped | 0.563 ms | 0.610 ms | 0.92× |

Previously, a logical line needed a table mapping every character to its
columns. Native can use compact history text directly and derive a match's
columns from its byte position and the stored wide-character markers.
Packed graphemes retain their measured widths. Complex rows can still use
the original cell representation. A separate framework benchmark on
changing styled logs took 18.70 → 0.85 ms to walk the logical lines.
Copying a selection spanning the history took 17.58 → 0.76 ms because
only its endpoints and exceptional rows need individual cells.

Rozi used to search each row separately within a 512-row chunk. It now
scans the range once, reuses a lowercase buffer and returns logical lines
newest first with each line's matches in reading order. If a chunk would
exceed the result cap, Rozi revisits that chunk newest first to keep the
correct hits. This cost 47 µs on the capped styled query, which was slower
in all seven pairs. The other four capped queries improved.

## Resize and replay

| Native operation | Before | After | Speedup |
| --- | ---: | ---: | ---: |
| Resize 50k short lines followed by one long line | 558 µs | 11.3 µs | 49.47× |
| Resize 50k short lines followed by 65 long lines | 557 µs | 13.7 µs | 40.69× |
| Resize 49k short lines followed by 50 long CJK lines | 574 µs | 25.8 µs | 22.22× |
| Resize varied long lines throughout | 3.38 ms | 3.38 ms | 1.00× |
| Export 20k distinct emoji status lines for replay | 13.98 ms | 1.35 ms | 10.39× |
| Export styled accented Latin | 23.73 ms | 2.49 ms | 9.52× |
| Export styled mixed-script lines | 23.04 ms | 2.52 ms | 9.13× |
| Export styled emoji status lines | 21.50 ms | 3.05 ms | 7.05× |

Native keeps an initial stretch of hard-ended rows in place when they
still fit. Only the remaining rows need reflow. The best case saves
about half a millisecond. With 2,000 short rows and one long line the
speedup fell to 2.89×. When wrapping starts early, the first resize of
varied long lines slowed from 4.41 to 4.83 ms in the median.

For replay, Native can read matching style runs directly from compact
Unicode text and reuse encoded SGR sequences when the styles agree.
These timings cover producing the replay bytes. Reconnecting, sending
the bytes and rebuilding the client are separate operations. Joined
emoji changed little. Identical styled rows slowed from 184 to 200 µs.

## Input and snapshots

Appending many identical rows in one pass raised throughput on repeated
plain text from 1,852 to 9,263 MiB/s with 64 KiB reads of a 16 MiB stream.
At 64 bytes per read the same test gained only 1.6%. Feeding 100,000
changing styled lines slowed from 6.98 to 7.27 ms. Feeding 100,000
independently generated Han rows slowed from 14.32 to 15.14 ms. Taking
a snapshot after every changing synchronized frame stayed near 30.6 ms
for the whole stream.

A separate five-rotation comparison used 21 input cases, including
different read sizes for the same content. Native led both integrated
reference engines on all 21 medians. Standalone rio-vt 0.5.32 led on
four cases, including both 64-byte workloads. It uses its own grid
without the tui-lipan adapter. The cursor-only snapshot median rose
from 119 to 143 ns. Process PSS after the history workload was
17.43 MiB before and 17.44 MiB after.

## Measurement and correctness

The [raw measurements](history-search-and-resize.tsv) were collected
on Linux on a Ryzen 7 9700X with Rust 1.96.1. Release runs used one
logical CPU with builds stopped. Ratios use unrounded medians.

- Trials 0–6 alternate the order of `base` and `final` for 84 paired
  cases. All recorded observations matched. Search checks include
  result count, truncation and a hash of ordered text and coordinates.
  Replay compares byte lengths and hashes. Input throughput checks
  counts, which alone cannot establish screen equivalence.
- Resize trials use 23 widths cycling through 89, 71, 120, 99, 81, 73
  and 120 at height 40. `resize-` gives the median and `first-` the first
  transition from 120 to 89. Replay uses the median of seven exports.
  Framework history measurements use the third sorted time of four.
- The separate five-way rotation covers `input-`, `frame-`, `cjk-` and
  `process-pss`. Input suffixes are read sizes in bytes. `9999999`
  supplies the whole stream in one read. A dash indicates
  timing-only cases.
- The framework workspace passed 5,885 tests. Both engine overrides
  passed 5,024 library tests each. An initial grapheme test inspected
  a private cell table that simple rows now skip. The corrected test
  checks public positions at character boundaries.
- With images off and with images plus serialization, each run passed
  36,330 historical splits over 1,033 traces, one million malformed
  streams, 50,000 structured Unicode streams, 8,502,396 edit cuts and
  50,907 recording cuts. All 27 recordings passed on each engine.
  Comparisons against the previous build included 20,000 search and
  selection cases and 14,000 randomized resize sequences.

Rozi passed 4,344 default tests and 3,777 library tests with Native
selected. In isolated Linux sessions, Native's client and server both
retained records 949,966 through 999,999 after one million truecolor
lines. Two reattachments in Kitty under headless Sway reproduced every
pixel of the test window. Typing changed 200 pixels between them.

Vim and Neovim kept the end marker visible after resize. In less, both
directly and inside tmux, all three engines showed the end marker again
after another jump to the end with `G`. All three passed reattachment.

This round does not repeat the loaded input latency trials or live
Windows and macOS qualification in the
[release criteria](../../native-terminal-readiness.md).
