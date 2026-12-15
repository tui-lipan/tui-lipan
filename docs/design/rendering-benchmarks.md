# Rendering benchmarks

These historical runs cover the migration and early optimizations. See the
[rendering experiments](../rendering/README.md) for the later changes and the
[15 December comparison](../rendering/comparison.md) for the integrated build.

## Terminal output and application updates at `5f890a3`

On 13 December 2026 we repeated the Linux comparison on the Ryzen 7 9700X.
The raw samples, replay checks and scripts are in `tui-benchmarks` at
`b43ba2d` under `results/runs`.

Across twelve renderers, tui-lipan had the lowest median in 12 of 16 grid
cases. At 200 × 60, repainting ASCII through a memory-file flush took
41.1 µs in tui-lipan and 41.9 µs in termbox2. At 80 × 24 termbox2 led
6.9 to 7.1 µs. Treat small differences as ties in practice. The larger
gap was full CJK at 200 × 60, where tui-lipan took 44.9 µs and the next
fastest adapter, libvaxis, took 115.2 µs.

The paired results below compare contiguous output and cursor changes
against `1cd9de7`, then the application changes against `b14191f`. Each
number is the median of 12 fresh process medians with alternating order.

| Workload | Before (µs) | After (µs) |
| --- | ---: | ---: |
| Full ASCII, comparison writer | 82.77 | 41.04 |
| Full ASCII, direct buffered writer | 60.07 | 32.76 |
| Full CJK, direct buffered writer | 52.40 | 48.78 |
| TextArea edit, 80 blocks | 246.02 | 125.29 |
| Markdown suffix after a 256-row table | 159.10 | 136.40 |
| Rozi, scroll all sixteen panes | 224.52 | 216.36 |

TextArea and DocumentView measure TestBackend updates. Rozi includes
session message dispatch through hosted frame acknowledgement. All 24,000
paired damage counts matched. Single-pane scrolling p99 rose from 91.0 to
92.7 µs. OpenCode reached its expected screen in all 24 measured mock
trials with no clear speedup.

On a local SSH connection limited to 10 Mbit/s, uniform bars fell from
12,295 to 605 ANSI bytes and 10.06 to 0.61 ms with repeat support.
Ordinary letters took 10.07 and 9.99 ms. These timings exclude WAN latency.
Kitty and Ghostty matched cursor positions and pixels in all eight probes
per terminal. The Windows and macOS results below predate this change.

## Terminal throughput at `1cd9de7`

On 13 December 2026 we compared `898f00d` with `1cd9de7` on a Linux
Ryzen 7 9700X. The grid driver repaints all 200 × 60 cells, finds changes,
encodes ANSI and flushes to a memory file. These are medians across 12
paired blocks with alternating build order. The sample archive and rerun
scripts are in `tui-benchmarks` at `193d5fd`, under `results/throughput`.

| Changed cells | Before (µs) | After (µs) | Bytes before → after |
| --- | ---: | ---: | ---: |
| One | 31.8 | 20.3 | 29 → 14 |
| One row | 30.8 | 21.3 | 226 → 209 |
| Full ASCII | 89.5 | 82.3 | 12,430 → 12,295 |
| Full CJK | 155.3 | 61.8 | 18,430 → 18,295 |
| RGB gradient | 377.6 | 286.7 | 224,038 → 223,903 |

The comparison writer forwards individual writes. With a direct 64 KiB
buffered writer, full ASCII rose from **57.5 to 59.8 µs**. One cell fell
from 29.7 to 20.4 µs and full CJK from 142.7 to 52.3 µs. Most of the CJK
gain came from painting runs of double-width characters. Encoding two
prepainted CJK grids with the comparison writer took 44.2 and 42.6 µs.

The 20-row list application sent 67 bytes per key over a PTY, down from 86.
The paired latency intervals included zero change. Replaying all eight
framework PTY fixtures preserved text, colors, attributes and cursor positions
across 44 synchronized frames and eight teardown states.

## Cross-platform results at `d805fa5`

On 12–13 December 2026 we compared the Ratatui-backed framework `27fdc6b`
with `d805fa5`. For one changed row on a 160×50 hosted screen, Linux went
from **334.9 to 64.6 µs**, Windows from **622.7 to 127.6 µs** and macOS from
**584.6 to 106.8 µs**. Each update includes dispatch through
presentation acknowledgement.

| Workload | Linux | Windows | macOS |
| --- | ---: | ---: | ---: |
| Hosted, one row | 5.20× | 4.91× | 5.41× |
| Hosted, all rows | 7.53× | 6.70× | 6.84× |
| Export a fresh frame | 2.94× | 2.83× | 3.14× |
| Encode one changed row from a capture | 2.15× | 1.76× | 1.88× |
| Encode a full capture | 1.85× | 1.71× | 1.69× |
| Record a change | 18.31× | 14.12× | 7.97× |
| Select from 1,000 labels | 1.70× | 1.66× | 1.66× |
| Select from 1,000 composed items | 1.91× | 1.58× | 1.86× |
| Rozi, eight panes, view and layout | 1.21× | 1.33× | 1.11× |
| Rozi, eight panes, including capture | 2.23× | 2.44× | 2.35× |

