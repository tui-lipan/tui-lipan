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

> **Archive follow-up (Codex).** Read the [label control](#change-one-label-byte-before-redesigning-row-sharing)
> before citing the 9.84 → 3.64 ms result as a code change. The
> [scan-window data](#a-scan-window-peak-and-a-session-percentile-answer-different-questions)
> confirm the earlier transcript-only pair and clarify which observations overlap. See
> [what reached main](#what-reached-main-codex) for the limits of the historical verdicts.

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

## Comparing candidate designs (Codex)

### Scan printable runs with and without a styled row cache

- Idea: separate faster parser dispatch from the cost of rebuilding styles when a row scrolls.
- Where: vt4, #634 prototypes against `3cadfb89`. Each series rotated four builds five times,
  timing the second fill at 120 × 32 with 50,000 history rows.
- Result: at 64 KiB, scanning alone took the styled Rozi fixture from 28.40 to 19.69 ms
  (Ghostty 14.73). Scanning plus tracking runs during append took it from 27.97 to 13.94 ms
  (Ghostty 14.19). Both variants beat their baseline in all five rotations. Scanning alone
  beat Ghostty in zero of five, scanning plus caching in four of five. Retained text and
  counts agreed.
- Verdict: adopted both changes. Both prototypes still used vte for SGR parameters.
- Why: scanning alone left the archive and erase scans intact. The two series had separate
  baselines, so subtracting their medians would overstate the precision of the attribution.
- Revisit if: a new packed format moves work back to eviction. Force the uncached path by
  erasing to the end of an already blank row and compare the resulting cells and replay.
- Evidence: `performance-632/styled/`, especially `scan-results.txt`, `cache-results.txt`,
  `scan-data.log`, `cache-data.log`, `README.md` and the 10,000-case archive check.

### Buffer the whole replay writer

- Idea: combine stack formatting of SGR, a 4 KiB row buffer, contiguous ASCII writes and
  skipping trailing default blanks.
- Where: vt4 serializer prototype against `3cadfb89`, separate from #636 and #638.
- Result: three rounds on 50,000 styled lines reduced median Native vector export from 129.37
  to 29.74 ms and simulated spool writes from 194.67 to 52.36 ms. Calls fell from 5,138,947
  to 50,025. The strict trailing-bold-space test failed on both old and new code. Moving the
  bold space inside the line made the fixture pass without solving the loss.
- Verdict: deferred the combined patch. #636 took the plain-row shortcut. #642 fixed styled
  blanks. [Later work](unicode-and-scrollback.md) revisited formatting and styled rows separately.
- Why: matching the old byte stream preserved an existing defect. The custom writer also needed
  partial-write, long-link, attribute-combination and callback-order checks.
- Revisit if: profiles still show many small writes after #663 and #664. Test interrupted and
  short writes around each line callback. Keep the original edge case.
- Evidence: `performance-632/FRAMEWORK.md` and `transfer/` in that archive. Compare
  `paired_compare.txt` within the prototype only. `prototype.patch` and
  `prototype-adjusted.patch` are alternatives. `edges.rs` isolates the styled blank.

### Measure a changing frame before specializing the renderer

- Idea: check whether a direct Native renderer could remove most of the cost of redrawing a
  Unicode terminal.
- Where: vt4 integrated candidate, 200 × 60, alternating two inputs on every row. The harness
  verified the first two full frames to rule out timing an unchanged screen.
- Result: Native took 0.043 ms for a styled snapshot, 0.232 ms for styled frame capture and
  0.451 ms to refresh and capture 60 changed Unicode rows. The last workload took 0.585 ms on
  Ghostty and 0.478 ms on Alacritty. Only Native and Ghostty agreed on its final text hash.
- Verdict: deferred a dedicated renderer. Its predicted speedup remains unverified.
- Why: these fixed-order diagnostics measure different operations. Their difference cannot be
  assigned entirely to cell painting. A second renderer must preserve link, cursor, selection
  and cluster behavior.
- Revisit if: profiles of changing frames still put the shared cell renderer on the critical path.
- Evidence: `performance-632/transfer/bench_transfer.rs`, `transfer/candidate.log` and
  `FRAMEWORK.md`. These supersede the earlier prototype's rendering estimates.

### Count style runs before changing the parser

- Idea: hold the style constant and change only glyph width. Count stored runs and isolate
  reflow from parsing using already shaped cells.
- Where: vt5, #641, `performance-645/width/`. The negative control applied the new invariant
  to the old representation.
- Result: 64 identical-style wide glyphs needed 128 runs before the change and one afterward.
  At 105 columns the text and style vector capacity for 24,000 distinct CJK rows fell from
  64.24 to 5.70 MiB. All eight grid cases matched baseline cell hashes. The differential ran
  1.8 million operations including 539,157 resizes.
- Verdict: retained separate width information. Abandoned grouping every narrow cell individually
  after a reported Latin slowdown (unverified for that intermediate variant).
- Why: spacer flags split identical styles. Bulk copying narrow spans avoided paying for wide
  handling on every cell. Vector capacity excludes live buffers, row headers and allocator costs.
- Revisit if: another structural flag fragments runs. Include Latin and mixed rows as controls.
- Evidence: `negative.log`, `table`, `fuzz.log`, `HANDOFF.md` and the full-screen `real/table`.

### Change one label byte before redesigning row sharing

- Idea: determine why task-labelled CJK rows widened slowly even after separating style
  from glyph width. Vary only the first ASCII letter of each label, cycling through A–Z.
- Where: vt5, `10c16e49`, 24,000 rows, 16 KiB reads, one 37-row screen resizing from 148
  to 103 columns and back. Five process rotations with three cycles each.
- Result: the **9.84 → 3.64 ms** widening pair in the earlier density entry changed the
  **input** on one build. Narrowing changed from 7.18 to 4.17 ms. Removing SGR alone left
  widening at 9.48 ms in the first series. In a separate extracted grid with the original
  labels held fixed, the **code change** took median narrow/widen from 8.15/10.79 to
  4.86/4.33 ms over eleven resize pairs.
- Verdict: adopted the suffix-density check in `feb9b220`. Kept long-row sharing available.
- Why: a common prefix defeated early rejection of unrelated rows. In an exploratory series
  disabling sharing for rows of at least 32 bytes also reduced widening from 9.53 to 3.58 ms.
  Replacing the leading sample with another eight-byte suffix sample gave 3.37 ms. Neither
  test exercised a history that benefits from sharing. The final guard can decline sharing,
  but every accepted patch still requires exact comparison.
- Revisit if: changing sparse patches. Keep byte lengths fixed, vary labels independently of
  styles and include repeated rows. The extracted grid used stand-in cells and a width stub.
- Evidence: `performance-645/isolated/labeled/` contains `first.table`, `same.table` and
  `README.md`. See `differential/variants.py`, `variant-results` and `reflow.table` there.

### Check the width shortcuts independently of the emulator

- Idea: compare the shortcut predicates with the Unicode libraries, then vary partitioning
  and resize in a complete screen.
- Where: vt6, `feb9b220` versus `4e7ae5bc`, no images. The screen probe fed 4,497,097 bytes
  whole and in 127- and 4,096-byte reads, then resized from 70 to 63 to 86 columns.
- Result: all 1,105,669 positive-width non-control scalars gave matching aggregate reply,
  replay and text digests across builds and read sizes. Of 1,328,840 eligible wide-base,
  joiner and pictograph triples, 1,274,352 joined. All joined triples retained two columns.
- Verdict: adopted the short-sequence checks alongside streaming tests.
- Why: the scalar sweep included unassigned code points. It could not prove correct boundaries
  for long clusters or justify assuming every joiner creates a single glyph.
- Revisit if: updating width or segmentation tables, eligible ranges or the lookback limit.
- Evidence: `performance-650/links/` contains `alphabet.rs`, `eligible.rs`, `eligible.log` and
  `README.md`.

### Distinguish rollover from a resize with spare capacity

- Idea: vary the number of records per read with identical history, then repeat in a live pane
  whose narrowed rows still fit. A first reuse-only prototype reportedly grew accented buffers
  by about 4 MiB (handoff only, unverified). The retained version reserved exact capacity.
- Where: vt7, #650 versus #658. Two 50,000-row fills at 120 columns, export, then resize to
  90 and back. Eight alternating process pairs per setting.
- Result: for distinct CJK, narrowing one-line reads fell from 10.25 to 5.94 ms and 128-line
  batches from 11.15 to 6.14 ms. Both improved in eight of eight pairs. For batched accents
  RSS rose from 15.92 to 16.26 MiB.
  In Rozi, 24,000 distinct rows with spare capacity narrowed in 31.40 → 33.58 ms. Eight
  further rotations gave 29.77 → 32.01 ms (Ghostty 32.21 ms).
- Verdict: adopted eviction skipping and exact reservation. The live narrowing regression
  against the preceding Native remained reproducible.
- Why: a resize with room for all rows has no discarded prefix to skip. The framework and Rozi
  runs differ in geometry, history pressure and client overhead.
- Revisit if: changing memory layout or reflow. Preserve the spare-capacity case and compare
  payloads as well as row IDs. Six Alacritty sessions in the main resize campaign retained IDs
  despite changed payloads. The cause was unresolved.
- Evidence: `performance-658/lifecycle/LAYOUT.md`, `rozi/CONFIRM.md`, `RESULTS.md` and
  `COMPATIBILITY.md`. See `lifecycle/layout.log` for pairs and `evict/LAYOUT.md` for #653 alone.

### Change emoji composition without changing the engine

- Idea: replace the long family token, sort each row's ten tokens, or draw only a base, skin
  tone, joiner and profession. Time fill and attach separately with clustering enabled.
- Where: vt7, 12,000 numbered rows, twelve token choices. Five diagnostic runs per combination
  and two independent series of five rotated Rozi sessions per engine and workload.
- Result: in the #650 single-token control, Native took 30.58 ms versus Ghostty's 43.88 ms
  for the long family, but 39.49 versus 19.22 ms for ❤️‍🔥. On #658 the latter took 23.57 ms
  on both. In the final Rozi diagnostics, sorting reduced Native fill from 59.00 to 57.22 ms
  and replacing the family gave 55.50 ms. Ghostty took 50.68, 47.97 and 46.67 ms respectively.
- Verdict: adopted variation-sequence handling. Rejected using the uniform ZWJ workload alone
  to predict the application result.
- Why: token mix changed which width and boundary checks ran. Reordering alone left a gap.
  On the same build Native exported the randomized workload faster than Ghostty (17.02 versus
  26.18 ms) but took longer to reattach (71.47 versus 64.28 ms). Export is part of attach.
- Revisit if: the microbenchmark and application rankings disagree. In the two rotated runs
  Native/Ghostty fill was 62.01/52.00 and 57.88/49.42 ms. Attach to first marker, including
  client startup, was 72.00/68.69 and 67.22/62.05 ms. Verify paginated history separately.
- Evidence: `performance-658/profile/` contains `README.md`, `TOKENS.md`, `TABLE.md` and
  `SCREENS.md`. See `rozi/RECOVERY.md` and `rozi/RECOVERY-REPEAT.md` for the rotations.
  The diagnostic runs grouped repetitions by build and experienced different compiler load.

## What the qualification checks could miss (Codex)

### Separate reference disagreements from losses on replay

- Idea: keep each differential flag keyed by comparison mode and seed. Test restoration
  independently, then exercise the restored state.
- Where: vt4, 100,000 four-row sequences of 14 operations, tested for viewport and consensus.
- Result: six of 239 earlier flags cleared and 34 appeared, giving 267 flags over 174 seeds
  and 273 unique mode/seed pairs across both sets. On the earlier 239 original streams,
  restoration differed immediately in 4 cases, after typing in 37, after widening in 20 and
  after restoring the saved cursor and typing in 44. The groups overlap. The measured candidate
  passed all four checks on the originals and reductions.
- Verdict: retained both sets and the follow-up actions. Rejected interpreting the net increase
  of 28 flags as a defect count.
- Why: all 34 added reductions involved inserting or deleting lines. xterm.js returned to
  column one after the first such edit in all 34. Twenty-three included a tab. That check does
  not adjudicate every later wrap, tab or scrollback decision.
- Revisit if: the comparison mode changes or an implementation changes cursor, tab or spacer
  semantics. Keep the union and classify newly resolved cases too.
- Evidence: `performance-632/COMPATIBILITY.md`, `compat/candidate-ledger.jsonl` and
  [the recovered input order](unicode-and-scrollback.md#identify-the-historical-corpus-before-comparing-results).

### Broaden the eligible cluster starts

- Idea: allow regional indicators and symbols in U+2190–U+2BFF to begin clusters in the
  batched Unicode print loop.
- Where: vt7 emoji prototype against `4e7ae5bc`, 64 KiB reads, 42 rows × 150 columns.
- Result: the handoff reports 36.1 versus 35.6 ms for fill. The trial count and raw timing
  series are unavailable (unverified).
- Verdict: reverted this predicate change. Keep it separate from resuming batches after
  complete controls in #654 and measuring variation sequences in #657.
- Why: allowing a base into the loop did not keep all following selectors and joiners there.
  A proposed flag tracking whether the base had actually been printed was never tested.
- Revisit if: profiles still show repeated fallback within a cluster. Prove behavior on dropped
  scalars and at cell boundaries before carrying that state across the fallback.
- Evidence: `archive-658/emoji/HANDOFF.md`, “Tried and rejected”. This is a lead for replication,
  outside the benchmark tarball.

### A passing replay frame can hide a changed previous character

- Idea: force a deferred wrap at an unsafe margin by disabling wrap, printing a synthetic wide
  glyph (`界`) at the last column and turning wrap back on.
- Where: vt7, one-row controls in `performance-658/regression/nowrap.rs` and `repeat.rs`.
- Result: the four-column printing case showed `abcd` on both Native screens. Typing `X`
  agreed. Repeating the preceding graphic character with `CSI b` instead produced `c` on
  the original and `界` after the workaround. Both reference engines also failed this REP case.
- Verdict: rejected the synthetic print. #659 used a bounded DEC cursor report where redraw
  was unsafe.
- Why: the synthetic glyph changed state invisible in the frame. The report restores the
  pending advance in Native. It does not reconstruct arbitrary REP history. In the tab case
  both reference engines ignored the report and the first key still overwrote the margin.
- Revisit if: changing cross-engine replay. Compare the next print, REP, resize and saved
  cursor restore independently from identical starting states.
- Evidence: `performance-658/regression/{nowrap,repeat,cross,deferred-final}.log` and
  `COMPATIBILITY.md`. The two 150,000-history checks in `mixed/` used the same seeds without
  images. One checked retained text, the other returned to the live bottom for cursor and wraps.

### A scan-window peak and a session percentile answer different questions

- Idea: verify the [process-discovery intervention](#isolating-host-latency-codex) against the
  recovered vt5 data. Keep the 15 ms windows and their controls 60 ms earlier paired.
- Where: `performance-645/sweep/`, three rapid sessions per setting, 9,000 keys per session.
  The synchronous and worker runs used the same instrumentation.
- Result: the previously transcript-only **3.98 → 1.42 ms** pair is confirmed. With zero, one
  and three walks, median window maxima in µs were 486/3,978/9,828 synchronous and
  474/1,422/1,296 on the worker. The one-walk comparison had 21 and 23 eligible windows.
  Median session p99 went from 522 to 700 µs at the forced 250 ms cadence.
- Verdict: retained the worker for periodic stalls. Rejected a general p99 improvement claim.
- Why: a real local stall can be rare. The worker also consumes CPU. The 8/215 and 8/195 slow
  paced overlaps came from one and two competing hash workers. **16/410 is their pooled count**
  in this archive. Do not treat it as an independent replication of the first 8/215.
- Revisit if: attributing outliers near attach. In 96 other sessions a server read spike near
  200 ms fell outside the burst train after waiting 400 ms. Under compilation the median
  session maximum fell from 3.23 to 1.02 ms (150 versus 400 ms wait), while p99 was 907 versus
  910 µs. Process-wide counters could not identify the call.
- Evidence: `sweep/paired.txt` (tuned and offload groups), `sweep/RESULTS.md`,
  `sweep/README.md` and `rozi/data/pulse-summary` under `performance-645`. Keep the walk series
  reported by Rozi #575 separate. A 16,000-key burst pilot timed out and was excluded.

### Resample rotations and keep the faster reference variable

- Idea: follow up a missed short burst gate without changing the threshold or discarding misses.
- Where: #650, 12 rotations of 1,024 eight-key bursts per engine and condition. Time from
  before the write to the client frame completing the eighth echo.
- Result: Native missed the loaded relative limit in two of five short pairs. In long sessions
  the ratio of median session p99 to the faster reference was 0.996 idle (exploratory 95%
  interval 0.966–1.029) and 0.974 compiling (0.952–0.989). No rotation exceeded 1.10.
- Verdict: adopted the longer trial as a diagnostic. Kept the short observations.
- Why: resampling 10,000 sets of whole rotations retained pairing and reselected the faster
  reference each time. The long trial also started 400 ms after readiness. The comparison
  cannot isolate sample size, account for machine drift or establish universal equivalence.
- Revisit if: the order changes with load. Report absolute idle misses separately, keep raw
  per-session values and avoid subtracting stage percentiles.
- Evidence: `performance-650/stages/STAGES.md` includes the individual p99 values in the
  Markdown source. See `rozi/TABLES.md` for the short gate.

### Test a PTY policy against itself

- Idea: compare the old one-shot hint with a bounded byte allowance, then rerun the baseline
  against itself to measure variation in sustained output.
- Where: #651, Unix, `4e7ae5bc` versus `277e6734`. Child and parent shared CPUs 2–3 in
  the first ten alternating pairs. Later tests assigned one CPU to each.
- Result: on 100,000 generated request/reply partitions the old policy paused prematurely
  in 94,972 and the new one in zero. In live raw trials the single-key callback p99 was
  14.90 → 15.79 µs. Eight separate writes per burst used 26.88 → 15.60 ms parent CPU per
  1,024 bursts despite 1,982 → 2,598 callbacks. The apparent 13% slowdown during simultaneous
  key writes and line output did not persist across 24 fixed-core pairs. Median paired elapsed
  change was −0.5% (interval −2.0% to +1.1%) and CPU −0.9% (−5.4% to +4.1%). Each measure
  improved in only 13 of 24 pairs.
- Verdict: adopted for split echoes. Sustained throughput remained inconclusive.
- Why: ten fixed-core baseline-versus-baseline pairs moved bulk time by −4.7%. Generated
  partitions measure policy coverage, not how often real workloads pause. Withholding read
  credit still suppressed all delivery. After resumption no event exceeded 512 bytes.
- Revisit if: changing credit, echo size or paste handling. A short non-escape paste can look
  like several keys. Include a sustained flood with concurrent writes.
- Evidence: `performance-658/pty/` contains `partitions`, `v2.report`, `control.report`,
  `mixed.log`, `mixed.summary` and `README.md`. Parent CPU excludes the child and drawing.

### Verify the image source and the visible pixels separately

- Idea: rule out a restarted child silently resending an image, and distinguish shell transport
  from server injection and desktop presentation.
- Where: vt6–vt7. The ordinary Windows fixture injected the graphic at the server's VT boundary.
  A separate PowerShell test verified the loaded ConPTY DLL, removed injection and emitted the
  Kitty command from the shell. Linux and macOS used PTYs. Rozi server reconnection and disk
  recovery ran separately from the framework's image transport checks.
- Result: the pinned Windows path checked two RGB pixels and a 3 × 2-cell placement at row 9,
  column 4 through a second client. On Linux, only the first child could emit a 48 × 24 image.
  After verifying persistence and terminating the server, the new session recovered all 3,456
  channel bytes at both endpoints. Native's four color quadrants each covered 3,900 pixels at
  the same bounds live, after restart and after further input.
- Verdict: adopted as separate checks of transport, persistence and compositor output.
- Why: the Linux test ran once per engine and revision on a private 1280 × 800 Wayland output,
  using the development desktop and release server. One scale and one static image cannot
  establish macOS or Windows desktop fidelity, physical latency or pre-snapshot crash recovery.
- Revisit if: updating ConPTY or changing image ownership, placement, scaling or disk format.
- Evidence: [framework run](https://github.com/tui-lipan/tui-lipan/actions/runs/49184917858),
  [downstream run](https://github.com/tui-lipan/tui-lipan/actions/runs/49184913186),
  `performance-658/hosts/README.md`, `presentation/README.md` and `presentation/final/`.

### Separate rollover growth from capture growth

- Idea: verify the retained suffix in both processes and sample combined proportional set size
  (PSS) through six more 50,000-line rollovers after the first million truecolor lines.
- Where: separate vt6 and vt7 Rozi soaks with 1.3 million lines per engine.
- Result: in vt6 Native went from 94.15 to 96.16 MiB, reaching 98.84 MiB after capture.
  In vt7 it started the six rollovers at 91.48 MiB, peaked at 93.45 MiB (+2.15%) and ended
  at 77.82 MiB. Three seconds after capture it was 77.56 MiB.
- Verdict: passed the 10% rollover investigation threshold in these sessions only.
- Why: a PSS decrease can reflect residency or sharing. A fixed-history capture loop tests a
  different source of growth. See the [later allocator study](unicode-and-scrollback.md#allocator-policy-for-repeated-captures).
- Revisit if: captures or the number of simultaneous clients change. Report both peak and
  settled PSS with the retained row count.
- Evidence: `COMPATIBILITY.md` and `rozi/TABLES.md` in `performance-650` and `performance-658`.

## What reached main (Codex)

[#689](https://github.com/tui-lipan/tui-lipan/pull/689) restored the missing behavior on
[`98092032`](https://github.com/tui-lipan/tui-lipan/commit/98092032788da69d4309bcbf23c35b382670bea6).
I repeated all six cases below on that commit. **Every result matched the reviewed branch.**
The last column records the previous `main` for comparison.

### Replay the reviewed cases on the integration tree

- Idea: test whether a review fix on a component branch survived the combined squash.
- Where: Linux x86-64, Rust 1.96.1, debug builds with `terminal-native,terminal-ghostty`,
  the same lockfile and patched libghostty-vt 1.0.2. Compare the pinned revisions below
  with [main at 7b0f8d46](https://github.com/tui-lipan/tui-lipan/commit/7b0f8d4660e0ade83d47619a30d113246a23a1ce).
- Result: the public API reproduced each difference below. The first three rows used
  `18a3b403` on `vt3/base`, which includes all three fixes. The next two used `3ece092d`
  on `vt4/base` and the last used `933b5f3c` on `vt6/integration`. Each row is a deterministic
  example. The findings apply to these revisions only.

  | Reviewed change | Reviewed branch and main after #689 | Main before #689 (`7b0f8d46`) |
  |---|---|---|
  | [#622](https://github.com/tui-lipan/tui-lipan/commit/4919a33cd586a49d8b8224f81bbd857271a7cfe0) Cancel OSC 22 with CAN or SUB | No reply | One reply per cancelled query |
  | [#623](https://github.com/tui-lipan/tui-lipan/commit/03252bc4a0805181d169e08e3f2d466732376274) Insert at the right margin | Wrap cleared, then rows `abcX` and `efgh`, matching Alacritty | Wrap retained, then one row `abcXefgh` |
  | [#628](https://github.com/tui-lipan/tui-lipan/commit/18a3b403e9ee88243db77592ceea2f55d76f3af9) Restore Ghostty's alternate screen in Native | Blank backgrounds matched the source | A default blank became blue |
  | [#635](https://github.com/tui-lipan/tui-lipan/commit/3ece092d0394185ba5c7e1099bef641e91856bf8) Save at column 15, narrow, replay, widen and print | Both screens printed in column 10 | Source printed in column 15, restored screen in column 10 |
  | #635 Leave the alternate screen and print | Both printed at row 2, column 3 | Source printed at (2, 3), restored at (4, 2) |
  | [#655](https://github.com/tui-lipan/tui-lipan/pull/655) via [#650](https://github.com/tui-lipan/tui-lipan/commit/933b5f3cbc5578a907dfba4015f3ccb67c85529f) Widen below a scroll region | Both gave `ab界f` | Frames initially matched, then source gave `ab界f` and replay gave `ab 界f` |

- Verdict: rejected inferring release coverage from PR status or passing historical sweeps.
- Why: [#658's squash](https://github.com/tui-lipan/tui-lipan/commit/a2393a9942e8844dcbd6ce84fa4d56992d2babe5)
  carried the combined stack. In `src/widgets/terminal` its only difference from the measured
  `41a602ee` was a test lint annotation and comment. Component branches also received changes
  outside that stack. Missing ancestry alone cannot distinguish a lost fix from a rewrite.
- Revisit if: integrating any reviewed stack. Run the same probes on the reviewed branch,
  the measured tree and the intended merge result. Verify the desired behavior separately.
  In particular, #635 made the original and restored cursors agree by clamping both on shrink.
  Agreement alone cannot decide which column an application should retain.
- Evidence: the linked commit diffs contain the regression cases. The following reduced recipes
  use `TerminalScreen::with_engine(kind, rows, cols, history)`, `process_bytes` and one-based
  display coordinates. In the recipes, `ESC` means byte 0x1B and `BEL` means 0x07. Spaces
  around control names separate instructions. For replay, feed `export_replay_bytes()` into
  a fresh Native screen at the current size and apply subsequent actions to both screens.

  | Case | Setup and comparison |
  |---|---|
  | #622 | Native 2×20, history 0. Send `ESC ]7;file:///original BEL ESC ]22;pointer BEL`, drain replies, send `ESC ]22;?__current__`, then byte 0x18 in a separate call. Count replies. Repeat from scratch with 0x1A. |
  | #623 | Native and Alacritty 3×4, history 8. Send `abcdefgh ESC [4h ESC [1;4HX`. Check the first wrap flag, then widen to 8 columns and read the lines. |
  | #628 | Ghostty 2×6, history 8. Send `main ESC [44m ESC [?1049h ESC [0m ESC [2J ESC [Halt`. Replay into Native and compare captured cells including blank backgrounds. |
  | #635 resize | Native 4×20, history 20. Send `ESC [2;15H ESC 7 ESC [H`. Narrow to 10 columns, replay, widen to 20 and send `ESC 8 !`. |
  | #635 switch | Native 4×4, history 20. Send `ESC [2;3H ESC 7 ESC [4;2H ESC [?47hx`. Replay one byte at a time, then send `ESC [?1049l!`. |
  | #655 via #650 | Native 4×3, history 5. Send `ESC [3;1Hab中d ESC [2;3r ESC [4;3Hf界`. Replay, compare frames, widen to 6 columns and compare physical lines. |

### Which review changes to restore

- Idea: compare the component patches and their regression tests with the integrated code
  before bringing back a missing optimization.
- Where: [#689 review notes](https://github.com/tui-lipan/tui-lipan/pull/689), covering
  the vt3–vt6 branches and patch identities across #621–#659.
- Result: the recovery audit found nine of 32 ported tests failed on the old main and passed
  on their respective branches. After the repair 29 passed. The other three encoded superseded
  expectations, including exact replay bytes where the restored state is the intended check.
  The repair also restored Native-only example and benchmark builds and the distinct CJK
  retention check.
- Verdict: restored the behavioral fixes. Deliberately left out the #637 bypass
  (`48ea42ff`) that once helped distinct rows.
- Why: reflow now buffers full rows so `repartition` can split and rejoin them. The old shortcut
  skipped that step. A missing patch ID can also mean the code was rewritten, as happened
  with #630's UTF-8 reflow.
- Revisit if: changing the buffering boundary. Compare repeated and distinct histories across
  narrowing, widening and subsequent edits. Verify retained rows as well as elapsed time.
- Evidence: the #689 commit message records the ported-test counts and exclusions.
  The six public-API cases above are a separate check of the merged commit.

### Recheck the historical corpus after restoring the fixes

- Idea: distinguish a change to the replay encoding from dependence on how input is split.
- Where: I ran the [recovered harness](unicode-and-scrollback.md#identify-the-historical-corpus-before-comparing-results)
  against `98092032` with the same debug library features as the six probes, then with
  `terminal-images,terminal-serde` added.
- Result: both runs passed all 36,330 single cuts of 1,033 traces. Separately, #689 reported
  changed replay bytes in its 10,000-trace reflow sweep. Eight restored-screen digests changed.
  All eight still agreed with their own source on text, cursor, wraps and replies after DECRC.
- Verdict: keep exact byte comparisons across partitions of one build. Compare restored state
  across revisions when the encoding changes.
- Why: the same input can produce a different valid replay after a repair. In #689's separate
  100,000-edit comparison, viewport flags stayed at 1,024 and consensus flags fell from 910
  to 903. Nine cleared and two appeared. The two references could agree on the final wrap flag
  through different behavior at a margin and on origin-mode reset.
- Revisit if: updating frozen expectations. Keep the first differing operation and inspect
  the next edit. These edit counts are separate from the vt4 ledger of 267 flags.
- Evidence: `original/cuts.rs` and `corpus/traces.hex` in the recovery bundle. The
  [#689 notes](https://github.com/tui-lipan/tui-lipan/pull/689) report the reflow and edit
  sweeps on `0666f3e` before the squash.

### Restore the saved cursor without changing the wrap

- Idea: preserve both screen contents and the next cursor action after restoring an alternate
  screen or a saved pending advance.
- Where: #689, `src/widgets/terminal/screen/replay.rs`. Test the same Native export on
  Native, Alacritty and Ghostty. Separately save the cursor at the margin with `abcd ESC 7 ef`
  on a four-column screen.
- Result: sending mode 47 alone let Alacritty paint the alternate contents onto the primary
  screen. Sending 47 followed by 1049 restored the intended screen on all three receivers.
  Reprinting the margin glyph detached a wrap after the #623 fix. With the DEC cursor restore,
  widening preserves `abcdef` and a separate restore followed by `X` produces `abcd` then `Xf`.
- Verdict: retained the two-mode sequence and used DECRSPS on already wrapped rows.
- Why: mode 47 preserves the primary saved cursor where supported. Alacritty needs 1049 to
  switch buffers and can still lose the saved cursor. Receivers that ignore DECRSPS can lose
  the pending advance.
- Revisit if: changing the order of cursor restoration, painting or alternate-screen entry.
- Evidence: `native_alternate_replay_keeps_the_primary_screen_on_every_receiver` and
  `replay_restores_a_saved_pending_advance_without_detaching_the_wrap`. See the
  [readiness guide](../../native-terminal-readiness.md#what-the-additional-probes-established)
  for receiver-specific limits.

## Measurement pitfalls

- 250 bursts per session cannot resolve p99. Use 12 × 1,024-burst paired rotations with bootstrap
  intervals (#650).
- A fixed-shape ZWJ workload hid variation-selector cost (#657). Add random emoji.
- Integrated branches include follow-ups not in the component PRs. Benchmark the exact head and say so.
- A Windows run once timed out waiting for a PowerShell prompt; a single flake is not a failure.
