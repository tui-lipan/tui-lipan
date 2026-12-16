# Does an unfinished Unicode character survive reconnect?

**Yes, on [5af58f0](https://github.com/tui-lipan/tui-lipan/commit/5af58f0fd549b4b5a706385797de2b58732adec8).**
Native recovered the hidden character on both screens in a live Rozi session.
Keep Native opt-in. It led both integrated references on all 14 ingestion
cases and six resize timings, but rapid input under compilation still missed
the [release target](../../native-terminal-readiness.md). Running Native in
all three slots exposed how much this comparison varies between sessions.

## Restoring a character that can still shrink

The [previous reproducer](default-engine-qualification.md#what-still-loses-text)
writes `abcd`, homes the cursor and prints ⚡ with clustering enabled.
The glyph occupies two columns. U+FE0E in the next read requests text
presentation, making the glyph one column wide. The original screen and
a reattached client now both show `⚡︎bcd`. The client used to lose the `b`.

Native temporarily exposes the displaced cells during replay, then prints
the base character with its original pen. If the glyph provisionally
scrolled a row into history, both split writers return `Ok(false)` without
writing. Use [full replay](../../widgets/terminal.md#viewport-first-replay-and-binary-history-snapshots)
so the client can recover that row. Native holds back one eviction notice
until the scroll becomes definite. A selector can undo it, a subsequent
print can commit it and a resize can commit it without another read.

The screen tests cover the original case, insert mode, disabled wrapping,
zero and saturated history, pen and hyperlink changes and byte-at-a-time restoration.
A separate sweep checked 7,560 setups at three points each, immediately
after replay, after U+FE0E and after a following `!`. All 22,680 text and
frame comparisons matched. The sweep used 1, 2 and 4 rows, 1–4 and 8 columns,
and history limits of 0, 1 and 6. It also checked that exporting twice
left the source frame and stream unchanged.

In [Rozi 6ddefe0](https://github.com/tui-lipan/rozi/commit/6ddefe0c63f6773cb81e81aad4898bdafe31a409),
the child stopped after the wide base. We detached the client, attached
again, then sent the selector. Server and client rows and cursors matched
before detach, after attach and after the selector in all three cases.
The primary and styled alternate screens recovered the letter. At the
bottom right, the first row returned when the provisional scroll reversed.

## Which reference differences changed?

On a two-column screen, `ab` followed by LF and `X` should leave `ab`
above ` X`. Native used to wrap again after LF. LF, VT and FF now
cancel the deferred wrap and preserve the column in normal line-feed mode.
This matches [xterm's index dispatch](https://github.com/ThomasDickey/xterm-snapshots/blob/master/charproc.c#L3590-L3601)
and [cursor motion](https://github.com/ThomasDickey/xterm-snapshots/blob/master/cursor.c#L234-L296).

The 100,000-seed comparison went from 125 records over 86 seeds to 117
over 81. Both feature sets produced identical records. Nine observations
disappeared across seeds 9328, 12908, 22197, 43910, 46854 and 71413.
The new observation, 51385, preserves a tab marker where both references
store a blank. The displayed cells and cursor agree. Copied text can differ.

For seeds 25573 and 33803, the last column holds padding before a wrapped
wide glyph. Native excludes this padding from copied text. The regression
test overwrites half of an earlier wide glyph, replays the result and
widens the screen. At this revision the expected strings
were `xyz中` and `文文猫猫B`. The [occupied margin fix](occupied-margin-and-input.md#a-four-column-reproducer)
corrects the first result to `xyza中` after verification with xterm.

The [original and reduced inputs](continuation-disagreements.tsv) include
two xterm.js 6.0.0 comparisons with Unicode 11. Both map tab markers to
blanks and clamp a pending advance to the margin. The first repeats the
[earlier comparison](default-engine-qualification.md#engine-comparisons).
The second also maps a hidden xterm.js cursor to the harness's hidden
cursor sentinel. Counting each original seed once gives the following.

| Visible text and cursor agree with xterm.js | Earlier method | Hidden cursor handled |
|---|---:|---:|
| All three engines | 42 | 46 |
| Native only | 19 | 21 |
| Alacritty and Ghostty only | 2 | 4 |
| None | 18 | 10 |

**Correction after independent testing.** The original analysis attributed
seeds 3434 and 88313 to deleting or erasing cells. Stepping through them
in xterm located the first different print after a vertical index.
The [next qualification](margin-and-pty-qualification.md#right-margin-motion)
covers the fix and tests the ten unmatched inputs. These comparisons
cannot decide history, style or reply semantics.

## Throughput and the small-read regression

The [544 trials](continuation-throughput.tsv) use the
[previous method](default-engine-qualification.md#throughput-and-resize)
on a Ryzen 7 9700X, Linux x86-64, CPU 5 and Rust 1.96.1 release builds.
Rotate previous Native (`af4cf10`), Native, Alacritty 0.26.0 and Ghostty
bindings 0.3.2 for eight rounds. Use the same 120 × 40 framework adapter
with images enabled and 2,000 history slots for ingestion. Standalone
rio-vt was outside this comparison.

| Median MiB/s | Previous Native | Native | Alacritty | Ghostty |
|---|---:|---:|---:|---:|
| Plain, 64 B | 706 | 668 | 137 | 31 |
| Plain, 4 KiB | 1,669 | 1,707 | 176 | 599 |
| Mixed ANSI, 4 KiB | 440 | 451 | 134 | 132 |
| Neovim, 4 KiB | 449 | 463 | 166 | 166 |
| Synchronized frames, 4 KiB | 1,481 | 1,634 | 177 | 380 |
| Clustered emoji, 64 B | 126 | 129 | 78 | 10 |

Synchronized output gained 10.3%. The scanner skips ordinary text and
style changes in long frames while retaining split and combined resets.
Every trial improved. The Neovim gain of 3.1% was less consistent.

| Median ms, narrow / widen | Native | Alacritty | Ghostty |
|---|---:|---:|---:|
| Repeated CJK | 0.55 / 0.39 | 29.04 / 15.23 | 1.44 / 0.97 |
| Distinct CJK | 0.81 / 0.39 | 29.43 / 15.35 | 1.41 / 0.97 |
| Saturated truecolor | 3.90 / 1.25 | 87.07 / 37.74 | 9.12 / 3.38 |

All CJK trials preserved full text. The saturated run retained the
expected suffix after narrowing and widening. Median PSS growth at
350,000 lines was 17.43 MiB for Native, 18.67 for Alacritty and 53.85
for Ghostty.

Scroll and export times rose 7.3% and 5.3% respectively. In
[20 additional alternating pairs](continuation-extended.tsv), median
paired changes were −3.7% and +0.8%. The 64-byte plain-read penalty held
in every pair with the input extended from 4 to 64 MiB. The median paired
drop was 11.8%.

A [separate experiment](continuation-rotation.tsv) rotated the oldest
slot for patched rows in a saturated ring. In nine rounds of the longer
16 MiB plain workload, this raised 64-byte throughput from 609 to 677 MiB/s.
It also reduced clustered emoji throughput from 204 to 192 MiB/s and
synchronized output from 1,674 to 1,599 MiB/s. The patch stayed out.
The file labels `fixed-int`, `scan2` and `rotate` mean previous Native,
this candidate and the prototype respectively.

## Can the latency test distinguish engines?

Use the [same client-frame measurement](default-engine-qualification.md#input-through-a-live-rozi-client-and-server)
on Linux in isolated 120 × 40 PTYs, with animations disabled. Build Rozi
in release mode with all three engines, LTO disabled and 16 codegen units.
Rotate three fresh sessions per round for ten rounds. Each session measures
2,000 rapid keys, 2,000 paced keys and 1,000 eight-key bursts after warm-up.
The echo child verifies every byte. Each observation ends when the client
finishes emitting the frame containing that echo. Display latency is outside
this measurement.

Ten concurrent rustc workers compiled lipan-vt throughout the loaded sessions.
Compute nearest-rank p99 per session, then the median across sessions. Divide
each Native p99 by the faster reference p99 **in its own round**. Report the
median of those ten ratios and count ratios above 1.10. See the
[session results](continuation-latency.tsv).

| Median session p99, µs | Native | Alacritty | Ghostty | Direct PTY | Paired ratio | Misses |
|---|---:|---:|---:|---:|---:|---:|
| Idle rapid | 102 | 100 | 114 | 8 | 0.994 | 2/10 |
| Idle paced | 143 | 144 | 157 | 22 | 0.999 | 0/10 |
| Idle burst | 169 | 171 | 181 | 8 | 0.975 | 1/10 |
| Loaded rapid | 733 | 875 | 707 | 40 | 1.113 | 5/10 |
| Loaded paced | 1,215 | 1,291 | 1,139 | 285 | 1.057 | 4/10 |
| Loaded burst | 1,210 | 1,249 | 1,355 | 47 | 1.047 | 3/10 |

Every Native idle session stayed below 1 ms. The rapid median under load
looks close to Ghostty, but the paired ratio exceeded 1.10. The direct PTY
control closed its descriptor before waiting for the eighth loaded child to
exit. We retained the first seven complete controls and ran three more
after changing the teardown order. All Rozi trials completed independently.

In a [second loaded run](continuation-control.tsv), all three slots used
Native. The first slot missed against the faster of the others in six rapid,
five paced and three burst rounds. Median paired ratios were 1.252, 1.091
and 1.084 respectively. Choosing the faster of two noisy measurements can
produce misses even for identical code. This control does not rule out a
real engine difference. Keep the gate and report the control alongside it.

A separate [60,000-observation trace](continuation-scheduling.tsv)
timestamped child reads and writes and sampled Linux thread CPU and runnable
wait counters on both sides, the child and the driver. Among the slowest
1% per engine and input type, at least one thread accumulated runnable
wait exceeding half the measured wall time in 178/200 Native observations,
181/200 Alacritty and 189/200 Ghostty. Sampling brackets the timed interval
and waits can overlap. A waiting thread may be unrelated to the critical
path. The data support investigating host scheduling before changing PTY
batching or adding engine-specific priorities. Neither policy changed.

## Validation and release order

- All-feature workspace tests passed with 5,927 successes and 29 ignored.
  Examples had 84 successes and one ignored. Standalone lipan-vt passed
  57 tests. Both explicit engine overrides passed 5,009 library tests each.
- With and without images, each release run passed 1,033 historical traces
  at 36,330 splits, 8,502,396 edit cuts, 50,907 recording cuts, one million
  malformed streams and 50,000 structured Unicode streams. Self-replay
  matched on 100,000 seeds and the historical corpus immediately, after
  printing, after widening and after restoring the cursor and printing.
- All three engines passed the 27 recordings and live Vim, Neovim, less
  and nested tmux checks. After shrinking less, both alone and inside tmux,
  every engine needed another `G` to show the last line.
- Five live Native sessions each emitted two million numbered truecolor
  lines. Full captures at one million lines and after each of 20 further
  rollovers verified the retained suffix in both client and server. Combined
  PSS changed by a median −4.58% from first to last capture, ranging from
  −4.95% to +0.41%.
- [Framework CI](https://github.com/tui-lipan/tui-lipan/actions/runs/49788584138)
  passed all nine jobs. GitHub could not allocate a macOS runner on the
  first attempt. Only the unstarted job needed another dispatch.
- [Rozi CI](https://github.com/tui-lipan/rozi/actions/runs/49788627120)
  passed the Native library, doctor, session and restoration jobs on Linux,
  macOS and Windows. The desktop lockfile built with `cargo check --locked`
  on Linux. These tests do not establish GUI presentation performance.

The framework pins lipan-vt 0.1.1. A clean framework copy with the workspace
path removed passed `cargo check --lib --features terminal-rust` using the
extracted 0.1.1 package as a local registry override. The published 0.1.0
lacks the replay methods. After release approval, publish lipan-vt first,
verify the registry build, then release the framework. Replace Rozi's
qualification pins in both manifests with the released framework, refresh
both locks and qualify the packaged client and server together. No package
was published during this experiment.
