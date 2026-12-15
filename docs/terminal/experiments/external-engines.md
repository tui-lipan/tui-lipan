# Alacritty and Ghostty before the Native engine

In **vt0** (#588–#610), we tested how far the existing emulators could go with cheaper
screen updates and more compact history. The [full export test](#compare-the-same-history-before-and-after-a-reader-touches-it)
helped explain why we went on to prototype Native.

[Browse experiments by topic](../README.md)

> Reconstructed by claude (Opus 5.5) on 2026-12-15 from PR bodies and the orchestration transcript. The
> raw data for this campaign was not archived with the repository. Entries cite the PR that carries the
> numbers. Anything taken from the transcript alone is marked "(unverified)".

Alacritty was the default. Unless otherwise noted, measurements used an Intel Core Ultra 5 338H
and Rust 1.96.1. The host changed to a Ryzen 7 9700X in vt8.

## Conclusions to remember

- Owning storage below an external emulator already gave most of the memory win: compact scrollback in
  the Alacritty adapter cut four 50k-line Rozi panes from 1,255 to 179 MiB (#606).
- A fully owned emulator was first rejected on compatibility cost, then commissioned once #606 showed
  that the data model, not dependency count, was the lever (#611, vt1).
- Fresh-screen and live-session numbers diverge. Keep both kinds of measurement.

## 1. Alacritty and Ghostty adapters

### Direct ASCII writes in the Alacritty adapter
- Idea: profiling attributed 24% of replay cycles to `Term::input`. Write printable ASCII straight into
  the current row and leave margins, wraps, insert mode, charsets, links and wide repair to Alacritty.
- Where: #588 (`next/vt`).
- Result: median thread CPU per stream, 4 alternating runs: Neovim 134.12 → 122.08 µs, btop 137.46 →
  123.66 µs, less 12.51 → 10.40 µs. Eight-stream `perf stat`: 14.6% fewer instructions, 12% fewer
  cycles. 2,228,124 chunk comparisons matched at six widths.
- Verdict: adopted (#588).
- Why: the adapter checks cursor and modes once per eligible run and invalidates on every delegated
  operation.
- Revisit if: Alacritty is retired; the idea lives on as Native's run parser.
- Evidence: #588.

### Buffered ASCII writes
- Idea: collect ASCII in a buffer and flush it into the grid in bulk.
- Where: prototype for #588, not kept.
- Result: needed a flush around every handler.
- Verdict: rejected.
- Why: immediate writes avoid that state and its bugs.
- Revisit if: never for Alacritty.
- Evidence: #588 notes.

### Compact styled scrollback below Alacritty
- Idea: keep the newest 256 rows editable and store older rows as text with shared style runs.
  Trailing default blanks cost no cells.
- Where: #606 (`perf2/compact`).
- Result: four 120×32 panes with 50k lines each, peak RSS 587 → 87 MiB. Live Rozi, five pairs: client +
  server PSS 1,255 → 179 MiB, time to show all output 615 → 388 ms. Styled 51,200-line fill 95 → 63 ms.
  A second pass over saturated history rose 52 → 58 ms.
- Verdict: adopted (#606).
- Why: 24 million full cells were the memory problem.
- Revisit if: never for the idea. Known costs: recycling saturated history, very old reads, per-column
  style changes need dense rows, and a reflow resize rebuilds the full grid in Alacritty.
- Evidence: #606, live-heap regression test (5,000 styled lines under 8 MiB; dense was over 19 MB).

### Reuse Ghostty row storage
- Idea: recycle decoded row buffers once readers release them and keep the cells of outstanding
  snapshots.
- Where: #609 (`vt/ghostty`).
- Result: four changing panes, allocations per frame 483 → 227, bytes 1,385,736 → 154,888, median
  frame 335 → 316 µs.
- Verdict: adopted (#609).
- Why: the packed-cell decode allocated per frame.
- Revisit if: the Ghostty adapter changes its snapshot model.
- Evidence: #609.

### Preserve neighbors of variable-width symbols in captures
- Idea: a heart with VS16 followed by `!` lost the `!` in ANSI capture, and flags lost their rainbow.
- Where: #610 (`vt/capture`).
- Result: Alacritty and Ghostty probe 3/12 → 12/12 complete samples, later 18/18 with Native.
- Verdict: adopted (#610).
- Why: ANSI output, repaint, runs and PNG now share one occupied-neighbor test.
- Revisit if: never.
- Evidence: #610.

## 2. Rendering terminal panes

### Paint styled spans straight into visible rows
- Idea: a 240×64 hosted profile showed repeated grapheme segmentation and clipping per cell.
- Where: #600 (`e2e/panes`).
- Result: 1 of 4 panes streaming Unicode 130.5 → 73.5 µs, all 4 streaming 444.8 → 204.8 µs, full redraw
  on scroll 423.8 → 169.2 µs. Live Rozi wheel p50/p95/p99 306/336/463 → 251/270/315 µs on quiet cores.
- Verdict: adopted (#600).
- Why: grapheme iteration fell from 9.88% to 0.87% of sampled cycles (unverified).
- Revisit if: horizontal scrolling or narrow viewports need the same path; they keep clipping.
- Evidence: #600.

### Native output grid as the snapshot
- Idea: keep one completed grid for terminal output and the next paint, instead of a second
  comparison and copy.
- Where: #604 (`perf2/damage`).
- Result: streamed logs 55.28 → 34.37 µs, patches 1.63 → 1.21 µs. The duplicate changed-column scan was
  19% of cycles and the retained-grid update 18.9%.
- Verdict: adopted (#604).
- Why: duplicate damage work.
- Revisit if: the native runner changes buffer ownership.
- Evidence: #604.

## 3. Measurement

### Terminal lifecycle benchmark
- Idea: one reproducible bench for fill, idle history, snapshots, scroll, resize, export and restore,
  with digests and process memory, one fresh process per engine and idle policy.
- Where: #608, `benches/terminal_lifecycle.rs`.
- Result: 120×32 with 50k rows: Alacritty 21.7 MiB, Ghostty 56.5 MiB active and 6.9 MiB compressed, and
  57 MiB again after a full export.
- Verdict: adopted (#608). Every later campaign extends it.
- Why: needed one harness that all three engines answer with the same digests.
- Revisit if: never; add cases instead.
- Evidence: #608.

## 4. Strategy: own the emulator?

### Replace Alacritty completely (first assessment)
- Idea: write a native emulator instead of patching Alacritty.
- Where: assessment in the #588–#598 round.
- Result: no prototype at that time.
- Verdict: rejected at the time, reversed in vt1 (#611).
- Why: compatibility burden, and Ghostty's mixed snapshot performance did not make a reference engine
  look like the bottleneck. #606 then showed that owning storage pays.
- Revisit if: done (vt1).
- Evidence: transcript (unverified).

### Ideas that motivated Native
- Idea: the case for an own emulator listed zero-copy borrowed rows for the renderer, tiered scrollback
  (live, compact, compressed, implicit blanks, disk), native state transfer for Rozi attach, mutation
  damage (`CellsChanged`, `ScrollRegion`, `HistoryAppended`), parsing semantic OSC once, pure Rust (no
  Zig, easier WASM), agent features (command-indexed scrollback, semantic regions, stable references
  across reflow) and a standalone crate.
- Where: the design discussion before #611.
- Result: by vt11, borrowed live rows and column damage (vt1), compact history (vt1 onward), pure Rust
  builds (#631, #633), and native state transfer (#682 TLNH) exist. Compressed and disk tiers, mutation
  damage and the agent features do not.
- Verdict: deferred for the missing items.
- Why: each round prioritised measured gaps against Ghostty.
- Revisit if: the emulator moves to its own crate, or Rozi needs agent-readable state.
- Evidence: transcript (unverified).

## When to prototype an engine (Codex)

### Compare the same history before and after a reader touches it

- Idea: decide whether the application benefits from owning the grid and history together. Rozi
  keeps panes idle, then scrolls, captures or restores them. A single memory sample misses that cycle.
- Where: the lifecycle benchmark in [#608](https://github.com/tui-lipan/tui-lipan/pull/608)
  and the first Native comparison in [#611](https://github.com/tui-lipan/tui-lipan/pull/611).
- Result: in #608, Ghostty went from 56.5 MiB active to 6.9 MiB idle and back to 57 MiB on full
  export. In #611's separate five-run 50k-line test, Native used 7.07 MiB active and compressed
  Ghostty used 6.84 MiB idle. Ghostty still won the saturated Cargo stream, 10.31 vs 24.53 ms.
- Verdict: adopted the prototype as a selectable engine (#611). Kept both references.
- Why: [#606](https://github.com/tui-lipan/tui-lipan/pull/606) had already cut active memory in the
  Alacritty adapter. The next question was whether compact rows could stay compact while being
  read and reflowed. That question justified a prototype even with an excellent idle compressor.
- Revisit if: the balance of idle and frequently inspected panes changes. Record the peak during
  the first full read, the cost of the next read and how much memory settles afterward.
- Evidence: the two PRs above report single-process memory. The four-pane Rozi figures in
  [the Native prototype](native-engine-foundations.md#native-emulator-with-compact-history) combine client and server PSS.

### Which input measurement was repeated?

- Idea: distinguish the Unix input decoder benchmark from end-to-end wheel latency.
- Where: [#580](https://github.com/tui-lipan/tui-lipan/pull/580) covers decoding.
  [#600](https://github.com/tui-lipan/tui-lipan/pull/600) records the rerun after builds finished.
- Result: five alternating pairs of 1,000 wheel actions in Rozi gave p99 of 463 → 315 µs on
  cores 0–1. The loaded run below went in the opposite direction.
- Verdict: adopted the quiet and loaded runs as separate observations.
- Why: the wheel rerun mentioned below belongs to the combined #599–602 work.
- Revisit if: comparing latency across different host loads.
- Evidence: #600, final paragraph of the reviewer notes.

## Rendering and scheduling controls (Codex)

### What the original adapter comparison established

- Idea: keep Alacritty's VT parser while reducing the cost of ordinary printable input.
- Where: vt0, #588. The surviving `performance-587-598/RESULTS.md` is a report outside the
  numbered tarballs, with the original benchmark command.
- Result: the report confirms 24% of sampled cycles in Alacritty input, 2,228,124 differential
  chunk comparisons against the previous adapter and tests on 27 recordings with both engines.
  Ghostty's faster ingestion on some streams did not persist when taking snapshots on Git
  and less.
- Verdict: optimized the adapter first. Deferred the cost of a third engine at that point.
- Why: this comparison replayed recorded PTY output. It did not exercise a live interactive
  application. The chunk count tests equivalence to the prior adapter, not agreement between
  the two engines.
- Revisit if: comparing this decision with #611. Include full-history reads and a live
  client and server, which were absent here.
- Evidence: `performance-587-598/RESULTS.md` and [#588](https://github.com/tui-lipan/tui-lipan/pull/588).

### Distinguish sampled CPU share from elapsed time

- Idea: check the profile behind the [mixed-row change](#paint-styled-spans-straight-into-visible-rows)
  on the live application.
- Where: vt0, #600, one matched pair of live Rozi profiles with 1,500 actions per workload.
- Result: the previously unverified grapheme-iteration share is present in the archived profiles,
  9.88% before and 0.87% after. Row reset, output equality, blank painting and changed-column
  scanning still accounted for 5.66%, 5.61%, 4.88% and 4.37% of the later samples.
- Verdict: used the remaining costs to select follow-up experiments.
- Why: each profile has its own denominator. The share change cannot be converted into a
  latency reduction or added to the isolated #604 and #607 gains.
- Revisit if: interpreting a profile without paired wall-clock measurements.
- Evidence: `performance-599/data/paired-base-perf.txt`, `data/after-perf.txt` and
  `performance-599/RESULTS.md`. The hosted 5,000-frame profile in `data/pane-notes.md` used
  a different workload.

### Clear a reused grid only when the next paint needs it

- Idea: combine clearing old glyphs and applying the root background. Release protocol payloads
  at presentation, but avoid filling every cell again immediately after sending a patch.
- Where: [#607](https://github.com/tui-lipan/tui-lipan/pull/607), measured separately from #604.
- Result: in ten paired runs of 1,200 hosted frames, one streaming pane out of four went from
  100.8 to 89.5 µs per frame, or 107.3 to 95.5 µs with a themed background. With four streaming
  panes the difference was under 2%. All 22 pane and damage hashes and 52 text frames matched.
- Verdict: adopted for recycled buffers. Scrolling was inconclusive.
- Why: redundant clearing matters most when the useful paint is small. A seeded scroll copy
  needs its old cells. Cursor-only frames still need finalization.
- Revisit if: buffer ownership changes. Compare stale wide glyphs, styled blanks, cursor-only
  frames and scroll copies before timing. Measure #604 and #607 together before quoting a gain.
- Evidence: `performance-604/paint/HANDOFF.md` and `performance-604/RESULTS.md`.

### Separate CPU contention from wheel processing

- Idea: reproduce the apparent wheel-tail regression by placing two single-job release checks on
  Rozi's two CPUs. Record when a runnable thread waits to execute.
- Where: Rozi `63879d6c`, #598 versus #602, Linux CPUs 0–1. Five paired runs of 1,200 wheel
  actions each. This is a separate series from the 1,000-action quiet rerun above.
- Result: median session p99 went from 744 to 515 µs without deliberate contention and 2,424
  to 2,394 µs under load. On #602, all 60 slowest loaded wheel samples contained a runnable
  wait over half the interval. The median largest wait was 2,065 µs. Lowering compiler priority
  to nice +19 gave 2,287 µs. Confining both compilers to one CPU gave 354 µs and roughly doubled
  build time.
- Verdict: rejected changing scheduler policy in the framework.
- Why: reserving a CPU traded compilation time for responsiveness. The paired test did not
  reproduce a regression attributable to the renderer.
- Revisit if: matched runs still regress with CPU time available. Trace the driver as well as
  the client and server. Their waits can overlap.
- Evidence: `performance-604/latency/HANDOFF.md` and `performance-604/RESULTS.md`.

## Measurement pitfalls

- Early runs overlapped heavy concurrent builds. #580's input numbers were repeated after load fell.
- Saturated wheel p99 rose (968 → 1,179 µs) while quiet-core p99 fell. Tails on a shared machine are
  load-sensitive. Report the load.
- Isolated framework wins shrink in live Rozi (#600: 2× isolated, about 18% p50 live).