These are speedups within each machine. Each of 12 blocks used a fresh process
for each build in balanced order. We report the median of paired ratios of
process medians. That can differ from dividing the displayed times. The
framework skipped 25 warmups. Rozi `8fa1e0e4` skipped 20 before measuring 240
updates per process. At 200×60 each pane received 64 KiB of styled text. Capturing
a frame includes painting and exporting its cells. A live client avoids the
export. On Linux the eight-pane view and layout pass fell from 235 to 194 µs.

The three systems used a Ryzen 7 9700X with Rust 1.96.1, a Core i5-1135G7
with Rust 1.97.1 and an Apple M1 with Rust 1.100.1. All used optimized builds.
The cross-platform probes used one logical CPU on Linux and Windows.
macOS scheduled normally.

### Standalone grid output

Here the baseline is Ratatui 0.30.2 with Crossterm. The same driver supplies
all rows to both engines, diffs against a populated surface and encodes into
a preallocated byte vector. Each process skipped 32 warmups. Together the engines
passed 96 replayed states per platform, including the separate diff-only
cases. This measures a 200×60 grid without widget layout, PTY I/O or display.

| Workload | Linux | Windows | macOS |
| --- | ---: | ---: | ---: |
| One changed row | 5.07× | 4.52× | 3.39× |
| All ASCII | 4.60× | 3.65× | 3.48× |
| Double-width CJK | 2.70× | 2.45× | 2.63× |
| Per-cell RGB gradient | 3.79× | 1.60× | 3.89× |

A separate Linux comparison flushed to a memory file. For a full ASCII
redraw, tui-lipan took 87.8 µs, Ratatui 317.5 µs, Termwiz 420.6 µs and
ncursesw 300.2 µs. A single changed cell took 32.4 µs in tui-lipan but
sent 29 bytes, compared with two bytes from ncursesw. Terminal policies
affect both encoding time and traffic.

### Live Rozi on Linux

The same Rozi source used the default Alacritty emulator and local release
profiles. Four panes wrote logs, one echoed input and eleven slept.
CPU includes the session server and client. Each client had 12 balanced
blocks, with 800 measured keys per terminal run and 160 per desktop run.

| Client and renderer | CPU (ms/s) | Input p50 (ms) | Input p99 (ms) |
| --- | ---: | ---: | ---: |
| Terminal, previous | 298.5 | 0.244 | 1.510 |
| Terminal, native | 204.8 | 0.204 | 1.097 |
| Desktop 0.6.0, previous | 161.6 | 5.022 | 8.217 |
| Desktop 0.6.0, native | 82.6 | 4.424 | 8.101 |
| Desktop cc3bf47, native | 72.9 | 4.320 | 8.078 |

With the host held fixed, paired CPU use fell by **31.6% (30.1–32.1%)** in
the terminal and **48.8% (48.4–49.3%)** on desktop. Parentheses give 95% intervals
from 20,000 bootstrap resamples of whole blocks. An initial shorter study
overlapped background builds. The table uses the separate sustained terminal
run and a desktop run with load monitoring and a quiet-start requirement.

Terminal input timing ends when the complete echo reaches the outer PTY.
Desktop timing ends at the first Wayland buffer submission after the echo
write on a 120 Hz headless Sway output. A log update can trigger that
submission. Neither endpoint measures physical display latency. All 11
settled desktop scenes matched pixel for pixel.

---

The studies below trace earlier revisions. Each comparison applies to the
versions and workloads identified in its section.

## Framework

Times are medians in microseconds. The columns track the original framework
(`27fdc6b`), first native version (`a2748d1`) and optimized version (`068620f`).
The runtime code at `de94165` is identical to `068620f`.

| Workload | Original | First native | Optimized | Optimized p95 |
| --- | ---: | ---: | ---: | ---: |
| Hosted, one row | 338.1 | 241.3 | 81.4 | 83.9 |
| Hosted, every row | 344.2 | 257.9 | 48.1 | 49.9 |
| Fresh capture | 665.8 | 299.8 | 224.1 | 229.8 |
| Capture to ANSI, one row | 29.3 | 57.7 | 17.0 | 17.1 |
| Capture to ANSI, full | 35.3 | 48.2 | 26.6 | 26.9 |
| Record a change | 261.5 | 291.2 | 17.6 | 18.0 |
| Select from 1,000 text rows | 293.4 | 209.3 | 185.0 | 188.9 |
| Select from 1,000 composed rows | 3,051 | 2,986 | 1,798 | 2,093 |
| Select from 500 numbered rows with wrapping | 36,185 | 35,562 | 265 | 285 |
| Rozi, one pane | 991 | 998 | 520 | 525 |
| Rozi, four panes | 1,249 | 1,207 | 702 | 710 |
| Rozi, eight panes | 1,490 | 1,459 | 935 | 948 |

