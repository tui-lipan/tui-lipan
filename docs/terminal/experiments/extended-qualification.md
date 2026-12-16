# Does Native meet the criteria to become the default?

**Yes, on the pinned candidate.** Native passed all six loaded input
comparisons in one run and all idle checks. The largest upper bound
against a reference was 1.0343, inside the 1.10 limit. The other
[release criteria](../../native-terminal-readiness.md#proposed-release-gates)
also passed on this candidate. We recommend a separate default change
with both reference engines available for rollback.

We qualified [tui-lipan 849ffe5](https://github.com/tui-lipan/tui-lipan/commit/849ffe59037a1caf44cbcc5eb7bbd3961543a14a)
with [Rozi 02fdccf](https://github.com/tui-lipan/rozi/commit/02fdccf7cf5939db7f82b7373a34fef80f8f20bc).
The later commits on the qualification branch change documentation,
measurements and scripts. They leave the Rust build unchanged. We checked
the original release binary against its SHA-256 digest
`cbb926c18d23303ca51b0733d0fc7a8f1e6063730ce925a28c33e888faa03ac2`.

## Why repeat the input comparison?

The [first full run](unicode-rows-and-latency.md#adaptive-build) left
rapid input against Alacritty inconclusive. The [longer investigation](rapid-input-under-load.md)
covered only rapid input. Here we fixed the sample size before starting
and measured all three modes together. The new decision uses only this
series. We retained the earlier results as separate experiments.

The release binary ran under Linux x86-64 on a Ryzen 7 9700X with Rust
1.96.1, LTO disabled and 16 codegen units. It included both
`native-engine` and `ghostty-engine`. Ten workers compiled lipan-vt
continuously under load. We left CPU placement and priorities unchanged.
Each round used four isolated 120 × 40 Rozi sessions. Each received
2,000 rapid keys, 2,000 paced keys and 1,000 eight-key bursts after
warm-up. The child checked every input. Timing ended at the complete
client frame containing the echo.

The [paired test](../../native-terminal-readiness.md#paired-latency-gate)
kept the 1 ms idle guard and the 10% loaded margin. We used the
extended schedule of 12 idle and 192 loaded rounds. Each consecutive
group of 48 loaded rounds used every launch order twice. All 192 rounds
enter every loaded decision. We never choose a particular group or
substitute the second Native slot for the candidate.

## Latency results

We checked [2,448 session summaries](extended-latency.tsv) against
4,080,000 raw observations and verified the [launch order](extended-order.tsv)
against seed 369377. The highest idle p99 across either Native slot
was **183.18 µs**. Each direct PTY column uses ten additional trials
per condition. Those trials bypass Rozi and the emulator.

| Median session p99, µs | Native | Alacritty | Ghostty | Second Native | Direct PTY |
|---|---:|---:|---:|---:|---:|
| Idle rapid | 99 | 101 | 112 | 101 | 7 |
| Idle paced | 154 | 156 | 170 | 148 | 22 |
| Idle eight-key burst | 169 | 167 | 185 | 168 | 9 |
| Loaded rapid | 668 | 668 | 744 | 650 | 44 |
| Loaded paced | 846 | 831 | 875 | 845 | 312 |
| Loaded eight-key burst | 961 | 1,009 | 1,036 | 979 | 36 |

Divide the two session p99s **within each round** before taking the
median. Dividing the medians above can even reverse the direction of
a small difference, as with paced input against Alacritty. At least
108 rounds had to fall within the margin per comparison. The lower
bound uses the adjustment for detecting any of six regressions.

| Loaded input | Reference | Median ratio | Lower | Upper | Within 1.10 |
|---|---|---:|---:|---:|---:|
| Rapid | Alacritty | 0.9933 | 0.9530 | 1.0343 | 127/192 |
| Rapid | Ghostty | 0.9414 | 0.8805 | 0.9661 | 150/192 |
| Paced | Alacritty | 0.9905 | 0.9493 | 1.0319 | 128/192 |
| Paced | Ghostty | 0.9588 | 0.9071 | 0.9736 | 146/192 |
| Burst | Alacritty | 0.9619 | 0.8908 | 1.0063 | 127/192 |
| Burst | Ghostty | 0.9444 | 0.9037 | 0.9953 | 141/192 |
| Rapid | Second Native | 1.0102 | 0.9699 | 1.0656 | 119/192 |
| Paced | Second Native | 1.0130 | 0.9562 | 1.0445 | 126/192 |
| Burst | Second Native | 1.0051 | 0.9281 | 1.0641 | 120/192 |

### How stable was the decision?

The [diagnostic table](extended-controls.tsv) lists consecutive groups
of 48 rounds, lag-one correlations and a sensitivity check. Evaluating
groups in isolation would have left four of the 24 reference comparisons
inconclusive. In the complete sample, the two Native slots cleared
the margin in both directions for every mode. Multiplying candidate
p99 by 1.30 against the identical control flagged a regression in
all three modes.

We resampled circular blocks of 6, 12 and 24 adjacent rounds with
replacement, 10,000 samples per length. Across all six reference
comparisons, the largest 95th percentile of the resampled median
ratio was 1.0413. This exploratory check preserves nearby rounds
together. It leaves the original decision rule unchanged.

To reproduce the decision from the repository root, run

```bash
python3 scripts/terminal_latency.py --extended docs/terminal/experiments/extended-latency.tsv
```

The [collection guide](../../native-terminal-readiness.md#paired-latency-gate)
covers fresh measurements. The lab harness starts each mode's warm-up
as the preceding mode ends for that session. The portable collector
warms all sessions together at each transition. We checked its extended
schedule and ran a live smoke test. The complete series used the lab
harness.

## Other gates on the same candidate

We audited the existing results against the commit IDs, lockfiles,
binary checksums and retained logs. We reused the unchanged tests and
benchmarks. The [original report](unicode-rows-and-latency.md#validation)
records the local test details.

| Area | Evidence |
|---|---|
| Applications | All 27 recordings passed the reviewed expectations on each engine. Linux Rozi ran Vim, Neovim, less and nested tmux on all three. After a shrink, less needed another G on every engine. |
| Input partitioning | Each of the bare and media builds passed one million malformed streams, 50,000 structured Unicode streams, 36,330 historical splits, 8,502,396 edit cuts and 50,907 recording cuts. |
| Replay and resize | Each build matched on 100,000 self-replay seeds, 1,033 historical inputs and 22,680 selector comparisons. Tests covered a single column, the hidden primary screen, mixed clustering and the next print after restoration. |
| Engine differences | Both builds reproduced the earlier 803 records byte for byte. All 492 distinct inputs map to the [xterm review](occupied-margin-and-input.md#why-the-disagreement-count-rose). The [remaining behavioral differences](occupied-margin-and-input.md#remaining-differences) still apply. |
| Long sessions | In [five sessions](extended-retention.tsv), 105 server captures and 105 client captures preserved at least the last 50,000 numbered lines. Combined PSS fell 4.48% at the median from one to two million lines. |
| Throughput | [544 rotating trials](unicode-throughput.tsv) put Native ahead of both references in 14 ingestion cases and six resizes, as well as scrolling, export, restore and saturated history memory. Export took 4.7% longer than previous Native, the largest slowdown. |
| Platforms | All nine [framework jobs](https://github.com/tui-lipan/tui-lipan/actions/runs/49829008673) and three [Rozi jobs](https://github.com/tui-lipan/rozi/actions/runs/49829095162) passed, including real PTY and ConPTY sessions. Both macOS jobs needed a retry to obtain a runner. |

The workspace passed 5,950 tests with 29 ignored. One local Rozi test
hit Linux `ETXTBSY` executing a copied shell under parallel load and
passed in isolation. Keep this failure in the record. The cross-engine
corpus has an [explicit Ghostty exception](../../../tests/fixtures/terminal-corpus/unicode-text.toml)
for one Unicode fixture. The Native comparison has no such exemption.

## What changed after qualification

The benchmark binary selected Native explicitly. At the measured revision,
the framework's `terminal` feature still selected Alacritty.
[tui-lipan #716](https://github.com/tui-lipan/tui-lipan/pull/716) made Native
the default for new screens and managed PTYs on `main`. All nine
[post-merge checks](https://github.com/tui-lipan/tui-lipan/actions/runs/49883042513)
passed. The [migration guide](../../widgets/terminal.md#migrating-from-alacritty)
shows how to keep Alacritty.

[Rozi selects its engine independently](https://github.com/tui-lipan/rozi/blob/02fdccf7cf5939db7f82b7373a34fef80f8f20bc/src/pane/engine.rs).
[Rozi #582](https://github.com/tui-lipan/rozi/pull/582) tested the switch
against the merged framework revision. Its [CI matrix](https://github.com/tui-lipan/rozi/actions/runs/49883198377)
passed on Linux, macOS and Windows. Live Linux sessions also reattached
in both directions between Native and each reference engine. The Rozi
change remains a draft pending a tui-lipan release. Repeat the checks
with the published crate before merging it.

## Measurement pitfalls

These figures measure Linux input through client frame emission.
Windows and macOS results establish behavior in CI. They do not measure
typing latency on those hosts. Network, compositor and monitor delays
are outside this experiment. A passing bound on the median paired ratio
allows individual slower rounds. It assumes independent rounds under
stable conditions. The all-engine comparison does not include standalone
rio-vt.
