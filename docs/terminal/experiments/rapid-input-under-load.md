# Does Native slow down rapid typing during compilation?

**The larger rapid-input comparison cleared the 10% margin.** Native's
median paired p99 was 0.45% higher than Alacritty's and 8.3% lower
than Ghostty's. On slow keys, the measured emulator calls used a
median 1.7% of the response time. We found no reason to change the
emulator, transport ordering or process priorities.

The [previous qualification](unicode-rows-and-latency.md#adaptive-build)
cleared five of six loaded comparisons. Rapid typing against Alacritty
was inconclusive. This follow-up isolates that question. It keeps the
original result intact. It does not certify the full
[default-engine gate](../../native-terminal-readiness.md#paired-latency-gate).
Native remains opt-in.

## Rapid typing under compilation

We used the same Linux x86-64 Rozi release binary as the earlier run,
[tui-lipan 849ffe5](https://github.com/tui-lipan/tui-lipan/commit/849ffe59037a1caf44cbcc5eb7bbd3961543a14a)
and [Rozi 02fdccf](https://github.com/tui-lipan/rozi/commit/02fdccf7cf5939db7f82b7373a34fef80f8f20bc).
Ten workers compiled lipan-vt continuously on a Ryzen 7 9700X.
Before collecting data we fixed the sample size at 192 fresh rounds,
four times the original number. We kept [every round](rapid-input.tsv)
and evaluated this dataset separately.

Each round launched Native (N), a second Native control (C), Alacritty
(A) and Ghostty (G) in private 120 × 40 sessions. We used each launch
order eight times, shuffled with seed 652171. After 80 warm-up keys
per session we rotated 100-key blocks for 2,000 rapid inputs per slot.
The child checked input order. The driver verified each echo through
the end of its frame. We recomputed the session summaries from all
1,536,000 measurements.

| Median session statistic | Native | Alacritty | Ghostty | Second Native |
|---|---:|---:|---:|---:|
| p50, µs | 115 | 116 | 134 | 113 |
| p95, µs | 236 | 230 | 264 | 228 |
| p99, µs | 657 | 631 | 700 | 649 |
| Total responses over 1 ms out of 384,000 | 3,560 | 3,735 | 3,839 | 3,413 |

The 1 ms absolute limit applies at idle. Under compilation we used
the [same comparison function](../../../scripts/terminal_latency.py)
on the 192 paired p99 ratios. Its one-sided upper bound is the 108th
smallest ratio. We needed at least 108 rounds within the margin against
each reference. We also checked the designated candidate against the
second Native slot.

| Comparison | Median | Upper bound | Rounds within 1.10 |
|---|---:|---:|---:|
| Native / Alacritty | 1.005 | 1.047 | 133/192 |
| Native / Ghostty | 0.917 | 0.954 | 144/192 |
| Native / second Native | 1.004 | 1.053 | 119/192 |
| Second Native / Native | 0.996 | 1.051 | 123/192 |

### Did the host change during the run?

Yes. The [median session p99](rapid-input.tsv) moved together across
engines. The correlation between Native and Alacritty p99 was 0.91.
One quarter even put two identical Native slots more than 10% apart.

| Consecutive rounds | Native p99, µs | Native / Alacritty | Native / Ghostty | Native / second Native |
|---|---:|---:|---:|---:|
| 1–48 | 789 | 0.985 | 0.917 | 0.945 |
| 49–96 | 857 | 1.010 | 0.967 | 1.116 |
| 97–144 | 659 | 0.960 | 0.986 | 0.926 |
| 145–192 | 460 | 1.062 | 0.878 | 1.000 |

The correlation between successive Native session p99s was 0.53.
For successive Native / Alacritty ratios it was −0.09. As an
exploratory check, we resampled circular blocks of 6, 12 and 24
consecutive rounds with replacement, 10,000 samples per length.
Across the three lengths, the 95th percentile of the resampled median
ratio stayed at or below 1.047 against Alacritty, 0.963 against
Ghostty and 1.055 against the control. This check supports the
paired result even with nearby rounds kept together.

## Where the slow keys spent their time

### Trace processing and scheduling separately

The terminal receives output after the child has read the key. We
recorded child read and write times and matched them to the driver's
input and completed frame using the same Linux monotonic clock. A
diagnostic build also measured wall time and thread CPU time inside
`TerminalScreen::process_bytes` and `render_snapshot` on both sides.
We summed CPU time for calls starting inside each observation. The CPU
share is the median of per-key ratios.

Each engine ran six 2,000-key sessions for each combination of probes.
We rotated launch order and kept the 20 slowest keys from **each**
session. All 360 slow responses in the fully traced sessions contained
both a client feed and a server feed.

| Slowest 1% with both probes | Native | Alacritty | Ghostty |
|---|---:|---:|---:|
| Median complete response, µs | 1,039 | 1,029 | 1,197 |
| Median feed and snapshot CPU, µs | 18.4 | 19.5 | 39.4 |
| Median CPU share | 1.69% | 1.77% | 3.28% |
| One runnable thread waited over half the response | 104/120 | 98/120 | 93/120 |
| Wait exceeded the measurement window, excluded from the count above | 2 | 6 | 4 |

[CPU and wait samples](rapid-stages.tsv) show how little of the slow
response Native could recover by optimizing the two measured methods.
The [four probe combinations](rapid-probes.tsv) also expose the cost
of tracing. Native's median session p99 went from 451 µs without either
probe to 507 µs with method timing alone, 587 µs with scheduling counters
alone and 795 µs with both. Scheduling counters alone still found a
single wait over half the response time in 100 of 120 slow Native keys.

The columns in `rapid-probes.tsv` after `p99_us` describe each
session's slowest 20 keys. The probe codes are `q` for the release
binary, `p` for method timing, `s` for scheduler counters and
`b` for both. All four include child timestamps.

### Should key input bypass the writer?

**Deferred.** In 29 of the 104 Native cases above, the thread with
the largest wait had a client name beginning with `tui-lipan-cmd-w`.
Of those, 17 spent most of the response before the child read and 12
after the child wrote. Linux thread names can be inherited. A name
alone cannot identify which side of the socket was active.

[Rozi's client](https://github.com/tui-lipan/rozi/blob/02fdccf7cf5939db7f82b7373a34fef80f8f20bc/src/session/client.rs)
queues input with control messages and writes them on one thread. An
empty queue can still have a write in progress. A direct socket write
would have to preserve ordering and handle partial writes without
blocking the UI. Revisit this if per-thread socket traces show a
repeatable cost on the writer. We kept the transport unchanged.

## Does separating the compiler workers help?

**Yes, with a compilation cost.** We changed CPU affinity only for
new test processes. The release binary, worker count and engine
settings stayed fixed. This host has eight physical cores with two
hardware threads each. We [rotated three conditions](rapid-placement.tsv)
through all six orders with three matching rounds per condition per
order. Each round had 2,000 rapid inputs per slot. The compiler column
is the median of the six windows' median invocation times.

| CPU placement | Native p99, µs | Alacritty p99, µs | Ghostty p99, µs | Second Native p99, µs | Compiler, s |
|---|---:|---:|---:|---:|---:|
| Unrestricted (`free`) | 455 | 438 | 486 | 432 | 5.49 |
| Compilers on six cores (`leave`) | 246 | 249 | 276 | 247 | 6.16 |
| Also pin Rozi and the driver to the other two (`split`) | 232 | 235 | 257 | 232 | 6.15 |

Restricting only the compiler workers lowered Native p99 in all 18
pairs. The median paired reduction was 47.9%. Alacritty improved in
18 pairs and Ghostty in 17. Compiler invocations took 12.4% longer
at the median paired change. These were repeated optimized builds of
lipan-vt, so the cost for a whole workspace build remains unverified.

For a local experiment on a Linux machine with this exact topology,
inspect `lscpu -e=CPU,CORE` first. On this host the logical CPU pairs
6/14 and 7/15 shared physical cores. We excluded them from each
compiler's allowed set with `taskset -c 0-5,8-13`. The equivalent
placement for a single build is `taskset -c 0-5,8-13 cargo build`.
Choose the CPU list for the actual host. Rozi and tui-lipan leave the
user's scheduler settings alone.

## Measurement pitfalls

- End-to-end timing stops at the frame containing the echo. Network
  delay, compositor work and display refresh are outside this test.
- Linux `schedstat` measures accumulated run queue time. Reading it
  before and after each key brackets a slightly wider interval than
  timing the key itself. The largest wait is evidence of contention.
  Thread waits can overlap and some work can be unrelated to the key.
- The diagnostic build records to private files. Its absolute timings
  do not enter the release comparison. CPU time covers terminal feeds
  and snapshots only. It excludes other UI and transport work.
- Check the ratio within each round before taking a median. Dividing
  two medians can give a different result. Adjacent rounds may share
  host load. A confidence bound assumes stable, independent rounds.
- This is a Linux rapid-input investigation. It leaves the earlier
  paced, burst and cross-platform checks in their original campaign.