The first six cases use 160×50 ASCII frames. Hosted timing includes dispatch through
presentation acknowledgement. Changing every row lets the damage scan stop at
the two edges of each row. When one row changes the scan compares many more equal
cells. List timings cover selection and capture at 80×24. Sharing number widths
removes a quadratic scan specific to numbered lists.

Rozi (`e46f0942` with effect API adjustments) uses a 200×60 viewport and 64 KiB of
styled terminal output preloaded in each pane. In the eight-pane case, render alone
fell from 232 to 205 µs and fresh capture from 1,257 to 729 µs. Reusing the capture
buffer brought the combined time to 671 µs. These timings exclude ingestion,
terminal I/O and GPU work.

A separate allocator probe counted 1,080 requests for 1,035,038 bytes in the original
hosted one-row update and 275 for 91,398 bytes in the optimized build. Recording a
change went from 8,002 requests for 416,512 bytes to one for 224 bytes. These counts
measure allocation traffic. Both renderers used 48 bytes per cell excluding shared
or out-of-line data.

## Terminal output optimizations

A follow-up at `1fb9957` reduced output traffic and removed image processing from
text-only updates. Each row compares two builds of the same workload in 12 paired
rounds at 200×60. The reference is `34b2646`, except for the Kitty row, which uses
`40da262` to isolate the placement changes. Times are medians in microseconds.

| Workload | Before | After | Bytes per update, before → after |
| --- | ---: | ---: | ---: |
| Compare and encode, unchanged | 32.2 | 27.8 | 19 → 0 |
| Compare and encode, all ASCII | 106.4 | 99.2 | 12,430 → 12,430 |
| Compare and encode, all CJK | 231.6 | 76.9 | 67,819 → 18,430 |
| Compare and encode, gradient | 266.4 | 231.3 | 392,024 → 224,038 |
| Redraw and encode, all CJK | 351.1 | 196.1 | 67,819 → 18,430 |
| Images enabled, ASCII without images | 433.9 | 68.0 | 12,430 → 12,430 |
| ASCII with a retained Kitty image | 458.8 | 226.0 | 13,387 → 13,387 |
| Capture to ANSI, gradient | 1,047.9 | 148.3 | 464,011 → 225,211 |
| Capture to ANSI, one row | 22.6 | 22.7 | 217 → 217 |

The encoder sends just the changed color channels and groups adjacent CJK letters.
It still positions the cursor explicitly after complex wide clusters, forced
widths and graphics. The browser and recording path shares RGB formatting.
Replaying the output in libvterm verified text and colors in all 112 build and
workload combinations across three sizes. On the all-CJK workload, libvterm's
own parsing and screen update time fell from 218.6 to 116.3 µs.

The two image workloads use the native host with `terminal-images` enabled and
include a flush to a memory file. In the first, no placement needs processing.
In the second, a 20×10 Kitty placement stays over changing text. The presenter
indexes only the placement anchors. All 24 streams in that comparison matched
byte for byte. This test excludes initial image encoding and physical display.
Compare timings within each row because the host and isolated encoder probes use
different writers and feature sets.

## Pane damage, graphics and documents

These December 12, 2026 measurements compare `f09a5b9` with `a2a2991` in 12
paired rounds. Document cases start at `38d06b6`, just before the layout
changes. Capture-to-ANSI cases end at `3830a81`. Times are medians in µs.

| Workload | Before | After | After p95 |
| --- | ---: | ---: | ---: |
| Hosted, one row at 160×50 | 80.4 | 73.2 | 76.3 |
| Scroll one of two terminal panes | 140.1 | 93.8 | 97.9 |
| Scroll one of four terminal panes | 117.7 | 47.7 | 50.6 |
| Scroll one of sixteen terminal panes | 130.6 | 19.5 | 19.9 |
| Rozi, sixteen panes with reused capture | 1,036.3 | 1,015.6 | 1,038.1 |
| Rozi, sixteen panes with fresh capture | 1,300.0 | 1,305.7 | 1,339.5 |
| Capture a text terminal screen | 499.0 | 245.2 | 251.6 |
| Redraw and encode all CJK | 196.0 | 161.7 | 165.6 |
| Change one row under a retained Kitty image | 74.5 | 32.6 | 33.6 |
| Change all ASCII under a retained Kitty image | 218.0 | 81.2 | 84.0 |
| Capture to ANSI, all CJK | 53.3 | 38.4 | 39.8 |
| Capture to ANSI, all ASCII | 34.9 | 36.0 | 37.9 |
| Update Markdown with a 256-row table | 1,052.0 | 372.9 | 383.0 |
| Update 150 sections of mixed Markdown | 976.8 | 704.6 | 719.0 |

