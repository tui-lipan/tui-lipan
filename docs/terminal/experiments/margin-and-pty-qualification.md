# Can Native become the default on lipan-pty?

**Keep Native opt-in.** It led all 14 ingestion cases and six resize
measurements. Paced input under compilation exceeded the [release limit](../../native-terminal-readiness.md)
in six of ten rounds with both timing methods. The evidence leaves the
cause open. We also found differences from xterm that affect visible text.

We tested [tui-lipan dd8c038](https://github.com/tui-lipan/tui-lipan/commit/dd8c0381d3e0ddf2a0ef2c35a2a05bfedb132085)
with [Rozi ec1bcf0](https://github.com/tui-lipan/rozi/commit/ec1bcf0098f384a9f34b742df913927ee8a67c1b).
The candidate includes main through `d31c0e8`, lipan-pty 0.2.0 on Unix
and Windows, and lipan-vt 0.1.1. Rozi pins this framework revision.
All nine [framework jobs](https://github.com/tui-lipan/tui-lipan/actions/runs/49800633548)
and all three [Rozi jobs](https://github.com/tui-lipan/rozi/actions/runs/49804554206)
passed. The default engine remains Alacritty.

## Right-margin motion

On a two-column screen, print `ab`, send IND (`ESC D`), then print `X`.
The first row should contain `ab` and the second should contain ` X`.
Native used to advance twice. IND and RI (`ESC M`) now cancel a pending
wrap. The first different print in seeds 3434 and 88313 follows this
motion. That corrects the [previous interpretation](continuation-and-latency.md#which-reference-differences-changed).

Re-entering the alternate screen with DECSET 1049 clears its pending wrap.
Try `\x1b[?47hab\x1b[?1049hX` at width two. The X belongs in the last
column of the current row. On **first** entry, Native preserves the primary
cursor's deferred advance like Alacritty and Ghostty. xterm differs here.
The hidden primary screen retains its own wrap state.

The first fix broke replay. The writer used to print on an adjacent row
and index back to reproduce a pending wrap without repainting the margin.
That trick depends on the very bug we fixed. The final writer uses the
existing cursor-state restore sequence (DECRSPS) when repainting would
be unsafe. Both new regression tests live in
[streams.rs](https://github.com/tui-lipan/tui-lipan/blob/9ebf3c3d336835adc4c13b026de904a9fc45effe/crates/lipan-vt/tests/streams.rs). We tested matching
client and server revisions. Replay between these two experimental
encodings remains unverified.

## Independent comparison

The two 100,000-seed searches produced 116 viewport and 94 consensus
records in each feature configuration. Deduplication leaves 140 distinct
seeds, up from 81. Seeds 3434, 65028, 84717 and 88313 dropped out.
All 63 new reduced inputs contain reverse index.

We ran xterm 411 on a private Xvfb display. We read the viewport with
Media Copy and the cursor with DSR, normalized text to NFC, expanded tab
markers to blanks and ignored trailing padding and empty bottom rows.
Hidden cursors do not require a position match in the full comparison.
The tables compare visible text and cursor only.

| Engines agreeing with xterm | [All original seeds](margin-xterm.tsv) | New seeds | [Reduced new seeds](margin-min.tsv) |
|---|---:|---:|---:|
| All three | 68 | 7 | 2 |
| Native alone | 46 | 46 | 59 |
| Both references alone | 0 | 0 | 0 |
| None | 26 | 10 | 2 |

Replacing everything after RI in each reduced input with a single X
isolates the motion. [All 63 probes](margin-index-probes.tsv) agreed
with xterm on text and cursor. The ten new full streams with no match
also exercise other behavior.

- 29231, 29809, 35679 and 41202 reset 1049 on the primary screen. Native
  ignores a redundant reset. xterm can restore a saved cursor.
- 13657, 37570, 49414 and 64336 repeat a character after control sequences.
  Native retains the previous graphic where xterm declines to repeat it.
- 30075 and 97101 involve wide cells at the margin. Overwriting one half
  of an old wide glyph still differs in reduced seed 97101.

Of the ten previously unmatched xterm.js cases, 13218 and 95950 agree
with xterm after padding normalization. Two left the set. The others
involve redundant resets (36852, 55156, 81783), repeat state (47163,
69027) and an occupied last column (3854). Native can replace a character
with a spacer before wrapping a wide glyph where xterm retains that
character. The other ten older xterm mismatches also involve wide glyphs
and editing. Review these visible differences before promising parity.
The [sequences](margin-disagreements.tsv) include both xterm.js 6.0.0
comparisons, with and without hidden cursor handling. `in_267` indicates
membership in the historical record set.

## Key to client frame

We used the [previous Linux protocol](continuation-and-latency.md#can-the-latency-test-distinguish-engines)
with a 120 × 40 PTY, animations disabled, release Rozi with LTO off and
16 codegen units. Each session checked every echo after warm-up for
2,000 rapid keys, 2,000 keys with a 0.5 ms pause and 1,000 eight-key bursts.
Timing ends when the client emits the corresponding frame. It excludes
compositor and monitor delay. Ten concurrent rustc workers built lipan-vt
during loaded sessions.

Compute nearest-rank p99 within each session. The table shows medians
over ten rounds. In each round divide Native p99 by the lower of the
other two p99s, then take the median of those ratios. This explains why
the paired result differs from dividing the table medians. A miss means
a ratio above 1.10 under load or an idle p99 of at least 1 ms.

| [Rotating sessions](margin-latency.tsv), µs | Native | Alacritty | Ghostty | Direct PTY | Paired ratio | Misses |
|---|---:|---:|---:|---:|---:|---:|
| Idle rapid | 113 | 105 | 113 | 8 | 1.053 | 0/10 |
| Idle paced | 156 | 154 | 168 | 24 | 1.060 | 0/10 |
| Idle burst | 168 | 171 | 180 | 8 | 1.004 | 0/10 |
| Loaded rapid | 628 | 712 | 771 | 25 | 1.022 | 4/10 |
| Loaded paced | 1,128 | 1,066 | 1,177 | 210 | 1.151 | 6/10 |
| Loaded burst | 1,114 | 1,201 | 1,176 | 26 | 1.041 | 4/10 |

Keeping all three sessions open and [alternating every 100 observations](margin-blocks.tsv)
gave ratios of 1.112, 1.110 and 1.005 under load. Rapid missed in seven
rounds, paced in six and burst in two. We checked the median, p99 and
maximum from the raw samples for all 360 session and mode combinations,
including the [Native-only control](margin-control.tsv).

With Native in all three slots the same calculation produced 1.082,
1.047 and 1.341. The control failed eight of ten burst comparisons.
In a separate [60,000-observation trace](margin-scheduling.tsv), the
largest single thread's runnable wait exceeded half the elapsed time in
69 of the 80 slowest Native paced observations, 66 for Alacritty and 70
for Ghostty. Scheduler noise makes attribution difficult. We kept the
threshold and scheduling policy unchanged.

## Throughput and resize

[544 trials](margin-throughput.tsv) rotated the previous Native
(`5af58f0`), this candidate and both references over eight rounds.
We ran release binaries on CPU 5 of a Ryzen 7 9700X under Linux x86-64
with Rust 1.96.1, Alacritty 0.26.0 and Ghostty bindings 0.3.2.
Each used the same 120 × 40 framework adapter with images enabled.
Standalone rio-vt was outside this comparison.

| Median workload | Previous | Native | Alacritty | Ghostty |
|---|---:|---:|---:|---:|
| Plain 64 B, MiB/s | 683 | 710 | 137 | 32 |
| Plain 4 KiB, MiB/s | 1,669 | 1,675 | 177 | 589 |
| Mixed ANSI 64 B, MiB/s | 236 | 243 | 95 | 24 |
| Mixed ANSI 4 KiB, MiB/s | 449 | 455 | 137 | 134 |
| Synchronized frames 4 KiB, MiB/s | 1,653 | 1,626 | 178 | 372 |
| Clustered emoji 64 B, MiB/s | 132 | 124 | 80 | 10 |
| Distinct CJK narrowing, µs | 757 | 734 | 28,267 | 1,364 |
| Distinct CJK widening, µs | 384 | 383 | 14,792 | 983 |
| Saturated history narrowing, µs | 3,785 | 3,856 | 84,998 | 9,166 |
| Saturated history widening, µs | 1,141 | 1,147 | 37,293 | 3,261 |

Ingestion used 2,000 history slots. Resize used 50,000, with 10,000
lines of repeated or independently generated CJK and a separate saturated
stream of 350,000 lines. Narrowing from 120 columns to 72 and widening
preserved the full CJK text. The saturated test narrowed to 70 columns
and verified the retained suffix after widening. Saturated PSS deltas were 17.38 MiB on Native,
18.64 on Alacritty and 54.02 on Ghostty.

The short CRLF scanner now consumes the pair together. In [20 alternating
pairs with 64 MiB plain input](margin-extended.tsv), 64-byte reads trailed
the older `af4cf10` by 0.82% at the median paired change. The previous
double-digit loss did not recur. Two regressions against `5af58f0`
exceeded 5% in the main matrix. In [20 further pairs](margin-emoji.tsv),
scrolling went from 6.2% slower to 0.8% slower. Clustered emoji in
64-byte reads went from 6.4% slower to 4.75% slower. It lost all 20
pairs and remains a real cost.

## Recovery, platforms and packaging

- Both bare and image-enabled builds passed all 36,330 splits of the
  1,033 historical traces, one million malformed streams, 50,000 structured
  streams, 8,502,396 edit cuts and 50,907 recording cuts each. All 27
  recordings passed on each engine. Native self-replay matched over
  100,000 generated seeds and the historical traces, including subsequent
  input, resize and saved cursor restoration. All 22,680 selector
  continuation comparisons passed.
- In Linux Rozi, Vim, Neovim, less and nested tmux ran on each engine.
  Reconnect preserved the primary, styled alternate and bottom-edge
  selector cases. Five Native runs verified the exact retained suffix
  in both processes at one million truecolor lines and after each of
  20 more rollovers. Combined PSS changed by −4.50% at the median,
  ranging from −4.77% to +0.05% after warm-up.
- On Windows a fresh ConPTY no longer needs Rozi to discard the first
  cursor report. A replacement shell can legitimately clear the viewport.
  The live test holds the child open while checking ANSI, spans and PNG,
  then verifies the marker, exit status and next shell output in order.
  Linux, macOS and Windows ran the session and restoration checks.
  We did not measure desktop presentation.
- Local framework checks included build, formatting, lint, strict Clippy
  and rustdoc, 5,948 workspace tests with all features, 84 example tests,
  59 standalone tests and both explicit engine overrides. The workspace
  ignored 29 tests and examples ignored one. Rozi passed its repository
  checks, strict Clippy, a locked CLI build and a locked desktop check.

The package rehearsal exposed a version dependency. The published 0.55.0
macro lacks the expansion exports the new framework needs. The two
desktop crates at 0.6.0 still select the 0.55 series. A private staging
run using 0.56.0 as a placeholder for both framework and macro, with
both desktop manifests retargeted, passed offline checks of the extracted
framework and the final Rozi CLI and desktop sources with Native enabled.

Before releasing, publish lipan-vt first, then the matching macro and
framework, then compatible desktop-window and desktop crates. Replace
Rozi's qualification pins, regenerate both lockfiles and verify a single
framework version against the registry. This round published no packages.
