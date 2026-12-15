# Native engine foundations

The first Rust prototype stored history as compact text. Campaigns **vt1–vt3** (#611–#631)
tested how that representation handled Unicode, resizing and replay, then established
[the first release criteria](#malformed-stream-gate-and-readiness-criteria).

[Browse experiments by topic](../README.md)

> Reconstructed by claude (Opus 5.5) on 2026-12-15 from PR bodies and the orchestration transcript. The raw
> archives were kept outside the repository. Host: Intel Core Ultra 5 338H, Rust 1.96.1.

Campaigns: vt1 = #611 (branch `vt/prototype`), vt2 = #613–#620 (`vt2/*`), vt3 = #621–#631 (`vt3/*`).
Alacritty and Ghostty were the references. Native stayed opt-in throughout.

## Conclusions to remember

- A first emulator with compact UTF-8 history beat both references on 5 of 7 workloads and used 82% less
  memory than Ghostty in Rozi. Ghostty kept leading on irregular streaming and live narrowing.
- Big ingest wins came from never building live cells for rows that scroll straight into history.
- Replay correctness needs generated traces, not fixtures: the replay sweep went from 1,249 mismatches to
  zero only after per-trace classification.
- Short reads behave differently from big ones. Measure 256 B, 4 KiB and 64 KiB reads.

## The first Native prototype (vt1, #611)

### Native emulator with compact history
- Idea: vte for tokenising, terminal and semantic dispatch in one pass, borrowed live rows, column
  damage, history as UTF-8 with shared style runs and bounded edits, reflow that moves intact records.
- Where: #611, `terminal-native`, `TerminalEngineKind::Native`.
- Result: Alacritty / Ghostty / Native. 50k styled lines: active RSS 21.77 / 56.60 / 7.07 MiB, fill 50.97
  / 39.60 / 29.14 ms, restore 61.95 / 45.59 / 35.12 ms. Saturated cargo output 38.75 / 10.31 / 24.53 ms.
  Width cycle 164.17 / 14.91 / 9.90 ms. Rozi four 50k panes PSS 178.75 / 450.21 / 80.70 MiB. Rozi
  narrowing of 24k wrapped records 125 / 33 / 81 ms.
- Verdict: adopted as opt-in (#611).
- Why: memory and snapshots won clearly. Missing: grapheme clustering, DCS, ED 2 on a blank screen, and
  reflow of unterminated wide lines.
- Revisit if: n/a.
- Evidence: #611.

### Key echo latency as a selling point
- Idea: claim a latency win for Native.
- Where: #611, 90,000-echo Rozi comparison, all six engine orders.
- Result: pooled p99 1,053 / 1,020 / 933 µs, median per-process p99 917 / 1,039 / 945 µs.
- Verdict: inconclusive.
- Why: the ranking flips with aggregation and load.
- Revisit if: transport and scheduler costs are separated (done in vt6).
- Evidence: #611.

## Parsing, Unicode and reflow (vt2, #613–#620)

### Select vte independently of Alacritty
- Idea: depend on vte directly so parser changes do not need Alacritty.
- Where: #613.
- Result: same vte 0.15.0, unchanged package set.
- Verdict: adopted (#613).
- Why: prerequisite for Native-only builds (#631).
- Revisit if: the parser is replaced.
- Evidence: #613.

### Grapheme clustering and DEC mode 2027
- Idea: opt-in clustering for emoji, flags and variation selectors, with context kept across reads.
- Where: #614.
- Result: segmentation looks back up to 32 suffix scalars. Rozi matched Ghostty on 8 fragmented widths
  and 10 Neovim states.
- Verdict: adopted (#614).
- Why: Neovim and modern prompts query 2027.
- Revisit if: n/a. Replay cannot encode historical per-cell mode changes (fixed later in #626).
- Evidence: #614.

### Archive complete log batches without live cells
- Idea: after a confirmed print, complete ASCII CRLF records in ordinary primary-screen state go straight
  to compact history, bounded at 512 rows.
- Where: #615.
- Result: 50k rows of real cargo history 24.53 → 6.22 ms (Ghostty 9.32, Alacritty 39.56). At 4 KiB reads
  Native and Ghostty tie (12.24 vs 12.39 ms). At 256 B Native regressed 27.19 → 29.56 ms.
- Verdict: adopted (#615).
- Why: rows that scroll immediately never need cells.
- Revisit if: styled lines need the same path (done in vt4 for SGR, vt11 for styled records).
- Evidence: #615.

### Replay keeps erased continuation rows and tab columns
- Idea: shared replay writer fixes, plus Native grid repair of orphaned wide padding.
- Where: #616.
- Result: 12,000 ASCII/edit round trips 1,249 → 0 mismatches. Unicode and resize replays 2,184 → 73.
  Treating HT as one blank removed all 73.
- Verdict: adopted (#616).
- Why: real replay mismatches, found by generated traces.
- Revisit if: n/a (the 73 were fixed in #621).
- Evidence: #616.

### Rewrap history as styled spans
- Idea: split and join compact history without expanding rows into cells.
- Where: #617.
- Result: 24,000 styled lines at 150×40 → 105 cols about 34 → 6 ms per direction. Live Rozi narrowing
  61.39 → 27.45 ms (Ghostty 31.74). Plain ASCII narrowing regressed 25.68 → 27.90 ms. Early PSS savings
  disappeared after 24 width cycles.
- Verdict: adopted (#617).
- Why: 718,942 resizes matched the previous algorithm.
- Revisit if: plain ASCII rewrap matters again (vt3 #630 recovered it).
- Evidence: #617.

### Export plain lines from compact history
- Idea: read text straight from records, including sparse edits.
- Where: #618.
- Result: 50k cargo rows export 15.53 → 2.18 ms.
- Verdict: adopted (#618).
- Why: avoids decoding rows into cells.
- Revisit if: n/a.
- Evidence: #618.

### Block skipping in graphics and drag-and-drop scanners
- Idea: skip plain output in blocks with a prebuilt byte finder.
- Where: #619.
- Result: 4 KiB scan about 115 ns vs 1,495 ns with a two-byte sliding window. Scanner symbols below 0.4%.
- Verdict: adopted (#619). Benefits all engines.
- Why: the scanners were about 2.7% of live Rozi CPU.
- Revisit if: n/a.
- Evidence: #619.

### DCS queries and extended VT controls
- Idea: DECRQSS, XTGETTCAP, cell size reports, soft reset, private mode save/restore.
- Where: #620.
- Result: disagreements with both references in 100,000 generated traces 213 → 129 (456 on #611). 45 of
  48 live Ghostty replies matched.
- Verdict: adopted (#620).
- Why: Neovim expects these replies in order.
- Revisit if: the remaining three replies (secondary DA, 2027 flag width, keyboard query) matter.
- Evidence: #620.

## Correctness, input limits and latency (vt3, #621–#631)

### Tab markers at wrapped replay margins
- Idea: restore the pending wrap with DECSC/DECRC so a tab at the last column survives narrowing.
- Where: #621.
- Result: 18,000 resize traces 73 → 0, 12,000 editing traces 0.
- Verdict: adopted (#621).
- Why: closes #616's residue.
- Revisit if: n/a.
- Evidence: #621.

### Bound OSC and combining input across reads
- Idea: cap OSC bodies at 4 MiB and suffixes at 1,024 per cell, drop cancelled or oversized OSC.
- Where: #622.
- Result: 32 MiB unterminated OSC grew RSS 32,900 → 192 KiB. Repeated combining marks 65,672 → 8 KiB.
  Chunk-dependent malformed results 2 per 100k → 0 over a million seeds, with and without images.
- Verdict: adopted (#622).
- Why: vte's std parser grows a `Vec` until a terminator.
- Revisit if: n/a. The image lookahead interaction (held ESC, APC) is the case to retest.
- Evidence: #622.

### Wide cells and wrapped rows during edits
- Idea: keep wide halves from joining in insert/delete, detach displaced continuations.
- Where: #623.
- Result: of 300 flagged observations, 61 now agree with both references, none new. 239 remain across
  152 seeds, mostly one trailing space.
- Verdict: adopted (#623).
- Why: minimised generated traces.
- Revisit if: n/a.
- Evidence: #623, #629.

### Bypass flood delays for rapid key echoes
- Idea: a short input write lets the next PTY read skip the flood batching pause, once.
- Where: #624.
- Result: isolated cat echo p50/p95/p99 379/427/553 → 10/17/38 µs. Native Rozi rapid echo 593/1,048/2,220 →
  167/297/1,008 µs. Floods stayed batched. Keys paced 12 ms after each frame: no reliable gain.
- Verdict: adopted (#624).
- Why: echoes waited behind the flood pause.
- Revisit if: paced typing is the target (vt6/vt7 extended this).
- Evidence: #624. A fast-exit ordering assertion failed once and never reproduced in 20,000 exits.

### Replay mixed Unicode widths and grapheme modes
- Idea: restore 2027 on both screens and handle a glyph narrowed by VS at the margin.
- Where: #626.
- Result: mixed-mode traces 1,600 → 0 and mixed-mode resize 133 → 0.
- Verdict: adopted (#626).
- Why: replay lost text when apps toggled 2027.
- Revisit if: n/a.
- Evidence: #626.

### Keep plain row text across small reads
- Idea: reuse cached plain text for unstyled ASCII arriving in small reads.
- Where: #627.
- Result: saturated cargo log 256 B 29.59 → 19.42 ms (Ghostty 59.24), 4 KiB 12.84 → 10.38 ms (Ghostty
  12.50).
- Verdict: adopted (#627).
- Why: archiving rebuilt strings from cells.
- Revisit if: n/a.
- Evidence: #627.

### Extended VT replies and mode handling
- Idea: more capability reports, cursor color, modifier reset on soft reset, bounded titles.
- Where: #628.
- Verdict: adopted (#628).
- Why: compatibility subset for real apps.
- Revisit if: n/a.
- Evidence: #628.

### Malformed-stream gate and readiness criteria
- Idea: deterministic whole-versus-fragmented malformed comparison in CI, plus written gates for making
  Native the default.
- Where: #629, `docs/native-terminal-readiness.md`.
- Result: 10,000 seeds in 3.58 s debug. A million traces, with and without images, after fixing seven
  APC boundaries.
- Verdict: adopted (#629).
- Why: later rounds needed a fixed bar.
- Revisit if: thresholds prove to measure the scheduler, not the engine (see vt6).
- Evidence: #629.

### Separate multibyte index for reflow
- Idea: index multibyte offsets separately to rewrap UTF-8 history.
- Where: intermediate design of #630.
- Result: regressed accented text.
- Verdict: rejected.
- Why: a sequential byte-tracking walk was faster.
- Revisit if: never without a new access pattern.
- Evidence: #630.

### Reflow straight from UTF-8
- Idea: rewrap UTF-8 slices while tracking byte position, and skip counting once suffixes match.
- Where: #630.
- Result: narrowing ASCII 5.59 → 3.92 ms, accented 7.06 → 4.67 ms. CJK flat (46 → 42 ms) and still slow.
- Verdict: adopted (#630).
- Why: avoids per-character scalar arrays.
- Revisit if: CJK reflow (solved in vt5 #641).
- Evidence: #630.

### Native builds without Alacritty
- Idea: `terminal-rust` alone builds Native and PTY widgets.
- Where: #631.
- Result: Linux normal dependencies 70 → 62. Companion features still pulled Alacritty (fixed in #633).
- Verdict: adopted (#631).
- Why: pure Rust default path.
- Revisit if: n/a.
- Evidence: #631.

## Testing the downstream build (Codex)

### Can Rozi ship only Native?

- Idea: check whether a client that restores sessions and renders images can actually drop both
  reference engines. Inspect the resolved application graph with those features enabled.
- Where: [#631](https://github.com/tui-lipan/tui-lipan/pull/631) introduced `terminal-rust`.
  [#633](https://github.com/tui-lipan/tui-lipan/pull/633) separated the image and serialization
  capabilities into `terminal-core-images` and `terminal-core-serde`.
- Result: #631 reduced the Linux normal graph from 70 to 62 package versions. Enabling the old
  image or serialization features pulled Alacritty back in. With both capabilities, #633 reduced
  a different graph from 97 to 89. A locally migrated Rozi client and server echoed a key and
  agreed on the RGB pixels of a 16 × 16 Kitty image with neither reference engine linked.
- Verdict: adopted the separate capabilities (#633). Left the existing feature defaults intact.
- Why: Cargo combines features across the dependency graph. A minimal library build alone could
  not answer the deployment question.
- Revisit if: adding an engine-specific feature to a shared capability. Check the downstream
  graph again with `cargo tree -e normal,features` and exercise a real restore.
- Evidence: #631 and #633 exclude the root and count unique Linux package versions. The Rozi
  check used a local migration of `83b561dc`. The two reductions overlap.

## Measurement pitfalls

- Read size changes the winner: #615 is 4× faster at 64 KiB, tied at 4 KiB and slower at 256 B.
- Early PSS savings on reflow vanished after 24 width cycles (#617). Measure memory after many cycles.
- Exact-text replay mismatches can be tabs, not content. Classify before fixing (#616).
- The image feature changes byte-boundary behavior. Run malformed sweeps with and without images (#622).