The pane test times a callback through presentation acknowledgement in a
200×60 `HostedApp`. When one terminal requests a full repaint and its effects
stay local, the renderer can limit damage to that pane. The sixteen-pane
speedup was **6.70×** (95% interval 6.63–6.73). The Rozi fixture above captures
the whole scene, masking most of the benefit of local updates. The composed
list case also took 1.5% longer in that run.

Screen capture, output and Rozi use 200×60. Capturing a text terminal screen
with images enabled fell from 36,002 allocation requests to 12,001. All 24
Kitty streams matched byte for byte. The ASCII capture-to-ANSI slowdown varied
by size, from 0.5 µs at 80×24 to 1.2 µs at 400×120.

Document updates dispatch prebuilt, progressively longer strings at 110×38
with the view scrolled to the end. They exclude capture and discard eight
warmups. The pane test discards the initial paint and 25 updates.

## Live Rozi updates and list allocation

The next run compared `5b48141` with `a89f5e2` in 12 paired blocks. Rozi
(`e46f0942`) received terminal output messages in a prefilled 200×60 grid.
Timing starts at message delivery and includes terminal parsing, updating
the app, building the hosted frame and acknowledging presentation. Workers
were disabled and resize replies simulated. IPC, capture and display are
outside the measurement. Each process discarded setup and 25 warmups.

| Hosted update | Before (µs) | After (µs) | After p95 (µs) |
| --- | ---: | ---: | ---: |
| Edit a row in one of four panes | 43.3 | 28.7 | 29.1 |
| Edit a row in one of sixteen panes | 208.8 | 41.8 | 43.5 |
| Edit a row in all sixteen panes | 687.2 | 175.6 | 183.4 |
| Scroll all sixteen panes | 899.2 | 391.5 | 404.3 |
| Scroll one of sixteen panes | 43.4 | 39.1 | 40.0 |
| Scroll one of four panes | 73.3 | 74.9 | 78.1 |
| Scroll a single full-size pane | 251.2 | 267.6 | 276.3 |

Hosted text terminals now skip the search for overlapping layers when they
have no images. Editing one pane out of sixteen was **5.00×** faster (95%
interval 4.98–5.02). Scrolling a single full-size pane took 6.5% longer.
The extra time fell in frame preparation and acknowledgement. Median damage
stayed at 550 cells. In a separate comparison of `f09a5b9` with `5b48141`,
the earlier pane damage optimization cut scrolling one pane out of sixteen
from 861.9 to 43.7 µs in this same fixture.

The list cases rebuild the items, dispatch a full update and capture an
80×24 frame. Allocation requests were counted in separate runs.

| List | Before (µs) | After (µs) | Requests before → after |
| --- | ---: | ---: | ---: |
| 500 numbered rows, wrapping enabled, descriptions fit | 276.7 | 155.7 | 8,565 → 5,063 |
| 1,000 long descriptions wrapping across lines | 791.8 | 690.5 | 16,005 → 12,004 |
| 1,000 composed rows | 1,781.8 | 1,640.3 | 33,883 → 27,499 |
| 1,000 plain rows | 185.8 | 163.4 | 8,015 → 6,015 |

Storing one span inline increased requested bytes by 13.5% for rows with
multiple spans, although time fell from 258.2 to 247.0 µs. Requested bytes
measure allocation traffic. Peak memory can differ. For unchanged plain
items, `items_rc` took 5.85 µs per dispatch, up from 5.62 µs. Rebuilding the
same items took 112.5 µs per dispatch. Both timings exclude capture.

The earlier ASCII slowdown was reversed in a separate encoder comparison
of `3830a81` and `4615201`. Comparing modifier flags together cut full
200×60 ASCII capture-to-ANSI time from 36.1 to 28.9 µs. All 28 libvterm
replays passed. The two builds produced identical pixels in 42 paired
screenshots across Kitty and Ghostty under headless Sway.

We kept 48-byte cells. A 40-byte prototype saved 16.7% in cell storage but
increased reusable capture time from 45.1 to 48.7 µs. With concurrent memory
copies on the sibling hardware thread it rose from 63.9 to 70.1 µs.

## Scrolling and terminal snapshots

The next 12 paired blocks compared `e63040b` with `7f3cd0e` using the same
live Rozi fixture. Both scrolling regressions above were reversed. The
renderer clears and styles a terminal together. A nested container can reuse
an opaque fill only when its bounds and full style are covered by the last
fill and no painter has since had mutable access to the buffer.

