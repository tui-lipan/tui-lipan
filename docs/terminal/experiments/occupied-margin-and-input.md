# What happens when a wide glyph wraps over existing text?

**Native preserves the occupied margin.** A character that cannot fit
moves to the next row. If the last column already contains a letter
or the second half of a wide glyph, that content now survives copying,
reflow and reconnect. A genuinely empty margin still becomes wrap
padding, which disappears when the lines join.

We tested [tui-lipan ce1fd4c](https://github.com/tui-lipan/tui-lipan/commit/ce1fd4c5a0717b4ee3cb563ce185f01f24fbcdb5)
and [Rozi 9f052e4](https://github.com/tui-lipan/rozi/commit/9f052e4bdda04edae1a6505abed714728f4024e3)
against the [previous candidate](margin-and-pty-qualification.md)
(`dd8c038` and `ec1bcf0`). Both builds keep the existing engine selection.

The [input comparison](#key-to-client-frame) supports keeping Native
opt-in. Loaded burst p99 improved in nine of ten paired runs, while
the rotating-session test still missed the rapid and paced targets.

## A four-column reproducer

Print `abcX`, move back to column four with `CSI 4 G` and print `文!`.
The first line should still read `abcX`. After widening, the joined text
should be `abcX文!`. The old engine overwrote X with a spacer. With
`ab木` on the first line it could also split an existing glyph. During
replay, Native now hides only structural padding while it redraws a
character whose width might change after a variation selector.

The [standalone regression](https://github.com/tui-lipan/tui-lipan/blob/9ebf3c3d336835adc4c13b026de904a9fc45effe/crates/lipan-vt/tests/wide_margin.rs)
covers a one-row viewport, history, byte-at-a-time reads and resizing.
The [framework test](../../../src/widgets/terminal/screen/engine/differential_tests.rs)
also checks replay. This corrects the [earlier expectation for seed 25573](continuation-and-latency.md#which-reference-differences-changed).
Widening should yield `xyza中`. Seed 33803 still omits blank padding.

## Why the disagreement count rose

Two 100,000-seed searches found 401 viewport and 402 consensus records
on 492 distinct inputs, including all 140 previously flagged seeds. Both
feature configurations returned identical records. Alacritty and Ghostty
often discard the occupied cell. Fixing Native increased the number of
disagreements, so we replayed **both** Native revisions on the same
inputs against xterm 411 on a private Xvfb display.

| Visible text and cursor report match xterm | Previous Native | Candidate |
|---|---:|---:|
| [492 original inputs](occupied-original.tsv), default jump scrolling | 198 | 439 |
| Same original inputs, jump scrolling disabled with `+j` | 200 | 444 |
| [492 reduced inputs](occupied-reduced.tsv), `+j` | 163 | 480 |

The reduced row uses the consensus reduction when both searches flagged
the same input. For 18 seeds the viewport search produced a different
reduction. Native matched [all 18 additional reductions](occupied-extra.tsv)
with jump scrolling disabled, up from 11.

These are selected disagreement cases. The fractions do not estimate
compatibility on ordinary applications. Each trace ran on a four-row
screen with its recorded width. Compare the NFC-normalized viewport
with xterm Media Copy, treating tabs as blanks and trimming right padding
and empty bottom rows. Compare physical cursor replies using `CSI 6 n`
on both sides, including hidden cursors. The tables store one-based
coordinates. An earlier comparison used the displayed cursor, which can
sit on the first column of a wide glyph when the terminal reports its
second column. This explains why the counts differ from the earlier log.

With jump scrolling disabled, 246 original inputs gained agreement and
two lost it. With default scrolling, 245 gained and four lost it.
The two losses common to both modes contain REP after a control (21029)
and an alternate-screen switch with wrap pending (69705). The remaining
two default-only losses, 2048 and 69303, match with `+j`.

## Remaining differences

Of 48 unmatched originals with `+j`, seed 29687 matches with default
scrolling. We changed the relevant control sequences in each of the
other 47 and replayed those inputs in both programs. All 47 then matched.
The last column of the original-input table preserves these probes.
The differences below remain observable in the unmodified streams.

- 25 include a redundant reset of mode 1049 on the primary screen.
  Native ignores it so shell cleanup cannot move the prompt back to a
  saved cursor position. Two probes also remove REP.
- 20 more involve REP after a control. In [29 direct probes](occupied-repeat.tsv)
  all three integrated engines retain the last graphic. xterm repeats
  only with no intervening control. All twelve unmatched reduced inputs
  involve REP. We kept compatibility with existing color, mode and
  character-set changes.
- In seed 69705 the first switch to the alternate screen transfers a
  deferred wrap. Moving to the final column explicitly before the switch
  removes the difference. Native preserves the other engines' behavior.
- In 61231, disabling insert mode removes the difference. The integrated
  engines shift the input row only. xterm shifts text on the destination
  row when a wide character wraps.

## Rozi transport

A regression test caught three writes per keystroke on a writer that
could accept the whole frame. Rozi now sends frames up to 128 bytes,
including the header, in one write when possible. A writer accepting
only two bytes at a time gets the same wire bytes. We also removed an
intermediate decoder copy and a temporary set built on every presentation
acknowledgement. Queue ordering, partial writes and scheduling policy
remain unchanged.

## Key to client frame

**Keep Native opt-in under the existing [release criteria](../../native-terminal-readiness.md).**
Every Native session had a p99 below 1 ms. The rotating sessions still
missed the relative target for rapid and paced input under compilation.

We used the [previous protocol](margin-and-pty-qualification.md#key-to-client-frame)
on Linux with 120 × 40 PTYs and a release Rozi build with all three
engines, 16 codegen units and LTO off. Each session measured 2,000 rapid
keys, 2,000 keys with a 0.5 ms pause and 1,000 eight-key bursts after
warm-up. Each echo had to arrive in order. Ten rustc workers built
lipan-vt throughout the loaded sessions. Timing ended when the test reader saw the end of the
corresponding client frame, excluding display latency.

| [Rotating sessions](occupied-latency.tsv), median p99 in µs | Native | Alacritty | Ghostty | Direct PTY | Paired ratio | Misses |
|---|---:|---:|---:|---:|---:|---:|
| Idle rapid | 72 | 69 | 77 | 6 | 1.096 | 0/10 |
| Idle paced | 108 | 109 | 121 | 20 | 0.976 | 0/10 |
| Idle burst | 128 | 122 | 133 | 6 | 1.099 | 0/10 |
| Loaded rapid | 245 | 225 | 343 | 14 | 1.111 | 6/10 |
| Loaded paced | 372 | 438 | 384 | 41 | 1.223 | 6/10 |
| Loaded burst | 464 | 480 | 525 | 17 | 1.016 | 3/10 |

For each round, divide Native's nearest-rank p99 by the lower reference
p99 **in that round**. Report the median of those ten ratios. The idle
limit is 1 ms and the loaded limit is 1.10. For paced input under load,
Native's median paired ratio against Alacritty alone was 1.007 and
against Ghostty alone was 0.999. Selecting the faster reference separately
each round yielded 1.223, even though Native had the lowest median p99.

Three checks help interpret the miss.

- With [all three sessions open](occupied-blocks.tsv) and the engine
  order rotating every 100 observations, the loaded ratios were 0.980,
  0.948 and 1.086. Individual rounds missed once for rapid input, three
  times for paced input and five times for bursts.
- With [Native in all three slots](occupied-control.tsv), the ratios
  were 0.975, 1.196 and 1.156. Assigning each of the three slots in
  turn as the candidate independently in each round gives 59,049 possible
  assignments. On the same paced control data, 76.9% of assignments
  exceed 1.10. This describes the observed variation between identical
  engines. It cannot establish that the engines perform equally.
- In a [separate scheduling trace](occupied-scheduling.tsv) of 60,000
  observations, a single runnable thread waited for CPU for more than
  half the elapsed time in 63 of the 80 slowest paced Native observations.
  The corresponding counts were 63 for Alacritty and 65 for Ghostty.

### Did the transport changes help?

We also [paired the two Rozi versions](occupied-rozi-ab.tsv) with both
sessions running Native. We alternated the order of 100-observation blocks
over ten rounds. Loaded burst p99 improved in nine pairs. The median
of the ten paired changes was −23.68%. Ordinary typing did not show a
consistent improvement. These numbers include both framework and Rozi
changes. Comparing absolute times across separate campaigns would
overstate the benefit.

| Median p99 in µs | Previous | Candidate | Pairs faster |
|---|---:|---:|---:|
| Idle rapid | 78 | 76 | 7/10 |
| Idle paced | 119 | 119 | 5/10 |
| Idle burst | 141 | 144 | 4/10 |
| Loaded rapid | 388 | 400 | 5/10 |
| Loaded paced | 496 | 501 | 6/10 |
| Loaded burst | 664 | 508 | 9/10 |

## Throughput and retention

Native led the two integrated references on all 14 ingestion cases and
six resize measurements in [544 rotating trials](occupied-throughput.tsv).
We used the [same workloads and build settings](margin-and-pty-qualification.md#throughput-and-resize)
on CPU 5 of a Ryzen 7 9700X with Rust 1.96.1. Standalone rio-vt was
outside this comparison.

| Median workload | Previous | Native | Alacritty | Ghostty |
|---|---:|---:|---:|---:|
| Plain 64 B, MiB/s | 710 | 708 | 138 | 31 |
| Plain 4 KiB, MiB/s | 1,685 | 1,676 | 179 | 607 |
| Mixed ANSI 4 KiB, MiB/s | 456 | 446 | 133 | 131 |
| Clustered emoji 64 B, MiB/s | 124 | 127 | 82 | 10 |
| CJK 4 KiB, MiB/s | 533 | 505 | 110 | 384 |
| Accented Latin 4 KiB, MiB/s | 825 | 772 | 161 | 474 |
| Distinct CJK narrowing, µs | 776 | 749 | 28,149 | 1,410 |
| Distinct CJK widening, µs | 383 | 380 | 14,637 | 1,061 |
| Saturated history PSS delta, MiB | 17.43 | 17.40 | 18.55 | 53.81 |

Two losses against the previous build exceeded 5%. In [20 additional
pairs](occupied-regress.tsv) with 4 KiB reads, CJK lost 4.68% and
accented Latin lost 6.14% at the median paired change. Both lost all
20 pairs. The Latin test used 16 MiB and the CJK generator kept its fixed
45,000 lines. Neither workload isolates a wide wrap over occupied text.
The cause remains open.

## Validation

- All nine [framework jobs](https://github.com/tui-lipan/tui-lipan/actions/runs/49813203633)
  and all three [Rozi jobs](https://github.com/tui-lipan/rozi/actions/runs/49813353771)
  passed, including Windows ConPTY and macOS PTY sessions. Local checks
  passed for build, formatting, lint, strict Clippy and rustdoc. The
  workspace passed 5,949 tests with 29 ignored. Examples passed 84 with
  one ignored. The standalone crate passed 60 tests. Each explicit
  engine override passed 5,020 tests. Rozi passed 4,344 tests, a locked
  CLI build and the desktop check.
- Each of the bare and media configurations passed 36,330 historical
  splits, one million malformed streams, 50,000 structured Unicode
  streams, 8,502,396 edit cuts and 50,907 recording cuts. All 27
  recordings passed on each engine. Native self-replay matched on
  100,000 seeds, the 1,033 historical traces and 22,680 selector
  comparisons in each configuration.
- Live Linux sessions exercised Vim, Neovim, less and nested tmux on
  all three engines. After shrinking, less needed another G to return
  to the end on every engine. Native preserved the underlined final
  letter and wide pair across detach and reattach. Client and server
  also agreed after a variation selector changed the width of the
  wrapped glyph. Desktop pixels were outside this round.
- Five Native sessions each retained the expected 50,000-line history
  suffix in client and server after one million truecolor lines and
  after each of 20 further rollovers. The median change in combined
  PSS was −4.29%. The highest sample was 0.61% above warm-up.
