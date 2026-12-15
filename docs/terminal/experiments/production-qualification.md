# Qualifying Native for production

Campaigns **vt4–vt7** (#632–#659) tested Native against Alacritty and Ghostty in real
applications. The results explain why we kept Native opt-in and how we separated emulator
costs from delays in the host. See the [current release criteria](../../native-terminal-readiness.md).

[Browse experiments by topic](../README.md)

> Reconstructed by claude (Opus 5.5) on 2026-12-15 from PR bodies and the orchestration transcript. The raw
> archives (`performance-632`, `performance-650`, `performance-658`) and the original byte-cut corpus
> were kept outside the repository. Host: Intel Core Ultra 5 338H, Rust 1.96.1.

Each round tested the combined changes against the criteria introduced in [#629](https://github.com/tui-lipan/tui-lipan/pull/629).

## Conclusions to remember

- Caches that win on repeated content can lose on distinct content. Benchmark independently generated
  rows (#637 → #640).
- The best fix for wide text was a representation change, not a cache: glyph widths independent of
  style runs cut distinct CJK memory 87% and resize 10× (#641).
- At p99 the emulator was about 5% of the slowest bursts. PTY batching and scheduling dominated, on every
  engine (#650).
- Exact-head integration branches overlap their component PRs. Never merge both routes.

## Cross-platform terminals and the first reflow cache (vt4, #632–#638)

### Real PTY round trips on Linux, macOS and Windows
- Idea: a shell reports its size, echoes input and paste, and a fresh screen reconnects from replay.
- Where: #632 (`native_pty_roundtrip` in hosted CI).
- Result: passed on Windows ConPTY and macOS PTY.
- Verdict: adopted (#632).
- Why: platform coverage without benchmarking those hosts.
- Revisit if: n/a.
- Evidence: #632 CI links.

### Images and serde without Alacritty
- Idea: `terminal-core-images` and `terminal-core-serde` with `terminal-rust`.
- Where: #633.
- Result: Linux normal dependencies 97 → 89. Native-only Rozi rendered Kitty pixels.
- Verdict: adopted (#633).
- Why: Rozi pulled Alacritty through companion features.
- Revisit if: n/a.
- Evidence: #633.

### Printable runs and cached styled ASCII
- Idea: feed printable runs straight to the grid once vte is ready for text, and carry styled ASCII
  rows into history without a second scan.
- Where: #634.
- Result: saturated SGR 25.31 → 14.43 ms (Ghostty 18.78), Rozi styled log 27.97 → 13.94 ms (Ghostty
  14.19).
- Verdict: adopted (#634).
- Why: first SGR-heavy win. vt11 later moved SGR parsing inline (#680).
- Revisit if: n/a.
- Evidence: #634.

### Cursor and tab state across replay
- Idea: restore trailing tabs, saved cursor and pending wraps.
- Where: #635, classification in `docs/native-terminal-readiness.md`.
- Result: the 239 recorded cases match after restore and typing. 267 observations over 174 seeds remain
  in the exact sweep. All 34 new flags involve IL/DL.
- Verdict: adopted (#635).
- Why: ECMA-48 basis with xterm.js cross-checks.
- Revisit if: the 267 records get an independent review (still open in vt11).
- Evidence: #635.

### Plain history rows straight into replay
- Idea: write unstyled ASCII rows from compact storage.
- Where: #636.
- Result: 50k-line export 29.34 → 1.73 ms. Writes for a 4 MB replay 3,970,057 → 52,801.
- Verdict: adopted (#636).
- Why: one write per row instead of per scalar.
- Revisit if: n/a.
- Evidence: #636.

### Reflow split cache for patched history lines
- Idea: reuse row boundaries and runs for lines sharing compact records.
- Where: #637.
- Result: repeated CJK narrow/widen 30.45/27.56 → 2.79/2.07 ms (Ghostty 7.91/6.08). Distinct CJK rose
  45.77/44.86 → 51.64/50.56 ms (Ghostty 8.00/6.11). Bypassing the cache for rows that cannot reuse it
  brought distinct back to base (42.72 vs 42.61 ms).
- Verdict: adopted with the bypass (#637).
- Why: the cache works only for repetition. Distinct CJK stayed 5–8× behind Ghostty, which drove #641.
- Revisit if: n/a.
- Evidence: #637, #638.

### Bold trailing space lost on export
- Idea: probe beyond the 239-case corpus.
- Where: found during #638.
- Result: a bold space followed by plain blanks lost bold on all three engines.
- Verdict: fixed in #642.
- Why: export trimmed trailing blanks regardless of attributes.
- Revisit if: n/a.
- Evidence: #638, #642.

## Distinct text, wide glyphs and host stalls (vt5, #640–#645)

### Independently generated history benchmarks
- Idea: distinct CJK, repeated wide text, accents and mixed clusters, generated before timing.
- Where: #640, `benches/terminal_lifecycle.rs`.
- Verdict: adopted (#640).
- Why: repeated corpora hid the #637 regression.
- Revisit if: never: keep generators seeded and distinct.
- Evidence: #640.

### Wide glyphs independent of style runs
- Idea: a private continuation marker so a uniform line of ideographs keeps one style across glyphs and
  spacers.
- Where: #641.
- Result: 24,000 distinct CJK rows resize 50.1/48.8 → 5.4/3.4 ms (Ghostty 7.8/5.8). 50k distinct wide RSS
  113.70 → 15.13 MiB (Ghostty 52.28 active, 12.71 compressed).
- Verdict: adopted (#641).
- Why: every wide half had its own style run.
- Revisit if: n/a.
- Evidence: #641, #644, #645.

### Mixed Unicode output in batches
- Idea: process printable Unicode runs together, using the grapheme boundary API at the new scalar only.
- Where: #643.
- Result: mixed cluster log at 16 KiB 76.7 → 26.9 ms with clustering off. With clustering on, still behind
  Ghostty on emoji-heavy streams.
- Verdict: adopted (#643).
- Why: per-scalar dispatch dominated.
- Revisit if: n/a (vt8 #661 batched clustered rows).
- Evidence: #643.

### Density check before sharing history storage
- Idea: rows with a shared label and different payloads forced full comparisons. Check change density
  at the row end first.
- Where: #645.
- Result: 24,000 labelled rows widening 9.84 → 3.64 ms. Live Rozi distinct labelled CJK fill/narrow/widen
  145.46/89.15/89.43 → 72.48/31.55/28.72 ms (Ghostty 69.14/33.23/30.89).
- Verdict: adopted (#645).
- Why: the prefix check compared unrelated suffixes.
- Revisit if: n/a.
- Evidence: #645.

### Rozi process discovery off the main loop
- Idea: a private-server trace in vt4 found read spikes about every 2.25 s, from synchronous process
  discovery.
- Where: rozi#575 (background Linux worker), measured with #645.
- Result: median rapid-input peak during scans 3.98 → 1.42 ms. Only 16 of 410 slow paced responses under
  CPU load coincided with discovery.
- Verdict: adopted (rozi#575).
- Why: a real stall, but not the main latency source.
- Revisit if: n/a.
- Evidence: #638, #645 (unverified beyond the transcript).

## Reconnection, replay and burst latency (vt6, #646–#650)

### Live reconnect with images across platforms
- Idea: two clients, one PTY server, replay to a fresh screen with a retained Kitty image.
- Where: #646.
- Result: Linux, macOS and Windows passed, including PowerShell APC through Rozi's pinned ConPTY.
- Verdict: adopted (#646).
- Why: reconnect is Rozi's core path.
- Revisit if: n/a.
- Evidence: #646.

### Archive printable Unicode during replay
- Idea: restore unstyled Unicode history in batches after a control prefix.
- Where: #647.
- Result: 50k distinct CJK restore 65.84 → 21.17 ms (Ghostty 31.31). Resize after rollover 13.23 →
  16.10 ms.
- Verdict: adopted (#647).
- Why: replay restore was cell-by-cell.
- Revisit if: n/a (vt7 #656 fixed the resize).
- Evidence: #647, #650.

### Shrink retained UTF-8 capacity per record
- Idea: trim each record's capacity.
- Where: #647 follow-up.
- Result: saved bytes in isolation but left allocator gaps in real batches. Pre-sizing narrow rows did
  better (accented 18.91 → 15.96 MiB).
- Verdict: rejected in favor of pre-sizing.
- Why: allocator fragmentation.
- Revisit if: never without allocator statistics.
- Evidence: #647.

### Width-stable emoji suffixes in place
- Idea: join known stable marks directly and check ZWJ boundaries in the UTF-8 input.
- Where: #648.
- Result: 16 KiB clustered ZWJ 102.75 → 56.29 ms (Ghostty 66.03). Random complex emoji in Rozi 98.24 →
  71.48 ms, still behind Ghostty (51.41).
- Verdict: adopted (#648).
- Why: repeated segmentation and width work.
- Revisit if: n/a (vt8 #662 and vt9 #665 closed the gap).
- Evidence: #648.

### Shared hyperlink targets in snapshots
- Idea: reuse one `Arc` URI across wrapped rows.
- Where: #649.
- Result: 256 KiB URI over 40 rows snapshot 490.04 ms → 141.5 µs.
- Verdict: adopted (#649). Shared by all engines.
- Why: per-row URI copies and comparisons.
- Revisit if: n/a.
- Evidence: #649.

### Burst attribution and the PTY reader pause
- Idea: instrument which stage owns slow bursts before blaming the engine.
- Where: #650.
- Result: emulator ingest plus snapshot was 4.6% of the 55 slowest loaded bursts. Loaded p99 by reader
  pause, Native/Alacritty/Ghostty: 0 µs 753/771/837, 250 µs 908/930/964, 500 µs 1,209/1,252/1,287. Long
  trials (12 × 1,024 bursts) found no engine-specific gap.
- Verdict: adopted as method; the batching fix landed in #651.
- Why: short sessions had only 250 bursts per trial, too few for p99.
- Revisit if: a latency gate fails again: rerun the long paired trial first.
- Evidence: #650.

### Relax the readiness latency thresholds
- Idea: sub-millisecond targets measured transport and scheduling.
- Where: #650 discussion.
- Verdict: rejected. The #629 thresholds stayed. Misses are reported with attribution.
- Why: keep the bar fixed and explain misses instead.
- Revisit if: the gates are rewritten for a default switch.
- Evidence: #650.

## Adaptive reads and history reuse (vt7, #651–#659)

### Adaptive PTY batching for split echoes
- Idea: each short non-escape write earns up to 4 response bytes per input byte, capped at 64, expiring
  on an idle gap.
- Where: #651.
- Result: eight-key bursts as separate writes, callback p99 476 → 36 µs. Through engine consumption
  621 → 52 µs (Native), 560 → 56 (Alacritty), 524 → 65 (Ghostty).
- Verdict: adopted (#651). Engine-independent.
- Why: #650 showed the pause dominated.
- Revisit if: Windows needs the same (unchanged).
- Evidence: #651, `benches/terminal_pty.rs`.

### Fewer DEC 2027 transitions in replay
- Idea: skip mode switches when a plain glyph cannot join the previous cell.
- Where: #652.
- Result: mixed emoji replay 2,069,765 → 1,921,797 bytes, ingest at 16 KiB 40.13 → 29.37 ms.
- Verdict: adopted (#652).
- Why: redundant controls cost the receiver.
- Revisit if: n/a.
- Evidence: #652.

### Skip reflow for rows certain to be evicted
- Idea: count a conservative retained suffix and skip unmarked independent lines.
- Where: #653.
- Result: narrowing after two 50k fills: distinct CJK 11.95 → 7.31 ms, accented 13.23 → 8.18 ms.
- Verdict: adopted (#653).
- Why: reflowed rows were dropped immediately.
- Revisit if: styled rows (the check required `runs.is_empty()`; see vt8 notes).
- Evidence: #653.

### Resume batched text after complete controls
- Idea: return to the batch path after a complete CSI or safe C0.
- Where: #654.
- Result: 64 KiB mixed emoji replay 49.5 → 39.7 ms. The first patch reordered DEL; DEL stays scalar.
- Verdict: adopted (#654).
- Why: one control dropped the rest of a read onto the scalar path.
- Revisit if: n/a (vt11 #678 generalised this).
- Evidence: #654.

### Custom tabs, pending wraps and DEC cursor restore
- Idea: restore tab stops and deferred wraps, using DECRSPS/DECCIR where a cell cannot be redrawn.
- Where: #655, #659.
- Result: 150,000 mixed replay histories with zero text, cursor or wrap mismatches.
- Verdict: adopted (#655, #659).
- Why: the first key after reconnect was lost.
- Revisit if: cross-engine migration (references ignore the DEC records).
- Evidence: #655, #659, #658.

### Reuse evicted storage for batched Unicode rows
- Idea: a shared scratch buffer and exact reserves per retained record.
- Where: #656.
- Result: distinct CJK narrow/widen after two fills 15.43/5.67 → 13.87/4.82 ms. Accented text gained
  less and kept about 0.5 MiB more.
- Verdict: adopted (#656).
- Why: repeated allocation after rollover.
- Revisit if: n/a.
- Evidence: #656.

### Variation sequences in batched runs
- Idea: measure VS sequences in the UTF-8 input and widen in place when safe.
- Where: #657.
- Result: prototype mixed stream 16 KiB 27.89 → 25.17 ms.
- Verdict: adopted (#657).
- Why: fixed-shape ZWJ benchmarks hid VS costs.
- Revisit if: n/a.
- Evidence: #657.

### Integrated qualification (#658)
- Idea: qualify #651–#657 and #659 together at 41a602ee.
- Result: CJK resize after rollover 9.98 ms (Ghostty 20.78). Random emoji in Rozi 62.01 ms (Ghostty
  52.00). Idle eight-key p99 737 µs (Ghostty 836). Clustered Latin and simple emoji 17% and 31% behind
  Ghostty.
- Verdict: keep Native opt-in.
- Why: Unicode throughput and idle memory still uneven.
- Revisit if: n/a.
- Evidence: #658.

## Isolating host latency (Codex)

### Vary the work per scan while keeping the emulator fixed

- Idea: test whether periodic server work caused the spikes by changing only the number of process
  walks at each discovery interval.
- Where: [Rozi #575](https://github.com/tui-lipan/rozi/pull/575), private Linux sessions with a
  forced 250 ms interval. The downstream comparison used Rozi `83b561dc` with the worker and
  [tui-lipan #645](https://github.com/tui-lipan/tui-lipan/pull/645).
- Result: zero, one and three walks produced median worst rapid-key times of 0.47, 3.72 and
  8.69 ms in the 15 ms scan window. The preceding windows stayed below 0.5 ms. Under contention,
  8 of 215 slow paced responses overlapped scans in the first experiment and 16 of 410 in the
  downstream check. These are separate samples.
- Verdict: adopted a background Linux worker (Rozi #575). Kept the latency targets.
- Why: more synchronous work made individual stalls worse. Most slow paced responses occurred
  outside those windows, which motivated the reader-pause experiment in vt6.
- Revisit if: spikes recur at a regular interval. Compare timestamps at the PTY, server and client
  for the same key before attributing the delay to an engine.
- Evidence: Rozi #575 records the controlled intervention and five rotating downstream runs of
  2,000 keys per engine and condition. The 3.98 → 1.42 ms pair above remains transcript-only.

## Measurement pitfalls

- 250 bursts per session cannot resolve p99. Use 12 × 1,024-burst paired rotations with bootstrap
  intervals (#650).
- A fixed-shape ZWJ workload hid variation-selector cost (#657). Add random emoji.
- Integrated branches include follow-ups not in the component PRs. Benchmark the exact head and say so.
- A Windows run once timed out waiting for a PowerShell prompt; a single flake is not a failure.