| Workload | Before (µs) | After (µs) | After p95 (µs) |
| --- | ---: | ---: | ---: |
| Rozi, scroll a single full-size pane | 269.4 | 188.9 | 195.6 |
| Rozi, scroll one of four panes | 75.2 | 57.4 | 59.8 |
| Rozi, scroll all sixteen panes | 393.8 | 310.3 | 318.3 |
| Hosted text, change one row at 160×50 | 70.1 | 65.2 | 67.6 |
| Terminal diff, one row at 200×60 | 25.7 | 22.4 | 22.6 |
| Terminal diff, all ASCII at 200×60 | 89.2 | 78.1 | 85.7 |
| List, 1,000 long descriptions wrapping across lines | 687.4 | 706.6 | 716.1 |

Single-pane scrolling was **1.42×** faster (95% interval 1.419–1.428).
All 14 Rozi cases improved. The multiline list took 2.8% longer and reusable
capture rose from 44.2 to 44.7 µs. Terminal diffs start with painted grids
and include encoding and flushing to a memory file. All 84 initial, forward
and reverse streams matched byte for byte across 28 grid cases.

The terminal snapshot builder reuses one string across style runs. An
isolated 200×60 scroll snapshot fell from 67.7 to 60.2 µs and from 643 to
191 allocation requests. This probe starts after parsing and uses the
unchanged snapshot code from `5b48141` as its reference. Styled text,
Unicode, hyperlinks, scrolling regions and screen switches were checked
against the reference at five points per workload.

### Sharing text across terminal updates

At `949daf2`, the snapshot builder handles adjacent printable ASCII cells
with matching attributes and colors as a run. For full refreshes it checks
the previous row one line below, where text often comes from during a scroll.
For partial updates it checks the same row. Only identical text is shared.
Styles, links and underline details come from the current grid.

These are 12 paired blocks against `7f3cd0e` at 200×60. Rozi timings include
message handling through hosted acknowledgement. Snapshot timings exclude
parsing. All 5,000 randomized reference snapshots matched across edits,
scroll regions, screen switches, decoration changes and resizes.

| Workload | Before (µs) | After (µs) | After p95 (µs) |
| --- | ---: | ---: | ---: |
| Rozi, scroll a single full-size pane | 188.9 | 157.0 | 162.4 |
| Rozi, scroll one of four panes | 57.3 | 50.0 | 53.9 |
| Rozi, scroll all sixteen panes | 310.2 | 289.6 | 298.8 |
| Snapshot, scroll one row | 60.5 | 30.9 | 31.3 |
| Snapshot, repeated styled runs | 228.1 | 135.8 | 139.9 |
| Snapshot, Unicode and links | 131.3 | 129.1 | 136.1 |

Single-pane scrolling was **1.20×** faster (95% interval 1.197–1.208).
A separate probe counted 73 allocation requests per scroll snapshot, down
from 191, and 157 for repeated styled runs, down from 5,197. The latter
workload repeats the same short strings across rows.

Edits rotating among sixteen panes showed a higher p95, from 43.3 to
47.8 µs. A longer follow-up with 2,048 updates per process narrowed that
gap to 42.4 versus 42.7 µs. A single full-size pane improved from 27.7 to
27.3 µs at p95 in the longer run.

### Combining background fills and text writes

The next pass combined the hosted scratch reset with the first full opaque
fill. Bare terminal panes can also clear and write printable ASCII in one
pass. Each row still clears crossing glyphs, graphics commands and the
unused tail. Damage scans compare unlinked ASCII directly and check all
the same cell attributes as before.

The Rozi fixture compared `949daf2` with `004d94a` over 12 paired blocks.
All seven scrolling cases improved. Single-pane scrolling was **1.11×**
faster (95% interval 1.106–1.112). The longer edit checks with 2,048
updates per process found no clear change in p95.

| Workload | Before (µs) | After (µs) | After p95 (µs) |
| --- | ---: | ---: | ---: |
| Rozi, scroll a single full-size pane | 157.3 | 141.7 | 146.0 |
| Rozi, scroll all four panes | 186.6 | 172.4 | 177.4 |
| Rozi, scroll all sixteen panes | 289.5 | 275.2 | 282.3 |
| Hosted text, change one row | 69.2 | 66.3 | 68.8 |
| Hosted text, change one RGB row | 71.3 | 69.3 | 71.8 |

Hosted text used 160×50 and the `7f3cd0e` reference build with the terminal
widget disabled. A separate comparison matched 640 captured pane frames
across resize, mixed-width text, focus, hover, padding and clipping.

At `e4471b2`, the terminal output scan also compares ASCII bytes directly.
Against `7f3cd0e` at 200×60, diff and encoding fell from 19.7 to 16.5 µs
for unchanged cells and from 22.3 to 17.8 µs for one changed row
(**1.25×**, 95% interval 1.242–1.257). Wide-character diffs took 45.1 µs
versus 45.2 µs before. Including repaint, the wide case rose from 155.3
to 156.0 µs. All 84 output streams matched the reference byte for byte.

### Frame interiors and clipped subtrees

The renderer skips descendants when their clip is empty and no image
passes need to be retired. A bordered frame can defer its opaque fill
until another painter reads the cells. A child that replaces the entire
interior can avoid that fill. The first such frame also avoids clearing
the same cells in the recycled buffer. Each border edge measures its
repeated glyph once.

