# Reattaching during an update and speeding up synchronized redraws

Native remains opt-in. The framework candidate is `72b364f` and the previous Native is
`36672fd`. The Rozi candidate is `30ab1c03` on top of `ea659ac4`. The changes
update the effect API, add an engine selector, change the attach scheduler
and adapt shortcut labels and sidebar focus tests.
The Linux release build used the local framework, both optional engines, 16 codegen
units and no LTO. Both processes read `terminal_engine = "native"` from the
`[session]` table. To roll back, remove that key and start a new server and client.
The selector and checkpoint APIs require a framework release before the Rozi
registry build can use them.

The [next experiment](scrolling-and-unicode-replay.md) measures redraws with
snapshots included, revisits scrolling and checks how Unicode text wraps
when a terminal receives a variation selector in a later read.

## What the client receives

In the [previous experiment](native-replay-and-throughput.md), a snapshot taken
during `CSI ? 2026 h HELLO` could omit all five letters. The exporter still represents
committed state. The host now [chooses a replay boundary](../../widgets/terminal.md#exporting-replay-bytes).

- Short ESC and CSI prefixes continue in the receiver. The 32-byte limit bounds
  storage. A bell inside a command must ring only once.
- Rozi allows up to 150 ms across the attach for synchronized output to finish.
  After that it can commit a stalled frame. It waits for active media preparation
  on the same pane before committing.
- If a control string remains unfinished, the client can see the existing grid.
  Rozi withholds that pane's continuation and seeds it again at a clean boundary.
  Replay excludes the unfinished payload.

All nine engine pairs resumed a split cursor command and DEC line drawing. Live
client and server tests passed on all three engines for a stalled frame ending
in `HELLO ESC [ 12 ;`, an unfinished OSC title and a partially drawn border.
A separate loopback test ran Rozi's remote proxy with a local stand-in for SSH.
It checked the remote protocol and reconnect. It did not measure network latency.

On a private Sway 1.12 desktop under Kitty 0.51.1, the Native server and three
successive clients agreed on text. Each reconnect changed zero of 576,000 RGB
pixels. The scene included CJK, a combining accent, emoji, a flag and a 64×64
Kitty image. Continuing the active G0 and saved G1 borders changed 200 pixels
in the expected two rows. This used fixed geometry and software rendering.

All 36 floods and nine deliberate UTF-8 splits preserved the 50,000 generated
lines at both ends. The split check uses a unique completion marker per round.
A reused marker had let the driver sample a partially received round. At one
million truecolor lines both endpoints retained entries 949966 through 999999.
Combined PSS rose from 71,774 to 72,142 KiB over the last six 50,000-line rollovers.

The full Rozi suite caught a graphics regression that the pixel comparison
missed. A complete immutable image binding starts with an APC marker, then
the command itself. The validator had required the command to come first.
It now checks both segments and the exact byte range. Rozi again acquires
the image before acknowledging it, including with a hidden client.

In live Vim and Neovim the last line remained visible after shrinking from
120×40 to 95×34. In less, both directly and under tmux, it left the viewport
on all three engines. A second `G` brought it back in all six sessions.

## Why the agreement count went down

At two columns, send `ab ESC [ K X`. The erase leaves the cursor on the second
column. Native used to wrap the X and could scroll a full page. Native now prints
`aX`, including after replay. The same rule covers insertion, deletion and
selective erase. Clearing only scrollback leaves the pending wrap alone.

The earlier 100,000-seed comparison flagged 1,435 cases where the references
agreed and Native differed. The fix removed three flags and added 19. All 19
involve a tab marker after editing at the margin. The old rule for counting
agreement missed the erase defect itself because the two references disagreed.

| First explanation for each flagged seed | Count |
|---|---:|
| Ghostty represents tab markers as spaces | 809 |
| Alacritty kept the cursor position on origin-mode reset | 460 |
| Alacritty kept the column on line insertion or deletion | 46 |
| Trailing blanks or wide-character wrap padding | 109 |
| Combinations of delete behavior, scrollback policy and tab wrapping | 27 |

Two decisions remain open. A tab after filling the bottom row scrolls on
Native and Alacritty. Ghostty stays at the margin. Erasing a wide glyph that
wrapped can also leave a trailing space in Native copied text. For example,
in three columns send `中中 ESC [ 2 D ESC [ K`. Native turns the previous row's
padding into a space. Both references retain the padding. Changing that rule
requires retesting tab restoration, reflow and copied text together.

## Throughput and memory

The updated parser reuses the synchronized end-marker search, returns to bulk
parsing after each frame and caches indexed foreground colors. Widening reuses
the history ring and releases excess capacity after large joins. Twelve paired
runs of the isolated resize change improved distinct CJK widening at all ten
tested widths. At 73 columns the median fell from 515 to 318 µs.

The [raw data](reattach-and-redraw.tsv) uses B for previous Native, N for Native,
A for Alacritty, G for Ghostty and R for standalone rio-vt. D denotes direct PTY
echo. We used the [same generators and feature sets](native-replay-and-throughput.md#ingestion)
on a Ryzen 7 9700X with Rust 1.96.1, five rotated release trials pinned to CPU 6.
Each integrated engine ran through the framework at 120×40. The standalone
engine skips framework observers. Ghostty retained no scrollback on the
synchronized-frame case where Native kept 2,000 rows.

Native led both integrated alternatives on 21 of 21 inputs. Including standalone
rio-vt, Native led 14. Each row counts once, regardless of how often real users
encounter it. The gain column compares the two Native builds.

| Input, MiB/s ↑ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| Plain, whole | 2,013 | 2,035 | 177 | 892 | 1,366 | 1.01× |
| Mixed ANSI, whole | 3,592 | 3,685 | 142 | 152 | 290 | 1.03× |
| Two styles, whole | 3,309 | 3,308 | 129 | 133 | 232 | 1.00× |
| Bare CSI, whole | 2,833 | 2,894 | 141 | 194 | 297 | 1.02× |
| Changing RGB pairs, whole | 216 | 227 | 194 | 163 | 317 | 1.05× |
| Latin, whole | 1,073 | 1,149 | 166 | 672 | 249 | 1.07× |
| Cyrillic, whole | 1,238 | 1,374 | 159 | 608 | 168 | 1.11× |
| Multilingual CJK, whole | 684 | 638 | 75 | 572 | 185 | 0.93× |
| Emoji status, whole | 2,642 | 2,690 | 135 | 333 | 145 | 1.02× |
| Synchronized frames, whole | 462 | 683 | 176 | 505 | 954 | 1.48× |
| Plain, 64 KiB | 1,892 | 1,971 | 177 | 870 | 1,372 | 1.04× |
| Mixed ANSI, 64 KiB | 1,393 | 1,444 | 140 | 148 | 290 | 1.04× |
| Emoji status, 64 KiB | 1,756 | 1,786 | 134 | 323 | 146 | 1.02× |
| Plain, 64 B | 402 | 450 | 133 | 29.34 | 1,066 | 1.12× |
| Mixed ANSI, 64 B | 161 | 170 | 90 | 22.63 | 260 | 1.05× |
| Synchronized frames, 4 KiB | 443 | 663 | 174 | 363 | 942 | 1.50× |
| Ordinary frames, 4 KiB | 448 | 640 | 173 | 367 | 921 | 1.43× |
| Numbered Japanese, 4 KiB | 401 | 403 | 109 | 364 | 186 | 1.01× |
| Continuous clusters, 4 KiB | 201 | 203 | 101 | 57 | 110 | 1.01× |
| Neovim, 4 KiB | 283 | 302 | 166 | 157 | 446 | 1.07× |
| btop, 4 KiB | 292 | 292 | 170 | 153 | 207 | 1.00× |

The two Native builds agreed on input length, retained row count and exported
text length in all 105 pairs. Those counts alone cannot detect substitutions.
The frame cases change the color and line number on each redraw. Throughput rose
43–50% over the previous Native. Many whole-buffer cases repeat identical
records, so the high rates for those cases depend on row reuse. Changing RGB
pairs improved 5%. Disabling work for inactive OSC observers brought 64-byte
plain reads from a 12% loss in the intermediate comparison to a 12% gain here.

| Snapshot, ns ↓ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| Cursor only | 112 | 114 | 1,983 | 4,297 | 72 | 0.98× |
| Typing | 1,240 | 1,233 | 1,408 | 2,740 | 187 | 1.01× |
| Status row | 1,948 | 1,942 | 2,233 | 5,216 | 193 | 1.00× |
| Reverse index | 8,593 | 7,655 | 12,344 | 39,111 | 6,022 | 1.12× |
| Full repaint | 14,546 | 14,360 | 15,863 | 51,679 | 8,350 | 1.01× |

| History, ms unless noted ↓ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| PSS delta, MiB | 17.66 | 17.51 | 18.61 | 54.04 | 54.82 | 1.01× |
| 100 scroll jumps | 1.62 | 1.72 | 2.04 | 5.31 | — | 0.95× |
| Replay export | 8.23 | 7.82 | 47.92 | 83.35 | — | 1.05× |
| Import | 11.35 | 11.67 | 38.13 | 19.34 | — | 0.97× |
| Full 120 → 70 | 4.12 | 3.96 | 87.88 | 9.40 | 13.37 | 1.04× |
| Full 70 → 120 | 1.32 | 1.05 | 30.66 | 3.42 | 1.30 | 1.26× |
| Fixed 120 → 72 | 0.59 | 0.55 | 28.74 | 1.50 | 1.81 | 1.08× |
| Fixed 72 → 120 | 0.57 | 0.38 | 14.53 | 0.99 | 0.56 | 1.48× |
| Distinct 120 → 72 | 0.78 | 0.73 | 28.69 | 1.44 | 1.96 | 1.06× |
| Distinct 72 → 120 | 0.55 | 0.38 | 14.81 | 0.97 | 0.56 | 1.47× |

Two regressions exceeded 5%. Multilingual CJK ingestion fell from 684 to
638 MiB/s and trailed the previous Native in all five pairs. The numbered
Japanese workload held steady. A hundred scroll jumps took 1.72 ms, up
from 1.62 ms, with a slowdown in four pairs. Native still led the integrated
alternatives in both cases. The snapshot figures for rio-vt cover its own
grid access. It has no equivalent framework adapter or replay comparison.

To separate read size from row repetition we alternated ten more pairs for
each size. With a 16 MiB multilingual input the two builds were within 2% at
64 B, 512 B and 4 KiB. Native lost 3.6% at 64 KiB and 5.1% in one read.
With 45,000 numbered Japanese lines it lost 2.0% at 64 KiB and 4.6% in one
read. The loss concentrates in large reads and also affects distinct rows.

## Latency

| Median session p99, µs | Native | Alacritty | Ghostty | Native over 1.10× |
|---|---:|---:|---:|---:|
| Idle, single | 114.2 | 115.1 | 122.2 | 1/10 |
| Idle, eight keys | 119.8 | 117.9 | 132.1 | 3/10 |
| Loaded, single | 314.4 | 189.0 | 709.5 | 8/10 |
| Loaded, eight keys | 192.7 | 144.4 | 195.5 | 6/10 |
| Fixed, single | 233.5 | 232.7 | 256.2 | 0/10 |
| Fixed, eight keys | 301.8 | 316.3 | 305.9 | 3/10 |

The driver measures input through client frame emission. Each engine ran ten
sessions with 2,000 paced inputs and 1,000 eight-key bursts per session. A miss
means Native exceeded the faster reference's p99 by more than 10% in that
round. In the loaded run, compilation was active in 276 of 303 quarter-second
samples. Load
varied between sessions. A median alone hides individual misses.

The idle run had no compiler activity in 338 samples. Under compilation the
median paired Native p99 divided by the faster reference was 1.64 for single
keys and 1.37 for bursts. Resampling the ten pairs gave 95% bootstrap intervals
of 1.11–10.33 and 0.95–2.30 respectively.

As a control, eight Rust compilers each occupied one logical CPU (0–7).
Rozi, the echo child and the driver shared CPUs 10–13 on the same physical
cores as four of those compilers. Compiler activity appeared in 389 of 390
samples. Single-key misses fell from eight to zero. Three burst pairs still
missed. Both the load and CPU placement changed, so the control cannot
isolate the cause. Production scheduling and the thresholds are unchanged.

On the intermediate build (`48b6975`, Rozi `8cdcab11`) we sampled Linux task
scheduling counters in a separate nine-session diagnostic.
Of 150 responses taking at least 1 ms, 81 overlapped a single thread reporting
more than half that delay in runnable wait time. These include client workers,
UI threads, the child and the driver. This instrumented run changes input
pacing and does not establish a single cause for the remaining delays.

## Release evidence

The framework workspace passed 5,875 tests with 29 ignored. Native and Ghostty
overrides each passed 5,014 library tests. The default tests, strict Clippy,
rustdoc, formatting, Native-only check and Linux build passed. Cross-checks
covered Windows GNU, macOS Arm, NetBSD and WebAssembly.

For each of two image configurations, the release sweep covered a million
malformed streams, 50,000 structured streams, 8,502,396 edit cuts, 50,907
recording cuts and the original 36,330 splits. The 100,000-seed self-replay
comparison found no differences after replay, a print, widening or cursor
restore followed by a print. Single-byte and whole-buffer delivery agreed on
100,000 mixed Unicode streams. Compared with the previous build, 4,792 of
their hashes changed. A build with only the pending-wrap correction reproduced
all 100,000 new hashes. The 3,944 clustered emoji width probes were unchanged.

Rozi's local check script passed 4,344 tests with ten ignored. With both
optional engines compiled, 3,777 library tests passed with five ignored,
and Clippy passed for all targets.

All nine [framework jobs](https://github.com/tui-lipan/tui-lipan/actions/runs/49617472381)
passed, including Native PTY, reconnect and image replay on macOS and Windows.

[Rozi CI](https://github.com/tui-lipan/rozi/actions/runs/49617823356) ran
`032c13b5`. Fourteen of fifteen jobs passed. The qualification commit pins
the framework at `72b364f` and sets the Native engine in
the real shell fixtures as well as in the library tests. The dedicated jobs
include backlog and layout replay on reattach and recovery on server restart.
The totals include tests shared by all engines.

| Native session job | Passed | Ignored |
|---|---:|---:|
| [Linux](https://github.com/tui-lipan/rozi/actions/runs/49617823356/job/152804552360) | 3,850 | 5 |
| [macOS](https://github.com/tui-lipan/rozi/actions/runs/49617823356/job/152804552199) | 3,825 | 5 |
| [Windows](https://github.com/tui-lipan/rozi/actions/runs/49617823356/job/152804552330) | 3,211 | 4 |

The separate localhost SSH job used the regular engine configuration. Desktop
pixel comparisons and performance measurements cover Linux only.

The [release criteria](../../native-terminal-readiness.md) still require
consistent paired latency. The [Rozi packaging check](https://github.com/tui-lipan/rozi/actions/runs/49617823356/job/152804552489)
cannot resolve
`terminal-native` in the published framework version 0.55.0. The Git pin used for qualification drops out
during packaging. A release must update both Rozi lockfiles against the
published framework and remove the temporary pin.
