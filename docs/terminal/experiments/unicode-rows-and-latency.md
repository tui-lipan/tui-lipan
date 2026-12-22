# When should Native expand a Unicode row?

**Native led Alacritty and Ghostty in all 14 ingestion cases and all six
resize measurements.** Compared with the [previous candidate](occupied-margin-and-input.md)
(`ce1fd4c`), CJK throughput rose 50% and accented Latin rose 65%. Reading
the viewport after every input chunk changes how much work we can save.

We tested [tui-lipan 849ffe5](https://github.com/tui-lipan/tui-lipan/commit/849ffe59037a1caf44cbcc5eb7bbd3961543a14a)
and [Rozi 02fdccf](https://github.com/tui-lipan/rozi/commit/02fdccf7cf5939db7f82b7373a34fef80f8f20bc).
Rozi only changed the framework revision. Engine selection stayed unchanged.

## From input to a visible row

A small read can leave a complete Unicode row in the viewport just long
enough for the next read to scroll it into history. Profiling showed work
expanding that row into cells and clearing them again. The grid already
had the encoded text it needed for history.

We [first deferred expansion](unicode-deferred.tsv) until a reader or
editor needed the cells. This worked for streams, but cost 44% more time
on CJK when reading every chunk. Materializing a second cell buffer on
every read wasted the buffer we already had.

The [adaptive version](unicode-views.tsv) remembers whether a caller read
a live row. If so, the next batch expands visible Unicode rows directly
into recycled cells. Otherwise they can stay encoded. Cursor motion still
checks both halves of a wide glyph. The regression test
`batched_unicode_survives_cursor_motion_editing_and_reflow` covers both
policies with and without a read before editing.

| Viewport read interval | CJK, deferred | CJK, adaptive | Latin, deferred | Latin, adaptive |
|---|---:|---:|---:|---:|
| Every 4 KiB chunk | +44.1% | −3.1% | +43.3% | −2.6% |
| Every 16 chunks | −33.5% | −31.5% | −35.1% | −32.3% |
| Every 128 chunks | −37.9% | −37.8% | −40.5% | −39.7% |

These are median paired changes in elapsed time against `ce1fd4c`.
Each prototype ran 12 alternating pairs per case in standalone lipan-vt
with 45,000 numbered rows, a 120 × 40 grid and 2,000 history lines.
Each viewport read requested cells for every visible row and hashed
the first two cells' characters and attributes. The digest also included
the final text outside the timed interval. All paired digests matched.
This measures access to cells, excluding drawing and presentation.

## Integrated engine comparison

The [544 trials](unicode-throughput.tsv) used the
[previous method](margin-and-pty-qualification.md#throughput-and-resize)
with eight rotating rounds on CPU 5 of a Ryzen 7 9700X, Linux x86-64,
Rust 1.96.1, Alacritty 0.26.0 and Ghostty bindings 0.3.2. Each engine
ran behind the same 120 × 40 framework adapter with images enabled.
This comparison excludes standalone rio-vt.

| Median ingestion, MiB/s | Previous | Native | Alacritty | Ghostty |
|---|---:|---:|---:|---:|
| Plain 64 B | 700 | 708 | 128 | 31 |
| Plain 4 KiB | 1,668 | 1,716 | 162 | 601 |
| Mixed ANSI 64 B | 228 | 237 | 93 | 24 |
| Mixed ANSI 4 KiB | 436 | 449 | 129 | 130 |
| Neovim 4 KiB | 485 | 488 | 167 | 158 |
| btop 4 KiB | 318 | 317 | 171 | 158 |
| Frames 4 KiB | 1,704 | 1,710 | 169 | 380 |
| Synchronized frames 4 KiB | 1,633 | 1,603 | 166 | 372 |
| Numbered CJK 4 KiB | 505 | 757 | 110 | 371 |
| Clustered emoji 4 KiB | 205 | 202 | 101 | 59 |
| Clustered emoji 64 B | 127 | 128 | 80 | 10 |
| Emoji 64 KiB | 2,623 | 2,714 | 134 | 329 |
| Distinct truecolor 4 KiB | 701 | 686 | 181 | 149 |
| Accented Latin 4 KiB | 771 | 1,270 | 155 | 493 |

The timer covers ingestion only. We checked the byte count, history
length and exported text length against previous Native after the run.
For CJK the input had 45,000 numbered lines. The Latin generator repeated
a single line to fill 4 MiB. Both used 2,000 history rows.

| Median lifecycle measurement | Previous | Native | Alacritty | Ghostty |
|---|---:|---:|---:|---:|
| Repeated CJK narrow, µs | 558 | 532 | 28,449 | 1,499 |
| Repeated CJK widen, µs | 395 | 391 | 14,500 | 1,154 |
| Distinct CJK narrow, µs | 770 | 753 | 28,279 | 1,540 |
| Distinct CJK widen, µs | 379 | 379 | 14,990 | 1,177 |
| Saturated history narrow, µs | 3,717 | 3,679 | 86,772 | 9,208 |
| Saturated history widen, µs | 1,047 | 1,060 | 37,291 | 3,458 |
| 100 scroll snapshots, µs | 582 | 601 | 1,932 | 5,257 |
| Export, µs | 4,558 | 4,773 | 43,584 | 84,826 |
| Restore, µs | 10,085 | 10,138 | 40,212 | 18,746 |
| Saturated history PSS delta, MiB | 17.39 | 17.48 | 18.55 | 54.04 |

The 10,000-line CJK cases narrowed to 72 columns and widened back to
120. Exported text matched after resize. The saturated test fed 350,000
truecolor lines into a 50,000-line history, checked the expected suffix,
restored the export and resized through 70 columns. The largest slowdown
against previous Native was export at 4.7%. Scroll snapshots took 3.3%
longer. No median slowdown passed the 5% investigation threshold.

## Input latency

We set the [paired latency gate](../../native-terminal-readiness.md#paired-latency-gate)
before the first run. The older statistic divided by the faster observed
reference in each round. The identity of that reference can alternate
just from noise. We now test the same 10% margin against **both**
engines separately and require all six comparisons to pass.

We used a release Rozi build with `native-engine,ghostty-engine`, LTO
disabled, 16 codegen units and animations off. Each of 12 idle and 48
loaded rounds opened four private 120 × 40 sessions, including a second
Native as a control. Ten workers repeatedly compiled lipan-vt with
`rustc -Copt-level=3 -Ccodegen-units=1` during the loaded runs. We also
ran a direct PTY echo ten times per condition.

We checked each echo and timed input through the end of the client
frame containing the response. This excludes network and display time.
We recomputed every summary from 1.2 million timed observations per
build. The uncertainty calculation uses the 48 loaded rounds. It assumes
the rounds are independent and host conditions remain stable. Keys in
a session share the same processes and scheduling conditions.

The [first version](unicode-latency-deferred.tsv) passed five of six
comparisons. Burst latency against Alacritty was inconclusive with a
median ratio of 1.100 and upper bound of 1.166. We replaced that
version after the read-every-chunk slowdown. The two runs stay separate.

### Adaptive build

**Keep Native opt-in.** The [final run](unicode-latency.tsv) cleared
the idle guard and five of six comparisons under load. Rapid typing
against Alacritty was inconclusive. The highest idle p99 across either
Native slot was 244 µs, below the 1 ms limit.

| Median session p99, µs | Native | Alacritty | Ghostty | Second Native | Direct PTY |
|---|---:|---:|---:|---:|---:|
| Idle rapid | 95 | 97 | 107 | 95 | 6 |
| Idle paced | 144 | 143 | 158 | 146 | 20 |
| Idle eight-key burst | 164 | 160 | 175 | 160 | 6 |
| Loaded rapid | 506 | 444 | 482 | 479 | 18 |
| Loaded paced | 584 | 615 | 658 | 589 | 74 |
| Loaded eight-key burst | 730 | 688 | 772 | 675 | 20 |

The next table divides the p99s **within each round** before taking
the median. Dividing the two columns above can give a different result.
The one-sided bounds use different tail probabilities for promotion
and for flagging regressions.

| Loaded input | Reference | Median ratio | Lower | Upper | Result |
|---|---|---:|---:|---:|---|
| Rapid | Alacritty | 1.087 | 0.967 | 1.164 | Inconclusive |
| Rapid | Ghostty | 0.913 | 0.862 | 1.059 | Pass |
| Paced | Alacritty | 0.957 | 0.887 | 1.051 | Pass |
| Paced | Ghostty | 0.920 | 0.810 | 0.985 | Pass |
| Burst | Alacritty | 1.038 | 0.946 | 1.077 | Pass |
| Burst | Ghostty | 0.984 | 0.900 | 1.093 | Pass |
| Rapid | Second Native | 1.037 | 0.976 | 1.099 | Pass |
| Paced | Second Native | 0.985 | 0.895 | 1.033 | Pass |
| Burst | Second Native | 1.024 | 0.923 | 1.185 | Inconclusive |

The control also had a wide burst bound. Artificially increasing
candidate p99 by 30% against that control flagged all three modes as
regressions. Applying the old fastest-per-round statistic to these
same rounds gave 1.140 rapid, 1.036 paced and 1.099 burst.

In an exploratory look at rapid typing, the candidate cleared 1.10
in 25 of 48 pairs against Alacritty. It needed 31. The second Native
session cleared 28, with a median ratio of 1.013. The candidate's
paired ratio rose from 0.988 at p50 to 1.024 at p95 and 1.087 at p99.
In 96,000 rapid inputs per slot, 315 took over 1 ms on Native, 293 on
the control, 250 on Alacritty and 340 on Ghostty. The first key of
each 100-key block accounted for 110 of Native's 960 slowest responses
(top 20 per round), against 115 for Alacritty. Keep those responses
in the result. A follow-up should trace wake-up time and emulator CPU
time separately on those same slow inputs.

### How sensitive is the gate?

We used ten [previous all-Native triples](occupied-control.tsv) to
[simulate 10,000 experiments per mode and factor](unicode-controls.tsv).
Each round resampled one complete triple with replacement and shuffled
its labels. We used the first ten rounds for the old rule and all 48
for the new rule. This compares the two protocols including their
different sample sizes.

With identical builds, the earlier rule missed in 61–76% of simulated
experiments. The new rule called zero regressions, but returned
inconclusive in 64–78%. After multiplying the candidate p99 by 1.30,
none passed. The new rule detected a regression in 40% of rapid, 97%
of paced and 72% of burst experiments. The rest were inconclusive.
These are sensitivity checks on a small historical sample. The observed
rates do not guarantee the same behavior on other hosts.

The [collector](https://github.com/tui-lipan/tui-lipan/blob/eb4ac549d760b0c0d6cbb807ada11595c519abad/scripts/measure_terminal_latency.py) passed a
one-round smoke test. The full runs used the lab harness, which starts
the next mode's warm-up as each slot finishes its last block. The
collector warms all four slots at the start of each mode. Both use the
same block order, sample counts and response checks. The
[analyzer](../../../scripts/terminal_latency.py) evaluated both full runs.

## Validation

- Local build, formatting, lint, strict Clippy and rustdoc passed.
  The workspace passed 5,950 tests with 29 ignored. Examples passed
  84 with one ignored. Standalone lipan-vt passed 61. Each Native and
  Ghostty override passed 5,020. The Native-only terminal configuration
  with images and serialization passed 914.
- Rozi's parallel library run passed 3,774 tests and hit Linux
  `ETXTBSY` executing a freshly copied shell in
  `replaced_executable_keeps_its_original_name`. That test passed
  alone. The 569 binary and integration tests passed, as did doctests,
  the CLI build, desktop check and strict Clippy.
- Bare and media configurations each passed 36,330 historical splits
  across 1,033 traces, one million malformed streams, 50,000 structured
  Unicode streams, 8,502,396 edit cuts and 50,907 recording cuts.
  All 27 recordings passed on each engine. Native self-replay matched on
  100,000 seeds, the historical traces and 22,680 selector comparisons.
  The cross-engine searches reproduced the previous 803 records on
  492 inputs byte for byte. [Known differences](occupied-margin-and-input.md#remaining-differences)
  remain.
- Linux Rozi sessions exercised Vim, Neovim, less and nested tmux on
  all three engines. After shrinking, less needed another G on every
  engine. Native client and server matched through reconnect, including
  occupied margins and a change of glyph width. Desktop pixels and
  performance on other operating systems were outside this run.
- In five Native sessions, the client and server retained the expected
  50,000-line suffix at one million truecolor lines and after each of
  20 more rollovers. Median combined PSS fell 4.48% between one and two
  million lines. No later sample exceeded its warm-up value.
- All nine [framework jobs](https://github.com/tui-lipan/tui-lipan/actions/runs/49829008673)
  and all three [Rozi jobs](https://github.com/tui-lipan/rozi/actions/runs/49829095162)
  passed, including Windows ConPTY and macOS PTY tests. Both macOS
  jobs needed another dispatch after GitHub failed to allocate runners.