The same 200×60 Rozi fixture and eight 160×50 hosted frame cases compared
`a858ce7` with `531837f` in 12 paired blocks. The frame cases change the
title and request a full update. All 22 medians improved. Scrolling one
of sixteen panes was **1.43×** faster (95% interval 1.425–1.432).

| Hosted update | Before (µs) | After (µs) | After p95 (µs) |
| --- | ---: | ---: | ---: |
| Rozi, scroll a single full-size pane | 142.0 | 131.2 | 138.3 |
| Rozi, scroll one of sixteen panes | 33.0 | 23.1 | 23.6 |
| Rozi, scroll all sixteen panes | 274.6 | 258.9 | 280.6 |
| Rozi, edit a row in all sixteen panes | 166.3 | 136.2 | 148.1 |
| Frame with text | 47.6 | 41.7 | 45.4 |
| Frame with a second opaque fill | 58.4 | 43.4 | 46.4 |
| Sixteen narrow frames | 94.4 | 87.4 | 92.3 |

With 2,048 edits per process, editing one of sixteen panes reduced p95
from 43.3 to 35.0 µs. Single-pane edit p95 was inconclusive (28.8 versus
28.7 µs), and p99 rose from 35.3 to 38.4 µs. Damage counts matched at every
timed Rozi update. Separate checks matched 10,240 captures and 4,290 hosted
steps, including skipped and lost presentations.

### Terminal rows and pixel scrolling

The renderer streams positioned glyphs from the emulator and reuses a
resolved style across a row when selection and link feedback allow it.
It reads only the extra row needed at the viewport edge. A fresh frame
can also paint headers before filling the rows below them, initialize
rows from ASCII labels and reuse a prepared glyph along each border.

Twelve paired blocks compared `78b32be` with `b7e2557`. The hosted scroll
test reverses direction on every event, forcing a repaint of the scroll
surface. Continuing in one direction can move the surface without painting.
Each mixed row includes wide text, a combining mark, a joined emoji, a
hyperlink and a curly underline. Snapshot timing begins after input parsing.

| Workload | Before (µs) | After (µs) | After p95 (µs) |
| --- | ---: | ---: | ---: |
| Hosted pixel scroll, mixed Unicode at 200×60 | 2,129.0 | 553.1 | 566.7 |
| Hosted pixel scroll, ASCII at 200×60 | 131.5 | 130.9 | 134.2 |
| Terminal snapshot after scrolling at 200×60 | 24.8 | 19.0 | 19.3 |
| Rozi, scroll a single full-size pane | 131.0 | 110.6 | 115.6 |
| Rozi, scroll all sixteen panes | 256.3 | 247.0 | 256.1 |
| Hosted text, change all ASCII rows at 160×50 | 53.6 | 48.0 | 50.4 |
| Sixteen narrow frames | 87.5 | 78.6 | 81.7 |

Mixed Unicode scrolling was **3.84×** faster (95% interval 3.835–3.867).
A separate probe counted 48,807 allocation requests for 8,271,924 bytes
before and 487 for 625,857 bytes after. Single-pane Rozi scrolling was
**1.19×** faster (1.185–1.190). These hosted timings exclude physical display.

The ordinary mixed-text control took 0.5% longer (1,746 to 1,755 µs).
In longer runs of 2,048 edits per process, single-pane Rozi p99 fell
from 33.3 to 30.7 µs. Editing one fixed pane of sixteen raised the observed
p99 from 36.8 to 38.3 µs, with an inconclusive paired interval (0.950–1.022).
Damage counts matched at every timed Rozi update.

### Hosted row damage and animated colors

On a full hosted paint, the renderer remembers one run of identical blank
cells per row. Comparing one cell tells it whether the overlapping runs
match, even if a scrollbar changed just beyond them. Animated colors reuse
the screen areas recorded on each animation entry within a paint epoch.

Twelve paired blocks compared `52fe594` with `834dc3d` on Linux. Rozi and
the log fixture use 200×60 grids. Timings include hosted acknowledgement
and exclude physical display.

| Workload | Before (µs) | After (µs) | After p95 (µs) |
| --- | ---: | ---: | ---: |
| Rozi, edit a single full-size pane | 26.3 | 21.8 | 22.3 |
| Rozi, scroll a single full-size pane | 109.6 | 77.0 | 89.5 |
| Rozi, scroll all sixteen panes | 247.8 | 232.5 | 241.4 |
| Log, scroll lines of varied length | 80.7 | 71.0 | 75.2 |
| Log, replace one short line | 77.7 | 51.6 | 54.1 |
| Log, scroll 199-character lines | 70.0 | 71.1 | 74.4 |
| Sixteen narrow frames at 160×50 | 78.8 | 80.3 | 84.5 |

All 14 Rozi cases improved. Single-pane scrolling was **1.43×** faster
(95% paired interval 1.420–1.440). Over 2,048 edits per process, single-pane
p99 fell from 31.8 to 25.6 µs. Damage counts matched on every timed update
in Rozi and the log fixture.

Tracking costs four bytes per row per hosted grid. In a separate probe with
1,024 independent animated colors, moving paint areas onto animation entries
saved 1,024 allocations per update and 74 KiB of live heap. Transitions
resolved in the view cost 24 extra bytes each.

## Terminal grids

The original four-engine comparison below used `de94165`, before the
[terminal output optimizations](#terminal-output-optimizations).

Each engine writes the full grid of text runs to a reusable screen, compares it to
the previous screen and flushes the changes to a Linux memory file. Times include
painting, comparison and encoding. They exclude widget layout, terminal parsing and
display. The test alternates two populated screens at 200×60.

| Change between screens | tui-lipan | Ratatui | Termwiz | ncursesw |
| --- | ---: | ---: | ---: | ---: |
| None | 44.7 µs | 169.9 µs | 328.4 µs | 205.1 µs |
| One cell | 44.8 µs | 169.8 µs | 328.5 µs | 206.8 µs |
| One row | 46.0 µs | 172.6 µs | 329.6 µs | 205.6 µs |
| Every 333rd cell | 46.8 µs | 173.1 µs | 336.3 µs | 238.3 µs |
| All ASCII | 118.6 µs | 318.6 µs | 421.8 µs | 301.6 µs |
| All double-width CJK | 350.3 µs | 434.7 µs | **305.1 µs** | — |
| Six-column RGB spans | 188.1 µs | 555.9 µs | 1,120.7 µs | — |
| Per-cell RGB gradient | 442.8 µs | 1,558.6 µs | 3,114.1 µs | — |

The Rust paths use native buffer writes and the terminal presenter, Ratatui 0.30.2
with Crossterm, and Termwiz 0.23.3 with Surface and TerminfoRenderer. ncursesw
6.6 uses row writes and `doupdate` for plain ASCII. Each engine has its own update
and cursor policies. This workload supplies complete rows even when most cells
are unchanged. Applications that already know the damaged regions can avoid work.

The paired Ratatui to tui-lipan time ratio for one changed row was **3.76×**
(95% interval 3.74–3.78). At 80×24 and 400×120 it was 3.54× and 3.80×.
Starting with populated buffers and timing just comparison and output at 200×60
gave 33.4 µs for tui-lipan, 64.5 µs for Ratatui and 152.6 µs for Termwiz.

**Output size matters on a slow link.** Both tui-lipan and Ratatui sent 226 bytes
for the row and 67,819 for the wide screen. Termwiz sent 207 and 18,408 respectively.
That build explicitly positioned the cursor after wide glyphs to tolerate differences
in terminal width rules. For the gradient, Termwiz averaged 236,002 bytes against
392,024 for the other two. Termwiz and ncurses also emitted zero bytes for the
unchanged screen, where the other presenters emitted 19 bytes of style resets.
An idle application can skip presentation entirely.

All 93 engine, size and workload combinations passed replay of the initial screen
and both transitions in libvterm 0.3.3. Checks covered glyphs, continuation cells,
foreground, background and unexpected text attributes. The verifier converted
Termwiz colon-separated RGB to equivalent semicolon syntax for libvterm. Timing
and byte counts used the original output. Cursor state and graphics were outside
this comparison.

A separate libvterm test measured parsing and updating the emulated screen.
The all-ASCII streams took about 110 µs each. The wide streams took 217 µs for
tui-lipan and Ratatui, which sent identical bytes, and 116 µs for Termwiz.
These figures exclude transport and rasterization.

## Editing and document layout

Criterion used 70 flat samples per case after two seconds of warmup, with a
ten-second measurement target. These are medians per operation in microseconds.

| Workload | Original | First native | Optimized |
| --- | ---: | ---: | ---: |
| Move the caret in unchanged text | 57.4 | 57.1 | 6.0 |
| Change the text value | 57.8 | 58.5 | 34.4 |
| Toggle wrapping on a large multiline value | 359.8 | 358.8 | 202.4 |
| Resize a plain document | 282.7 | 282.3 | 131.8 |
| Resize Markdown | 100.1 | 100.3 | 78.4 |
| Resize a table | 1,026.2 | 1,016.2 | 872.7 |

Each document sweep cycles through 49 widths, one width per iteration. Alternating
two cached table widths took 5.6 µs on the optimized build. Use the sweep to
estimate the cost of dragging a window through many sizes.

To run these workloads at the current revision, use
`cargo bench --features markdown --bench text_area_reconcile --bench document_view_wrap -- --noplot`.

## Desktop and terminal hosts

Five runs of the same `gate_b_bench` app used tui-lipan-desktop `cc3bf47` and
the terminal runner inside Ghostty 1.4.0. Headless Sway ran at 2000×1500, scale
1.25 and 60 Hz. The comparison includes each host's scheduling and presentation
policy. Client timestamps end at a Wayland surface commit, before compositor
scanout. The echo test uses the first commit after the child writes its response.

| Measurement | Desktop | Ghostty + app |
| --- | ---: | ---: |
| Input to commit, p50 / p99 | 0.42 / 0.67 ms | 16.03 / 25.14 ms |
| Input to post-echo commit, 15 busy neighbors, p50 / p99 | 3.8 / 4.6 ms | 17.5 / 25.4 ms |
| Output rate with that echo workload | 105.1 MB/s | 110.2 MB/s |
| Flood only, 1 / 4 / 16 panes, MB/s | 70.0 / 132.9 / 106.6 | 70.0 / 133.3 / 108.9 |
| Animation frame interval, p99 | 16.88 ms | 17.14 ms |
| Launch to first app paint, median | 24.4 ms | 148.2 ms |
| Process tree memory, 16 panes, median PSS | 50.85 MiB | 126.49 MiB |
| Context switches per settled 30 s, median | 0 | 1,055 |

Both hosts matched all 2,600 input events, echoed all 200 keys during the 15-pane
flood and finished each resize run with zero differing pixels against their own
reference. Input percentiles pool individual samples. Launch starts fresh processes
with normal filesystem caches. Idle counts sum thread context switches. No desktop
CPU ticks or commits were recorded in any of the five idle windows.

With core `a2a2991` and the same desktop revision, five four-second runs per
host matched the animation rate to each headless Sway mode. These are pooled
intervals between Wayland commits. They exclude physical display latency.

| Refresh rate | Desktop p50 / p99 | Ghostty + app p50 / p99 |
| --- | ---: | ---: |
| 120 Hz | 8.33 / 8.55 ms | 8.15 / 9.00 ms |
| 240 Hz | 4.16 / 4.38 ms | 4.11 / 5.24 ms |

In a separate offscreen test with the core held constant, desktop scene conversion
for 200×60 ASCII went from 705 to 144 µs for all rows and 12.7 to 3.4 µs for one
row. The full ASCII render call fell from 1,272 to 458 µs. This measures submission,
excluding final readback. Eight balanced rounds compared `3974a0a` with `eb21db8`.
Pixel hashes matched for both states of all eight scenes.

### Live Rozi under mixed load

Rozi `83b561dc` ran with the same custom effects on the Ratatui-backed
core `27fdc6b` and native core `369c818`. Four panes streamed colored logs,
one echoed keys and eleven slept. Each run delivered 386,688 bytes of log
input in 5.2 seconds. CPU is combined client and server time in milliseconds
per second. The last row changes only the desktop host.

| Client | Core | CPU (ms/s) | Input p50 (ms) | Input p99 (ms) |
| --- | --- | ---: | ---: | ---: |
| Terminal | Ratatui | 317.8 | 0.262 | 1.496 |
| Terminal | Native | 214.8 | 0.223 | 1.029 |
| Desktop 0.6.0 | Ratatui | 172.9 | 5.19 | 8.21 |
| Desktop 0.6.0 | Native | 92.1 | 4.52 | 8.13 |
| Desktop `cc3bf47` | Native | 83.0 | 4.43 | 8.09 |

Compare within each client. Terminal timing ends when the matching echo
reaches the outer PTY at 200×60. Desktop timing runs from the Wayland key
event to the first buffer commit after the child writes its echo. A log
update can trigger that commit. Neither endpoint measures visible pixels.

These are medians of per-run results on Linux with Alacritty pane emulation.
The terminal used 12 balanced blocks of 200 keys per build. Desktop used
six blocks of 160 keys on headless Sway at 1280×800 and 120 Hz, with the
Ryzen integrated GPU. All 11 settled desktop scenes matched the published
Rozi build pixel for pixel, including detached windows and resize recovery.
The three desktop configurations above each went three 20-second idle
windows without committing a buffer.

## Measurement protocol

- Linux 7.3.6 x86-64, Ryzen 7 9700X, performance governor, Rust 1.96.1 release
  builds. The offscreen probe used a Radeon RX 9070 XT and Mesa RADV 26.3.1.
- The framework and grid suites ran separately on logical CPU 6. Each workload
  ran in 12 blocks, with a fresh process for each build per block. Workloads were
  shuffled with a fixed seed and each build occupied each position equally often.
- Framework processes discarded 25 warmups, Rozi whole-scene captures 20 and grid tests 32.
  Each then recorded 30–2,000 updates depending on workload. Tables use the
  median of process medians and the median of within-process p95s.
- Paired time ratios use the median of within-block ratios. Percentile intervals
  resample whole paired blocks 20,000 times. They describe run-to-run variation
  on this machine. CPU frequency, other hardware, terminal capabilities and
  application workload can change results.
