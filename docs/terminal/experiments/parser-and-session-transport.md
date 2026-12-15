# Native parsing and Rozi session transport

In **vt11**, we measured how fast Native processes terminal output and how soon a Rozi
user can type after reconnecting. The [reattach results](#what-became-faster-when-the-viewport-went-first)
separate the first visible frame, the first key echo and full history recovery.

- [Native parser and styled history](#native-parser-and-styled-history) covers input, style changes and stored rows.
- [Rozi transport and captures](#rozi-transport-and-captures) covers startup, snapshots and reconnects.
- [Independent qualification](#independent-qualification) records regressions and fixes in the combined build.
- [Index by verdict](#index-by-verdict) lists what was adopted, rejected or left open.

[Browse experiments by topic](../README.md)

> Evidence paths such as `claude/runs/...`, `agy/raw/...` or `qual/REPORT.md` refer to the local
> `vt11-results/` archive kept outside the repository. PR numbers refer to tui-lipan unless marked
> `rozi#`.

The December 14–15, 2026 investigation used tui-lipan `58d2d985` (#674) and Rozi #572 as
the baseline. The independent report in `qual/REPORT.md` and the PRs record the final results.

## Conclusions to remember

- The 10x is real only for specific workloads: Rozi reattach (usable 17-38x, over SSH 6-10x) and changing
  per-cell styled output (7-9x). Logs and TUIs: 1.2-2.5x.
- Storage redesign (u16 pen-id grid, flat history arena) cannot reach 10x: ceiling builds with no style
  storage or no history archiving add at most 1.7x. Do not retry without new evidence.
- The binary history snapshot wins on dense, wide, emoji and repetitive content. It loses on non-repetitive
  Latin and Han, so it is chosen per pane by size (TLVH fallback).
- First frame comes from sending the viewport first. Usable time needs live output that does not wait
  behind history (and paced history over slow links).
- Live viewport diff (TLVD) is deferred: 5 correctness gaps (images, mouse modes, OSC 52, bells,
  post-attach search).
- Peer agents reviewing each other missed bugs a cold reviewer found (codex-review/REVIEW.md). Use a fresh
  reviewer for final review and qualification.

## Index by verdict

### Adopted (52)

- Corpus bench of real PTY captures (engine (claude); 1. Measurement methods and harness)
- Per-path byte counters (engine (claude); 1. Measurement methods and harness)
- Interleaved rotations with digest assertion (`rotate.py`) (engine (claude); 1. Measurement methods and harness)
- gperftools profile reader, then perf (engine (claude); 1. Measurement methods and harness)
- Lifecycle bench with read size (`--chunk`) (engine (claude); 1. Measurement methods and harness)
- Corpus digests at odd read sizes (engine (claude); 1. Measurement methods and harness)
- Accept complete 2- and 3-byte ESC sequences in `ground_step` (engine (claude); 2. Parser run path (became #678 and #679))
- Read-boundary stash for sequences cut by a read (engine (claude); 2. Parser run path (became #678 and #679))
- CSI intermediates and return to runs after vte-owned sequences (c10) (engine (claude); 2. Parser run path (became #678 and #679))
- Guard SGR fast path against intermediates and private markers (engine (claude); 2. Parser run path (became #678 and #679))
- Batch synchronized (`?2026`) frames through the run parser (engine (claude); 2. Parser run path (became #678 and #679))
- Skip `advance` on an empty held-frame tail (agy nit) (engine (claude); 2. Parser run path (became #678 and #679))
- Cold `join_stash` helper (PR 1 Cyrillic regression) (engine (claude); 2. Parser run path (became #678 and #679))
- Inline vte-exact SGR parser (engine (claude); 3. SGR parsing and the transition cache (became #680))
- Packed SGR cache keys and byte loops (c3–c5) (engine (claude); 3. SGR parsing and the transition cache (became #680))
- Two-way 256-slot cache with a mixed slot hash (ASLR collision fix) (engine (claude); 3. SGR parsing and the transition cache (became #680))
- Lazy allocation of the SGR caches (engine (claude); 3. SGR parsing and the transition cache (became #680))
- Direct CRLF-to-history path for styled lines (`ingest_styled`) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- Repeated styled records archived as patched copies (c7) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- ASCII pre-check before the styled batch (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- u16 pen ids through the styled fast path (Phase 1b p1–p6) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- Fused SGR measuring and key packing; cheap pen-table hasher (p6) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- Bisected plain-ASCII 3–5% regression (lab `getenv`) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- Counted `Again` rows instead of per-batch repaint (dense identical restore 0.81×) (engine (claude); 6. Phase 2: regressions fixed before opening #681 (builds f1–f9))
- Block-wise self-compare to count copies (`copies`) (engine (claude); 6. Phase 2: regressions fixed before opening #681 (builds f1–f9))
- Export: cache "runs change text" per base record (engine (claude); 6. Phase 2: regressions fixed before opening #681 (builds f1–f9))
- dense-counter resize 0.83×: glibc heap state (`p2-tun`, `p2-notrim`, `p2-nr*`) (engine (claude); 6. Phase 2: regressions fixed before opening #681 (builds f1–f9))
- Emoji 0.94×: Unicode gate and `#[inline]` hints (engine (claude); 6. Phase 2: regressions fixed before opening #681 (builds f1–f9))
- Codegen-units=1 control builds (engine (claude); 6. Phase 2: regressions fixed before opening #681 (builds f1–f9))
- Stash bug found by the historical qualification (seed 565) (engine (claude); 6. Phase 2: regressions fixed before opening #681 (builds f1–f9))
- Keep allocations across trims ("fill" variant, dbae157, bin n4b) (engine (claude); 7. Phase 2: pen-table memory and truecolor (#681, after agy's review))
- Release the table at end of read past KEEP=1024 (2b35399, bin n4g) (engine (claude); 7. Phase 2: pen-table memory and truecolor (#681, after agy's review))
- Read-length gate at entry plus split (n4m/n4z, 1b4fcf6) (engine (claude); 8. Phase 2 final fix pass: `short:64` regression in #681 (rq_84082f3ad352024d))
- PR split from the scratch branch (engine (claude); 9. Process entries)
- 2. Drain-only `STARTUP_PROBE_UNSETTLED` flag for settled startup drain (rozi (agy); Startup Latency)
- 5. Seed pump low-water hysteresis + per-pane live-output bypass & outbox preemption (rozi (agy); Attach Seed Pump, Framing & Replay Modes)
- 7. Emit `modifyOtherKeys` (`CSI > 4 ; N m`) in `TerminalScreen::write_modes()` (rozi (agy); Attach Seed Pump, Framing & Replay Modes)
- 9. Streaming zero-clone `capture-pane` JSON with 64 KiB `BufWriter::into_parts()` non-retry (rozi (agy); Control Captures & Memory Growth)
- 12. Hardened `TLNH` v1 codec + off-UI-thread `TerminalHistorySnapshot::decode` + sliced prepend (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 13. Branchless `is_narrow_utf8_exact` decode fast path (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 14. Shift absolute-line state (`semantic_marks`, `active_prompt_mark`, graphics) & bump `history_epoch` on prepend (B1 fix) (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 15. `history_clear_epoch()` monotonic guard against mid-hydration `clear`/`ED3`/`RIS` (N1 fix) (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 17. Dedicated `HistoryDecodeWorker` thread + live-output preemption (`SeedHistory`) + search rescan (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 18. Mailbox-lock reset-epoch guard (N2) + pane exit during Phase 2 (S8) + decode worker stop flag (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 19. Rows-only resize Phase 2 abort/fallback (B2) + `NativePaneSnapshot1` capability table (B3) (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 21. Per-pane encoded-size gate (`TLNH` vs compact VT history `TLVH` v1) (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 22. Ack-clocked `Ping`/`Pong` Phase 2 link pacing for remote clients (`HISTORY_PACE_PING_FLAG`) (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 27. Byte-throttled Unix SSH proxy vs real `--remote` SSH shim + `relay.py` (rozi (agy); Measurement Methods & Harnesses)
- 28. Isolated `static` (100× zero-rollover) vs `default` (1M→2.5M rollover) capture memory harness (rozi (agy); Measurement Methods & Harnesses)
- 29. Phase 1b critical review of `vt11/claude-lab` (`c10`) and `vt11/claude-pens` (`p6`) (rozi (agy); Reviews of Workstream A (Claude))
- 30. Cross-review of Claude Native ingestion stack (`vt11-native`, 4 branches) (rozi (agy); Reviews of Workstream A (Claude))
- 31. Delta re-review of Claude Native stack (`2268e9e..2b35399`, PRs `#678`–`#681`) (rozi (agy); Reviews of Workstream A (Claude))

### Rejected (20)

- Floor kernel (`floor.rs`, `floor2.rs`) (engine (claude); 1. Measurement methods and harness)
- `Spans` u32 packing (Phase 1b) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- Out-of-line archive (p3) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- Ceiling build: no style storage (`nostyle`) (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- Ceiling build: no history archiving (`noarch`) and the flat arena (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- SIMD UTF-8 validation (`simdutf8`, c8) (engine (claude); 5. Other engine ideas)
- Drop the transition cache on trim (bin n4c) (engine (claude); 7. Phase 2: pen-table memory and truecolor (#681, after agy's review))
- Clone the previous painted row for repeated `Again` rows (agy nit 2) (engine (claude); 7. Phase 2: pen-table memory and truecolor (#681, after agy's review))
- Gate on ≥4 complete records after the CRLF (n4h) (engine (claude); 8. Phase 2 final fix pass: `short:64` regression in #681 (rq_84082f3ad352024d))
- Gate on ≥256 bytes left after the CRLF (n4i) (engine (claude); 8. Phase 2 final fix pass: `short:64` regression in #681 (rq_84082f3ad352024d))
- Whole `ingest_styled` out of line (n4j/n4k, dc7cf81) (engine (claude); 8. Phase 2 final fix pass: `short:64` regression in #681 (rq_84082f3ad352024d))
- Split: cheap checks inline, batch body out of line, rest gate (n4l/n4f, 0c7e526) (engine (claude); 8. Phase 2 final fix pass: `short:64` regression in #681 (rq_84082f3ad352024d))
- Gate flag stored on the parser instead of a local (n4n) (engine (claude); 8. Phase 2 final fix pass: `short:64` regression in #681 (rq_84082f3ad352024d))
- 1. Skip 10 ms response-drain sleep via existing `STARTUP_REPLY_OUTSTANDING` flag (v1) (rozi (agy); Startup Latency)
- 3. Overlap `StartupTasks` with terminal setup at client launch (rozi (agy); Startup Latency)
- 4. Zero-sleep seed pump + active-workspace-first attach order (v1, no hysteresis or live bypass) (rozi (agy); Attach Seed Pump, Framing & Replay Modes)
- 8. Streaming zero-clone `capture-pane` JSON over 128 KiB `BufWriter` (v1) (rozi (agy); Control Captures & Memory Growth)
- 11. `TLNH` v1 Phase 1 prototype (no cell display-width validation, `sb=0` Kitty bug) (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 16. Viewport-first binary attach v1 (decode on reader thread + hold live output behind pane history) (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 23. Local `memfd` + `SCM_RIGHTS` shared-memory history transfer (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)

### Deferred (10)

- SGR cache keyed on `(pen id, params)` for truecolor gradients (engine (claude); 3. SGR parsing and the transition cache (became #680))
- Native dispatch of common TUI CSIs (engine (claude); 5. Other engine ideas)
- Decoded viewport row cache for packed-history scroll (engine (claude); 5. Other engine ideas)
- vt10 open regressions (NFD-64, mixed-54 replay, `short` replay +14.5%) (engine (claude); 5. Other engine ideas)
- Binary history import for reattach (engine (claude); 5. Other engine ideas)
- 6. Zero-copy framing (`FrameDecoder` cursor / single-buffer encode) & dead `bytes.to_vec()` removal (rozi (agy); Attach Seed Pump, Framing & Replay Modes)
- 10. Single pooled control responder thread in `control_listener.rs` (rozi (agy); Control Captures & Memory Growth)
- 24. 4-entry wrapped-row patch predictor in `Grid` for narrow `dwindle` panes (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 25. Optional `zstd`/`lz4` WAN compression & lazy scroll-up `GetLines` fetch on `TLNH` (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)
- 26. Server-authoritative `TLVD` live viewport diff + hidden-pane suppression (`LiveViewportDiff`) (rozi (agy); Server-Authoritative Live Viewport Diff (`TLVD`))

### Inconclusive (3)

- Rozi dense reattach bimodality (engine (claude); 4. Styled history, pen ids and the data model (became #681))
- FINISH.md integrated qualification (stopped) (engine (claude); 9. Process entries)
- 20. 4-variant viewport-first / `TLNH` / live-output ablation (rozi (agy); Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach)

### Superseded versions and reviews (10)

- SGR transition cache, first version (64 slots, XOR hash) (engine (claude); 3. SGR parsing and the transition cache (became #680))
- Trim the pen table after each batch and at end of read (8192e3a, bin n4) (engine (claude); 7. Phase 2: pen-table memory and truecolor (#681, after agy's review))
- Review of workstream B, Phase 1 (`vt11/agy-lab`) (engine (claude); 10. Reviews of agy's work)
- Review: `perf/skip-settled-startup-drain` (b020d8a) (engine (claude); 10. Reviews of agy's work)
- Review: rozi `perf/seed-pump-active-first` (b0f325c3) (engine (claude); 10. Reviews of agy's work)
- Review: rozi `perf/stream-capture-json` (46ffe50b) (engine (claude); 10. Reviews of agy's work)
- Review: `fix/replay-modify-other-keys` (a8d6e29) (engine (claude); 10. Reviews of agy's work)
- Review: `perf/native-binary-history-snapshot` (TLNH, 93a8f96) (engine (claude); 10. Reviews of agy's work)
- Review: rozi `perf/viewport-first-binary-attach` (0320c147), round 1 (engine (claude); 10. Reviews of agy's work)
- Review: rozi PR 5 fixes 54e6a659 + tl 1c509cf, round 2 (engine (claude); 10. Reviews of agy's work)

---

## Native parser and styled history

Part A was written by Claude (pane 7, workstream A).

Base for every comparison: tui-lipan 58d2d985 (`vt10/qualification`, #674), labelled `base`/`b0`.
Unless an entry says otherwise, timed runs held `vt11-results/bench.lock` on CPU 4 (`flock … taskset -c 4`),
the numbers are medians of 5 interleaved rotations, and "k/5" counts the rotations in which the candidate won.
Paths are relative to `vt11-results/`. Lab branches are local only: `vt11/claude-lab` (Phase 1),
`vt11/claude-pens` (Phase 1b), `vt11/claude-review` (review of B). PR branches are in worktree `vt11-native`.
Bench binary labels: c1…c10 = Phase 1 lab builds, p1…p6 = Phase 1b builds, f1…f9 = Phase 2 regression builds,
n1…n4* = PR heads and variants.

## 1. Measurement methods and harness

### Corpus bench of real PTY captures
- Idea: vt10 timed mostly synthetic streams. Replay real recorded output (git log -p, ls -laR, rustc, btop, less, nvim, bat, Rozi histories) through each engine, and report ingest, export and restore with digests.
- Where: lab commit 77b28d1 `benches/terminal_corpus.rs` (out of tree for PRs: `claude/scripts/corpus_bench.rs`), captures recorded by `claude/scripts/capture.py` at 132×40 (btop with an isolated HOME).
- Result: 12 corpora (15 with truecolor, clusters and full), at 64 KiB and 4 KiB reads, plus Ghostty and Alacritty in the same binary. These corpora drove every later decision.
- Verdict: adopted (measurement only; the code is in the #681 body, not in tree).
- Why: synthetic dense-counter alone hid that TUIs were slow for parser-bail reasons, not SGR (see "Accept complete 2- and 3-byte ESC sequences").
- Revisit if: a new workload class appears (images, OSC-heavy shells); add a capture rather than a generator.
- Evidence: `claude/corpus/`, `claude/runs/final64k.jsonl`, `claude/runs/final4k.jsonl`.

### Per-path byte counters
- Idea: count which parser path each input byte takes (prefix, probe, lines, runs, scalar vte, sync, SGR cache misses) to find bail points before optimising.
- Where: lab commit 77b28d1 (`lab_native_path_bytes`, stderr `ingest-paths=[…]`); never in a PR.
- Result: on base, 96–98% of nvim bytes and 100% of btop bytes went through scalar vte. On c10, a 64 KiB nvim read went from 373 KB scalar to 14 bytes.
- Verdict: adopted for the lab, removed from PRs.
- Why: it found the real TUI bottleneck in minutes. The counters are lab instrumentation (they broke `check-format` export parity) and must not ship.
- Revisit if: a regression in TUI ingest needs attribution again; rebuild them as a `#[cfg(test)]` helper.
- Evidence: `claude/FINDINGS.md` §3.2 and §1 (c10).

### Interleaved rotations with digest assertion (`rotate.py`)
- Idea: run base and candidates interleaved per rotation, each run holding the lock on CPU 4, assert that native digests are equal, and print medians plus all-faster/all-slower agreement.
- Where: `claude/scripts/rotate.py OUT ROT life|corpus CASES BIN…` (gained `case:chunk` support for lifecycle in the #681 fix pass), `claude/scripts/fix_table.py`.
- Result: single runs of one binary swung 89–131 ms on dense-counter in Phase 1 (±40%), so no decision was taken from single runs after that.
- Verdict: adopted.
- Why: pair agreement separates real 2–5% effects from layout and heap noise.
- Revisit if: never: keep using it. Note that it cannot measure builds that intentionally change output (see `nostyle` in 4.2).
- Evidence: every `claude/runs/*.jsonl`.

### gperftools profile reader, then perf
- Idea: perf was blocked (paranoid=2) at the start, so profile with gperftools (`LD_PRELOAD=libprofiler.so`) and a small reader script. Switch to perf after the orchestrator set paranoid=1.
- Where: `claude/scripts/gprof.py`, `claude/profiles/*.prof|.txt` (base, c1), `claude/profiles/*.data` (c2 onward).
- Result: the first gperftools pass had too few samples (frequency env missing). perf `-g` gave no call chains without frame pointers; `--call-graph dwarf` did. `perf stat -e instructions` became the main tool for 1–5% effects.
- Verdict: adopted (perf); gperftools superseded.
- Why: instruction counts separate algorithmic cost from layout (same instructions, more cycles).
- Revisit if: perf is unavailable again.
- Evidence: `claude/profiles/`.

### Floor kernel (`floor.rs`, `floor2.rs`)
- Idea: a standalone kernel that does the same parse with id-interned pens and flat text/run arenas, no VT semantics and no live grid, as the ceiling for a data-model redesign.
- Where: `claude/scripts/floor.rs`, `claude/scripts/floor2.rs` (`rustc -O -C target-cpu=native`).
- Result: dense-counter 21 ms vs base 319 ms (15×) and c7 87 ms; gitdiff 9.1 ms vs 101 ms (11×); ls 1.5 ms vs 45 ms. The first version interned pens by transition path instead of by value, so pens exploded and every SGR hit SipHash; fixed before measuring.
- Verdict: rejected as a target (it was a ceiling, not a design).
- Why: Phase 1b showed the 11–15× came from doing no VT work, not from the layout (see "Ceiling build: no style storage"): the real engine with the same layout ideas gains 1.02–1.7× more at most.
- Revisit if: never as a projection tool for engine work; it overstates by the whole VT-semantics cost.
- Evidence: `claude/FINDINGS.md` §2, §Phase 1b "Answer in one paragraph".

### Lifecycle bench with read size (`--chunk`)
- Idea: vt10 never varied the read size; the PTY reader takes up to 64 KiB per credit under flood but real shells write small pieces. Measure 64 KiB, 4 KiB and, for the lifecycle, 64-byte reads.
- Where: corpus `name:read:reps` cases; lifecycle `--chunk=64` (`short:64`, `build:64`, `cyrillic:64`, `clustered-latin:64`).
- Result: gains differ by read size (gitdiff 1.58× at 4 KiB vs 2.16× at 64 KiB; nvim-page 1.94× vs 1.15× before c10). The independent qualification's `short:64` case found the #681 per-read setup regression that 4 KiB and 64 KiB runs missed.
- Verdict: adopted.
- Why: per-read fixed costs only show at small reads; per-bail costs only show at large reads.
- Revisit if: never: every parser or batching change needs 64 B, 4 KiB and 64 KiB coverage.
- Evidence: `claude/FINDINGS.md` §3.3, `claude/runs/z-life.md`, `qual/REPORT.md` item 3.

### Corpus digests at odd read sizes
- Idea: check chunk invariance on real corpora, not only the seeded malformed-stream test.
- Where: `claude/scripts/digests.sh BIN`; read sizes 65536, 4095, 509, 61, 7, 1 (large files skip the smallest).
- Result: frame, text, wire, restored and rframe digests equal base on all 12 corpora for c10, p4 and p6 (52 comparisons each).
- Verdict: adopted.
- Why: cheap, and it covers stash and resume paths with real sequences.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §5, §Phase 1b "Tests and checks".

## 2. Parser run path (became #678 and #679)

### Accept complete 2- and 3-byte ESC sequences in `ground_step`
- Idea: nvim emits `ESC ( B` about 7k times per capture, and `ground_step` rejected it, so each one sent the rest of the read to scalar vte.
- Where: lab badf83d (c1/c2), `native/parser.rs`; PR #678 `vt11/native-run-path`.
- Result: nvim bytes on the run path went from 2–4% to about 45%, then 96–98% with the stash below. Logs and TUIs 1.16–2.4× on the lab branch (5/5).
- Verdict: adopted (#678).
- Why: largest TUI gain for the least code; vte semantics are unchanged because only complete sequences that end in Ground are taken.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §3.2, `claude/runs/final64k.jsonl`.

### Read-boundary stash for sequences cut by a read
- Idea: a read ending mid-sequence failed the next Ground probe, so the whole next read ran scalar. Keep up to 64 bytes of an incomplete escape and complete it with the next read.
- Where: lab badf83d, `parser.rs` `STASH`, `partial()`; PR #678.
- Result: part of the nvim 2–4% → 96–98% run-path share; digests equal at all odd read sizes.
- Verdict: adopted (#678).
- Why: PTY reads cut sequences constantly; the cost is one small copy per cut.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §3.2, §4.1.

### CSI intermediates and return to runs after vte-owned sequences (c10)
- Idea: one DCS query or a read starting inside a sequence sent the rest of a 64 KiB read through vte. Accept `CSI … SP q` style intermediates, and after a bail or failed probe let vte run only up to the next ESC before runs resume.
- Where: lab 32091fa (c10); PR #678.
- Result: nvim-page 64 KiB 23.1 → 13.6 ms (1.74× over c7, 5/5; 1.95× over base); nvim-line 1.15× over c7 (5/5). Scalar bytes on a 64 KiB nvim read 373 KB → 14 B. btop 0.98× vs c7 (5/5 slower, 22.6 → 23.0 ms).
- Verdict: adopted (#678).
- Why: removes the read-size dependence of TUI ingest.
- Revisit if: the btop 2% loss matters; not investigated.
- Evidence: `claude/runs/c10-64k.jsonl`, `claude/FINDINGS.md` §1.

### Guard SGR fast path against intermediates and private markers
- Idea: correctness hazard found while extending `ground_step`: `CSI ?4m`, `CSI >4;2m` and `CSI … SP m` could reach the SGR cache and be applied as SGR.
- Where: lab badf83d/32091fa; PR #680 (`plain_sgr` check excludes `<=>?` and intermediates).
- Result: no timing effect; the modifyOtherKeys queries stay with vte.
- Verdict: adopted (#680).
- Why: vte treats private markers as intermediates; the inline parser must not.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §4.3, `native-inline-sgr` parser comment.

### Batch synchronized (`?2026`) frames through the run parser
- Idea: btop's synchronized frames were committed through plain `advance`, so 100% of btop bytes were scalar. When a held frame provably starts in Ground (vte dispatch leaves it in Ground), feed it to `ingest_runs`.
- Where: lab badf83d (`held_ground`); PR #679 `vt11/native-sync-frames`.
- Result: btop 1.58–1.64× over base. PR 2 alone measured 0.93–0.97× on corpora where its code does not run (same instruction count, more cycles: layout).
- Verdict: adopted (#679).
- Why: the TUI with the most bytes per frame used none of the fast path.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §3.2, `claude/PHASE2.md` "Known regressions".

### Skip `advance` on an empty held-frame tail (agy nit)
- Idea: agy's review of PR 2: when the run parser consumed the whole held frame, do not call `advance` on an empty slice.
- Where: fixup into #679 (heads 8336c63 → 5474302).
- Result: no measurable change; tidier control flow.
- Verdict: adopted (#679).
- Why: reviewer nit, free.
- Revisit if: never.
- Evidence: `claude/PHASE2.md` "History of heads".

### Cold `join_stash` helper (PR 1 Cyrillic regression)
- Idea: PR 1 alone made Cyrillic lifecycle roll and restore 0.89× and 0.85× (5/5 slower) although Cyrillic has no escapes. Profiles showed more time in `from_utf8` and `decode_text`, i.e. the restructured read loop changed codegen of the Unicode path. Move the stash-completion block out of `drive` into a `#[cold] #[inline(never)]` method.
- Where: PR #678 (heads 57f0d52 → 9960581 → 6202ada), `parser.rs` `join_stash`; bins `life-pr1`, `life-pr1b`.
- Result: Cyrillic roll/restore 0.89/0.85 → 0.98/0.97 (`runs/p2-q-pr1b.txt`). With `codegen-units=1` the same cells were 0.95–0.99× for PR 1 (`runs/p2-q-c1.txt`), confirming layout.
- Verdict: adopted (#678).
- Why: rare code kept out of the hot loop restores the base codegen.
- Revisit if: a later change to `drive` moves Unicode helpers out of line again; check with instruction counts.
- Evidence: `claude/runs/p2-q-pr1b.txt`, `claude/runs/p2-q-c1.txt`, `claude/PHASE2.md`.

## 3. SGR parsing and the transition cache (became #680)

### Inline vte-exact SGR parser
- Idea: vt10's profile put 32.6% in `style::sgr`. Parse `CSI … m` inline (32 params, saturating u16, `:` subparams, vte's ignore-after-32 rule) instead of going through vte `Perform`.
- Where: lab badf83d/171ba1a (`SgrParams::parse`, `apply_sgr`); PR #680.
- Result: on its own small; PRs 1–2 without it were 0.84–0.93× on SGR-heavy output (+3.4% instructions, each SGR went run parser → vte → run parser). With PR 3: 4.63G vs 9.19G instructions on the SGR-heavy case.
- Verdict: adopted (#680).
- Why: required to keep SGR out of vte once runs carry everything else.
- Revisit if: vte changes its param limits (checked against the vendored 0.15 source).
- Evidence: `claude/PHASE2.md` "Known regressions", `claude/FINDINGS.md` §4.3.

### SGR transition cache, first version (64 slots, XOR hash)
- Idea: the cost was per SGR transition, and transitions repeat. Cache `(current pen, param bytes) → next pen`.
- Where: lab badf83d/171ba1a (`SgrEntry{key:[u64;3], from, to}`, 64 slots).
- Result: dense-counter fill 315 → 92 ms (3.4×), restore 389 → 96 ms; c7 dense-counter had 9 misses for 6M SGRs. btop missed 45% (truecolor gradients), gitdiff 0.1%, bat 1.5%.
- Verdict: superseded by the two-way mixed-hash cache.
- Why: its hash was ASLR-dependent (next entry).
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §1 and §3.1.

### Packed SGR cache keys and byte loops (c3–c5)
- Idea: build the cache key from packed param bytes; c3/c4 regressed dense-counter fill 100 → 120 ms.
- Where: lab 171ba1a.
- Result: perf showed `memcpy` calls from `extend_from_slice` on 1-byte segments and in key building (~12% of `apply_sgr`). Replaced with byte loops; fill recovered.
- Verdict: adopted (byte loops); the memcpy form rejected.
- Why: per-call memcpy overhead dominates 1–8 byte copies.
- Revisit if: never.
- Evidence: transcript notes in `claude/FINDINGS.md` lab table (171ba1a); profiles `claude/profiles/c3-dense.data`, `c4-dense.data`.

### Two-way 256-slot cache with a mixed slot hash (ASLR collision fix)
- Idea: c10 still had 1.6M misses on dense-counter restore. Two transitions ("31" from black, "33" from green) XOR-folded to the same slot because the style address was XORed with the key bytes; nearby heap addresses cancelled a one-byte difference exactly, so neither more slots nor associativity helped. Mix the address first (multiply), then fold the key; two-way sets; reset-led params keyed on the blank pen.
- Where: `vt11/claude-pens` e527dfc (`style.rs`, SGR_SLOTS=256); PR #680 (allocated lazily).
- Result: misses gitdiff 236k → 334, rozi-dense 288k → 18, btop 46.5k → 36.3k. One dense-counter input had missed 0 or 1.7M times depending on heap layout.
- Verdict: adopted (#680).
- Why: deterministic hit rate independent of ASLR.
- Revisit if: btop-style truecolor gradients matter (36k misses remain); a larger table keyed on pen id was ranked as 1.2× for btop and not tried.
- Evidence: `claude/FINDINGS.md` §Phase 1b "Other findings".

### Lazy allocation of the SGR caches
- Idea: p6 restores of tiny replays (nvim, less) were 0.90× (40 → 44 µs, 5/5 slower), most likely the eager ~22 KB cache allocation per new screen. Allocate on first use.
- Where: PR #680 ("lazy two-way transition cache").
- Result: the PR 3 tables show tiny-screen restores mixed (e.g. nvim-page 1.02× vs PR 2, 3/5) rather than 5/5 slower.
- Verdict: adopted (#680).
- Why: screens that never see SGR should not pay for the cache.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §Phase 1b "Measured speedups", `claude/prs/pr3.md`.

### SGR cache keyed on `(pen id, params)` for truecolor gradients
- Idea: ranked #3 in Phase 1: a larger table keyed on pen id to cut btop's 45% miss rate.
- Where: not built.
- Result: estimated 1.2× on btop; no measurement.
- Verdict: deferred.
- Why: the mixed hash cut btop misses only to 36k; the remaining btop cost was vte dispatch of cursor/erase CSIs (35–48% of the profile).
- Revisit if: native CSI dispatch ("Native dispatch of common TUI CSIs") lands and btop is still SGR-bound.
- Evidence: `claude/FINDINGS.md` §1 ranked list.

## 4. Styled history, pen ids and the data model (became #681)

### Direct CRLF-to-history path for styled lines (`ingest_styled`)
- Idea: at a line end on the bottom row, parse the following printable-ASCII + plain-SGR records that fit one row straight into history records; paint only rows still visible at the end of the read.
- Where: lab badf83d (c2) and later; PR #681 `grid/bulk.rs` `ingest_styled`, `styled_line`.
- Result: dense-counter lifecycle fill 3.65× and restore 5.30× on c10; rozi-dense ingest 3.95× (64 KiB). Plain ASCII lifecycle fill was 3–5% slower on the lab branch (later traced to `getenv`: "Bisected plain-ASCII 3–5% regression").
- Verdict: adopted (#681).
- Why: styled logs were printed cell by cell and scrolled one row at a time.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §1, `claude/runs/life-c10.jsonl`.

### Repeated styled records archived as patched copies (c7)
- Idea: identical consecutive records should share their base record in history (`Patch`) instead of each storing text and runs.
- Where: lab 2b7f63b (c7); PR #681 `Row::Again`.
- Result: kept dense-counter gains; dense (identical rows) restore stayed 0.83–0.84× until Phase 2 ("Counted `Again` rows").
- Verdict: adopted (#681), with the Phase 2 counted-copy fix.
- Why: matches the base's own `repeat_styled` storage.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` §1 regressions.

### ASCII pre-check before the styled batch
- Idea: small Unicode regressions on c5/c6: the batch tried Unicode lines. Check the next record with `memchr` + `is_ascii` first.
- Where: lab 2b7f63b; PR #681 start of `ingest_styled`.
- Result: fixed the c5/c6 Unicode losses, but in Phase 2 the pre-check on every Unicode CRLF was half of emoji's 0.94× ("Emoji 0.94×").
- Verdict: adopted, then gated ("Emoji 0.94×").
- Why: cheap rejection is right; running it on every Unicode line was not.
- Revisit if: never.
- Evidence: `claude/FINDINGS.md` lab table, `claude/PHASE2.md` "Emoji 0.94".

### u16 pen ids through the styled fast path (Phase 1b p1–p6)
- Idea: the data-model hypothesis: replace `Option<Rc<Style>>` with `u16` ids into a per-screen pen table, cache transitions by `(pen id, ≤8 param bytes packed in u64)`, merge runs by id, and materialize `Rc<Style>` runs once per run at batch flush. The table resets between batches past 4096 pens (no GC, no persistent ids).
- Where: `vt11/claude-pens` 9d5b0af, a7b8eb5 (p6), 42e9238; PR #681 `native/pens.rs`.
- Result: p6 dense-counter fill 7.67× and restore 9.02× over base (5/5); rozi-dense ingest 7.08×, restore 7.66×; ls 2.45×, gitdiff 2.32× at 64 KiB. Rozi dense reattach 91 → 40 ms (client CPU 75.6 → 20.5 ms), bimodal ("Rozi dense reattach bimodality").
- Verdict: adopted for the styled batch only (#681); live-grid conversion rejected ("Ceiling build: no style storage").
- Why: ids remove `Rc` traffic where runs are built; elsewhere the ceilings say there is little left.
- Revisit if: never for the batch; see "Ceiling build: no style storage" for the grid.
- Evidence: `claude/runs/pens64k.md`, `claude/runs/pens-life.md`, `claude/rozi/reattach-p6.txt`.

### Fused SGR measuring and key packing; cheap pen-table hasher (p6)
- Idea: p2/p4 profiles showed a separate `sgr_len` pass and SipHash in the only HashMap of the native engine (the pen interner). Fuse measuring with key packing and use a multiplicative `WordHasher`.
- Where: `vt11/claude-pens` a7b8eb5.
- Result: part of p6's 2.41× over c10 on dense-counter (52.3 vs 125.8 ms at 64 KiB); not isolated per change.
- Verdict: adopted (#681).
- Why: SipHash's DoS resistance is pointless for engine-internal pen keys.
- Revisit if: pen keys ever come from untrusted wide inputs at scale (they are address+flags, bounded by CAP).
- Evidence: `claude/FINDINGS.md` §Phase 1b commit table.

### `Spans` u32 packing (Phase 1b)
- Idea: pack span offsets as u32 to shrink batch rows during p-series work.
- Where: `vt11/claude-pens` working tree, reverted before commit.
- Result: no gain (unverified magnitude; recorded only as "no gain").
- Verdict: rejected in Phase 1b; the same idea later fixed a Phase 2 regression ("dense-counter resize 0.83×": `Row` back to 24 bytes with u32 `Span` offsets).
- Why: in Phase 1b the row size was not on the critical path; in Phase 2 the 56-byte `Row` cost `short` 4% and resize via heap state.
- Revisit if: n/a (adopted later in a different context).
- Evidence: Phase 1b transcript summary; `claude/PHASE2.md` "dense-counter resize", "short".

### Out-of-line archive (p3)
- Idea: keep the styled archive cases out of line so the plain `save_ascii` call stays specialised (suspected cause of the plain-ASCII regression).
- Where: `vt11/claude-pens` working tree (p3), reverted.
- Result: worse; and an earlier "styled cases into out-of-line helpers" attempt on c10 was no better.
- Verdict: rejected.
- Why: the plain-ASCII regression was lab `getenv` ("Bisected plain-ASCII 3–5% regression"), not inlining.
- Revisit if: never for that regression.
- Evidence: `claude/FINDINGS.md` §Phase 1b "Plain-ASCII 3–5% regression".

### Ceiling build: no style storage (`nostyle`)
- Idea: prove or refute the live-grid pen-cell conversion cheaply: make `State::intern` return None so no `Rc<Style>` exists anywhere (pen, cells, runs, history).
- Where: throwaway build, not committed; median of 3 locked runs (rotate.py cannot be used: output changes).
- Result: over p6: btop 1.69×, dense-counter 1.65×, gitlog 1.32×, nvim 1.23–1.24×, bat 1.20×, gitdiff 1.17×, rustc 1.17×, ls 1.06×, less 1.02×.
- Verdict: rejected (live-grid pen cells not proposed).
- Why: even zero-cost styles cannot reach 10× on any real corpus, and the conversion changes the internal `RowRead::cells()` contract used by hosted, snapshot and alt-screen readers.
- Revisit if: a profile shows `Rc<Style>` refcounting above ~40% on a real workload.
- Evidence: `claude/runs/ceilings.txt`, `claude/FINDINGS.md` §Phase 1b "Ceilings".

### Ceiling build: no history archiving (`noarch`) and the flat arena
- Idea: bound the value of a flat text/run arena for history: make `Grid::archive` return immediately.
- Where: throwaway build, not committed; single locked runs.
- Result: over p6: dense-counter 1.06×, rustc 1.03×, bat 1.03×, gitdiff 1.32×, ls 1.64×.
- Verdict: rejected (history arena not built).
- Why: most of the archive cost is the copy itself, which an arena still does.
- Revisit if: history becomes lazily materialized (raw-byte ring, kitty-style) rather than re-laid out.
- Evidence: `claude/runs/ceilings.txt`.

### Bisected plain-ASCII 3–5% regression (lab `getenv`)
- Idea: plain ASCII fill was 3–5% slower (`short`, `full`, `entropy`, 5/5) since c1. Bisect instruction counts across lab binaries with reps 2 vs 6 to isolate ingest.
- Where: lab fix 6b87352 (`LAB_BAIL` read once via `LazyLock`).
- Result: `getenv` was 6.9M instructions (2.5%) from the lab `LAB_BAIL` check on every bail. After the fix ingest used 0.6% fewer instructions than base; short/full/entropy fill 1.01/0.99/1.01 mixed.
- Verdict: adopted (lab fix; the env read never reached a PR).
- Why: instrumentation, not the fast path.
- Revisit if: never; lab env reads must be cached or compiled out.
- Evidence: `claude/runs/ascii-p1.txt`, `claude/runs/ascii-p2.txt`, `claude/FINDINGS.md` §Phase 1b.

### Rozi dense reattach bimodality
- Idea: dense reattach was bimodal on lab builds (p6: 3/5 at 35–40 ms, 2/5 at 102–109 ms). Phase 1b called it a PR blocker and suspected a read-boundary or sync case in the client.
- Where: `claude/rozi/stages-p6.jsonl`, Phase 2 `claude/runs/p2-reattach.jsonl`.
- Result: Phase 2 found the same modes on base 58d2d98 (92/127/100/123/92 ms). First frame tracks client CPU (correlation 1.00 base, 0.98 pr4) for the same 12,144,636 replay bytes, while PR 4 halves the server fill (104 → 58 ms).
- Verdict: inconclusive (outside these PRs).
- Why: the modes are in Rozi's client path, not in Native ingest; not profiled further.
- Revisit if: Rozi client reattach latency becomes a target; profile the client with per-read counters.
- Evidence: `claude/PHASE2.md` "Reattach".

## 5. Other engine ideas

### SIMD UTF-8 validation (`simdutf8`, c8)
- Idea: Latin restore spent 19–26% in std `from_utf8`; try simdutf8.
- Where: lab build c8 (not committed).
- Result: restore µs c7 vs c8: rozi-latin 1540 vs 1527, rozi-han 1672 vs 1620, bat 2646 vs 2695 (0.98–1.02×, mixed).
- Verdict: rejected.
- Why: the validated rows are shorter than 64 bytes, where simdutf8 delegates to std (its docs).
- Revisit if: validation moves to whole-record or whole-read granularity.
- Evidence: `claude/runs/utf8.jsonl`, `claude/FINDINGS.md` §1 item 5, §3.6.

### Native dispatch of common TUI CSIs
- Idea: after c10, non-SGR CSI through vte `Perform` (CUP, EL, ED, ECH, CUx, DECSET 25, DECSCUSR) is 35–48% of nvim and btop profiles; dispatch them in `ingest_runs`.
- Where: not built; profiles `claude/profiles/c1-nvim-page.*`, `c1-btop.*`, `p6-nvim-page.data`, `p6-btop.data`.
- Result: estimated 1.3–2× on TUIs.
- Verdict: deferred.
- Why: the largest remaining engine lever for TUIs, but not 10×, and out of Phase 2 scope.
- Revisit if: TUI ingest becomes a goal again; this is the next engine PR.
- Evidence: `claude/FINDINGS.md` §1 item 2, §Phase 1b PR split item 6.

### Decoded viewport row cache for packed-history scroll
- Idea: vt10's packed-history scroll regression (+9–13%): cache decoded rows keyed by `(history generation, row index)`, invalidated on push and evict.
- Where: not built.
- Result: none; the lab branch was neutral on scroll (1.02× mixed).
- Verdict: deferred.
- Why: Phase 1 time went to the parser and styled path.
- Revisit if: scroll latency on packed history is reported.
- Evidence: `claude/FINDINGS.md` §1 item 4, §3 "Not investigated".

### vt10 open regressions (NFD-64, mixed-54 replay, `short` replay +14.5%)
- Idea: listed in the workstream brief.
- Where: not investigated.
- Result: lab branch within ±6% on related lifecycle cases.
- Verdict: deferred.
- Why: lower priority than the 10× hunt.
- Revisit if: a vt10 follow-up PR is scheduled.
- Evidence: `claude/FINDINGS.md` §3 "Not investigated".

### Binary history import for reattach
- Idea: Latin and Han history ingest at ~550–590 MB/s already; only not parsing gives a further 10×.
- Where: left to agy (TLNH); measured in reviews (section 10).
- Result: estimated ~2× Latin, 5× dense end to end in Phase 1; agy's TLNH reached 14× usable on 1-pane dense.
- Verdict: deferred to workstream B.
- Why: protocol work, not engine work.
- Revisit if: n/a (agy's PRs).
- Evidence: `claude/FINDINGS.md` §1 item 6, §2 "What blocks".

## 6. Phase 2: regressions fixed before opening #681 (builds f1–f9)

### Counted `Again` rows instead of per-batch repaint (dense identical restore 0.81×)
- Idea: `ingest_styled` emitted one batch row per copy and repainted the live rows on every 512-row flush (~98 flushes × 31 rows), and it preempted `repeat_styled`. Make a run of copies one counted row.
- Where: `vt11/native-final` f-series; PR #681 `Row::Again(span, n)`.
- Result: part of restore 0.81 → 1.00 (with the next entry).
- Verdict: adopted (#681).
- Why: identical rows must cost one paint and one shared base.
- Revisit if: never.
- Evidence: `claude/runs/p2-reg9.jsonl`, `claude/PHASE2.md`.

### Block-wise self-compare to count copies (`copies`)
- Idea: the remaining dense restore gap was `bcmp` layout sensitivity with 50k one-record calls. Count copies by comparing the input with itself one record later, in blocks doubling up to 64 KiB; reuse it in `repeat_styled`.
- Where: f-series commit 1042f73; PR #681 `copies()` with test `copies_counts_whole_records_only`.
- Result: dense restore 1.00 (was 0.81), `runs/p2-reg9`.
- Verdict: adopted (#681).
- Why: one long compare instead of 50k short ones.
- Revisit if: never.
- Evidence: `claude/runs/p2-reg9.jsonl`.

### Export: cache "runs change text" per base record
- Idea: export 0.85× on dense with identical history structure (instrumented build `life-ib0`/`life-if1`: same patch counts, one fallback). `push_saved_text` had +16% instructions and +35% cycles: every patch re-scanned its base's 120 runs for text-changing styles.
- Where: PR #681 `TextCache::plain_runs`.
- Result: export 2.3–2.5× faster than base (was 0.85×).
- Verdict: adopted (#681).
- Why: a per-base property was computed per row.
- Revisit if: never.
- Evidence: `claude/PHASE2.md` "Export 0.85", `claude/scripts/instr.sh`.

### dense-counter resize 0.83×: glibc heap state (`p2-tun`, `p2-notrim`, `p2-nr*`)
- Idea: resize was slower with identical data and structure. Test glibc tunables (`trim_threshold`, `mmap_threshold`) and builds that skip the restore stage (`b0nr`/`f4nr`).
- Where: `claude/runs/p2-tun*`, `p2-notrim*`, `p2-nr*`.
- Result: with trim pinned or restore skipped the ratio was 0.97. Fixed for real by building runs per row from pen ids (no cloned `Run` per run, ~1 MiB per flush) and `Row` back to 24 bytes (`Span` with u32 offsets): resize 1.00.
- Verdict: adopted (#681; the tunables were diagnosis only).
- Why: earlier stages' allocation pattern decided whether glibc trimmed before resize.
- Revisit if: a later stage regresses with identical data: check heap state first.
- Evidence: `claude/PHASE2.md` "dense-counter resize", test `batch_rows_stay_small`.

### Emoji 0.94×: Unicode gate and `#[inline]` hints
- Idea: two causes: the ASCII pre-check on every Unicode line, and codegen (the grown parser moved Unicode helpers into calls). Skip the batch after a record that printed Unicode; add `#[inline]` to `damage`, `add_row`, `starts_after`, `extension_width`, `cluster::Cache::apply`.
- Where: PR #681 (`unicode` flag in `ingest_runs`, inline hints).
- Result: emoji fill 0.98 mixed (was 0.94), restore 0.99 mixed (was 0.92); instructions 3.098G vs b0 3.104G.
- Verdict: adopted (#681).
- Why: the next record after Unicode is most likely Unicode too.
- Revisit if: emoji regresses again; compare instruction counts first.
- Evidence: `claude/runs/p2-reg9.jsonl`, `claude/PHASE2.md`.

### Codegen-units=1 control builds
- Idea: decide whether a 2–6% cell is code or layout by building both sides with `CARGO_PROFILE_BENCH_CODEGEN_UNITS=1`.
- Where: bins `life-b0c1`, `life-pr1c1`, `life-pr4c1`; `claude/runs/p2-c1*`, `p2-q-c1.txt`.
- Result: full/short/clusters 0.94–0.97× became 0.98–1.0× under CGU=1.
- Verdict: adopted (as a method).
- Why: separates real work from partitioning effects.
- Revisit if: never: use it before chasing a sub-5% cell.
- Evidence: `claude/runs/p2-q-c1.txt`, #681 body "Remaining regressions".

### Stash bug found by the historical qualification (seed 565)
- Idea: the scratch branch 54d1b40 failed `qualify.py` at reflow (20 of 10,000 seeds). A transition-cache hit did not update `screen.pen`, so the batch's `scroll` built blank rows from a stale pen (bg 46).
- Where: PR #681 `flush` sets `screen.pen` before `append_lines`; records added to the "styled records into history" scenario.
- Result: 2268e9e and later passed qualification; the scenario fails without the fix.
- Verdict: adopted (#681).
- Why: correctness.
- Revisit if: never.
- Evidence: `claude/PHASE2.md` "Qualification".

## 7. Phase 2: pen-table memory and truecolor (#681, after agy's review)

### Trim the pen table after each batch and at end of read (8192e3a, bin n4)
- Idea: agy measured +83 MiB across 8 panes: one 65k-colour read kept every pen alive. Clear the table once it holds more than 4,096 pens, after each batch and at the end of `ingest_styled`.
- Where: PR #681 8192e3a; test `many_pens_in_one_read_stay_bounded` (fails without the trims).
- Result: retained +5.8 MiB (base +2.3 MiB). Truecolor ingest 0.85× (64 KiB) and 0.82× (4 KiB) vs base.
- Verdict: superseded by the next two entries.
- Why: each trim reset the HashMap, so every batch paid `reserve_rehash`.
- Revisit if: never.
- Evidence: `claude/runs/p3-tc.txt`, `claude/runs/p4-pens-rss.tsv`.

### Keep allocations across trims ("fill" variant, dbae157, bin n4b)
- Idea: `trim()` truncates `cells`, clears `ids` and refills the cache in place, keeping capacity.
- Where: PR #681 dbae157.
- Result: truecolor 0.91× (64 KiB) and 0.94× (4 KiB) vs base (`p3-tc`); retained +6.4 MiB.
- Verdict: adopted, then extended with KEEP.
- Why: removes the per-batch rehash.
- Revisit if: never.
- Evidence: `claude/runs/p3-tc.txt`, `claude/runs/p3-tc2.txt`.

### Drop the transition cache on trim (bin n4c)
- Idea: free the cache (`cache = None`) on trim instead of refilling it.
- Where: working tree, reverted.
- Result: truecolor 0.89× (64 KiB) and 0.88× (4 KiB) vs base, worse than n4b (0.94–0.95 in the same run).
- Verdict: rejected.
- Why: reallocating the cache per batch costs more than refilling it.
- Revisit if: never.
- Evidence: `claude/runs/p3-tc2.txt`.

### Release the table at end of read past KEEP=1024 (2b35399, bin n4g)
- Idea: bound what stays alive between reads: reset the whole table if it holds more than 1,024 pens or the map grew past 2×CAP.
- Where: PR #681 2b35399 `Pens::release`.
- Result: retained +3.2 MiB across 8 panes at 24×120, scrollback 100 (base +2.3, 8192e3a +5.8, reviewed head +83 per agy). Truecolor 0.94× (64 KiB) and 0.86× (4 KiB) vs base (`p4-keep`).
- Verdict: adopted (#681).
- Why: bounded memory with most of the truecolor recovery.
- Revisit if: truecolor gradients become a real workload; real truecolor output (bat, btop) reuses pens and gains 1.2–1.7×.
- Evidence: `claude/runs/p4-keep.txt`, `claude/runs/p4-pens-rss2.tsv`, #681 body.

### Clone the previous painted row for repeated `Again` rows (agy nit 2)
- Idea: paint visible copies of a repeated row by cloning the previous painted row instead of walking its runs.
- Where: not applied.
- Result: agy measured 0.95× (1/5) on one 4 KiB identical-row workload; 120-run rows gain with the current code.
- Verdict: rejected.
- Why: the current path wins on many-run rows.
- Revisit if: identical plain rows become a hot workload.
- Evidence: `claude/PHASE2.md` "Open issues", #681 body.

## 8. Phase 2 final fix pass: `short:64` regression in #681 (rq_84082f3ad352024d)

Workload: lifecycle `short` at 64-byte reads; qualification found 5.19 → 6.97 ms fill (+34%) and roll +38%,
bisected to #681. Base `life-b0`, current head `life-n4g` (2b35399). All variants keep digests equal.

### Gate on ≥4 complete records after the CRLF (n4h)
- Idea: skip the batch unless `memchr` finds at least 4 more newlines in the rest of the read.
- Where: local commit 77646c2 (amended away), `parser.rs` `amortizes_batch`.
- Result: short:64 fill 5.65–5.91 ms vs b0 4.98–5.06 and n4g 6.91–7.11 (3 rotations, `fix-quick3`).
- Verdict: rejected.
- Why: recovers only half; the counting scan itself costs per CRLF.
- Revisit if: never.
- Evidence: `claude/runs/fix-quick*.jsonl`.

### Gate on ≥256 bytes left after the CRLF (n4i)
- Idea: O(1) check `rest.len() >= 256`.
- Where: local amend fb28133 (gone), `parser.rs`.
- Result: short:64 fill 5.55–5.66 ms (`fix-quick4/5`).
- Verdict: rejected (alone).
- Why: profile showed the inlined `ingest_styled` still slowed the per-record loop.
- Revisit if: never.
- Evidence: `claude/runs/fix-quick4.jsonl`, `fix-quick5.jsonl`.

### Whole `ingest_styled` out of line (n4j/n4k, dc7cf81)
- Idea: `#[inline(never)]` on `ingest_styled` plus the rest gate.
- Where: dc7cf81 (not pushed).
- Result: short:64 fill 5.18 ms (b0 5.11). But rozi-latin 0.97×/0.95× (4 KiB/64 KiB, 0/9) and build fill 0.88–0.94× vs n4g.
- Verdict: rejected.
- Why: Latin ASCII records still call it and are rejected early; out of line every call paid the big prologue.
- Revisit if: never.
- Evidence: `claude/runs/p7-chk2.jsonl`, `claude/runs/fin-life.jsonl`.

### Split: cheap checks inline, batch body out of line, rest gate (n4l/n4f, 0c7e526)
- Idea: keep `ingest_styled`'s rejections inline and move only `styled_batch` out of line.
- Where: 0c7e526 (not pushed); checks and qualify.py passed on it.
- Result: rozi-latin back to parity; short:64 5.24 ms; build fill 15.2 vs n4g 14.2 ms (0.93×, 0/9 in `fin-life2`).
- Verdict: rejected.
- Why: build's ~50-byte records put the last few records of every 4 KiB read under the 256-byte rest gate, onto the slow path.
- Revisit if: never.
- Evidence: `claude/runs/fin-life.md`, `claude/runs/fin-life2.jsonl`.

### Read-length gate at entry plus split (n4m/n4z, 1b4fcf6)
- Idea: decide once per `ingest_runs` entry: `bytes.len() >= 256` (a local), so a 64-byte read never batches and a 4 KiB read batches every record.
- Where: #681 commit 1b4fcf6 (pushed, fast-forward from 2b35399).
- Result: short:64 fill 5351 µs (b0 5098, n4g 7008), roll 5011 (4563, 6756); 9-rotation recheck fill 5244 vs b0 5141 vs n4g 6996. Gains kept: dense-counter 7.82×, build 1.47× (0.98× vs n4g), corpus within 0.98–1.04× of n4g. emoji 0.95× and rozi-latin 64 KiB 0.95× vs n4g (0/9). Checks, 5797 workspace tests and qualify.py passed.
- Verdict: adopted (#681).
- Why: matches the request ("skip when a read is too short") and keeps build level.
- Revisit if: the emoji/rozi-latin 5% is confirmed as real work rather than layout.
- Evidence: `claude/runs/z-life.md`, `z-4k.md`, `z-64k.md`, `z-chk-*.jsonl`, `qual/validation/qualification-1b4fcf6….log`.

### Gate flag stored on the parser instead of a local (n4n)
- Idea: the n4z `batch` local stays live across the per-record loop; a field load only at a bottom-row CRLF might free a register for the Unicode path.
- Where: local wip commit, reset away.
- Result: emoji fill 37.1 ms vs n4g 35.8 (−3.6%, was −5% on n4z); build 15.0 vs 14.0 ms (−7%); rozi-latin parity (9 rotations, `n-chk-*`).
- Verdict: rejected.
- Why: moves the loss to build instead of removing it, which points to layout (not verified with CGU=1).
- Revisit if: someone runs both under CGU=1 and the emoji loss survives.
- Evidence: `claude/runs/n-chk-life.jsonl`, `claude/runs/n-chk-corp.jsonl`.

## 9. Process entries

### PR split from the scratch branch
- Idea: build everything on one scratch branch (`vt11/native-final`, 54d1b40), resolve regressions there (f1–f9), then split into four stacked, independently testable PRs.
- Where: #678 run path, #679 sync frames, #680 inline SGR, #681 styled history, stacked on #674.
- Result: PR CI 11/11 green on each; agy approved PRs 1–3 and PR 4 after the pen-table change.
- Verdict: adopted.
- Why: each PR has its own scenario test and tables; regressions are attributable per PR (e.g. PR 1 Cyrillic, PR 2 layout).
- Revisit if: n/a.
- Evidence: `claude/PHASE2.md` "Branches", `claude/prs/pr{1..4}.md`.

### FINISH.md integrated qualification (stopped)
- Idea: one integrated qualification of all vt11 PRs (my stack + agy's) with apps, memory, Rozi and SSH-simulated runs.
- Where: `claude/final/` (build.sh, bench.py with `SIM_SSH` relay, run-rozi.sh, run-apps.sh, memory.py; worktrees `final/wt-int` d980e105, `final/wt-v9`).
- Result: partial raw data (`final/raw/one.jsonl` 120 records, `four.jsonl` 36); stopped on orchestrator order because an author should not grade their own work.
- Verdict: inconclusive (handed to an independent agent; see `qual/REPORT.md`).
- Why: independence of the qualification.
- Revisit if: n/a.
- Evidence: `claude/final/STATE.md`.

## 10. Reviews of agy's work

### Review of workstream B, Phase 1 (`vt11/agy-lab`)
- Idea: reproduce agy's reattach and live-flood headlines and review the TLNH/TLVD protocol. Added a `usable` probe (type `¤` after first frame, time the echo).
- Where: `claude/review/` (builds agybase/agynew/combo, `run.sh`, `run-live.sh`, `mismatch.py`); hostile-payload test on `vt11/claude-review` c5a1db4.
- Result: 1-pane dense 14.2× usable (5/5), 4-pane dense 11.8× usable vs claimed 25.86× first frame; Latin 1.95× usable vs claimed 4.86×. Drain fix = all of tiny's 2.69×. Engine-mismatch reattach loop (92/339 seeds in 1/4 s vs 2/2 base); 3 decoder panics; unbounded reassembly. p6+TLVD live flood 2.70× vs projected ~9.6×.
- Verdict: dense TLNH and drain fix hold; Latin overstated; protocol not production-ready; live-flood projection refuted.
- Why: first frame under viewport-first does not mean usable; TLVD parity compared the server with itself.
- Revisit if: n/a (fed agy's Phase 2 PRs).
- Evidence: `claude/FINDINGS.md` "Review of B", `claude/review/raw/`.

### Review: `perf/skip-settled-startup-drain` (b020d8a)
- Idea: check the 10 ms startup drain skip for stray DA1/DSR leaks and timeout paths.
- Where: `claude/review-drain/`, `claude/review-drain.md`.
- Result: first frame 11.61 → 1.65 ms (7/7) on a host that answers; on an image build whose host never answers `CSI 5 n`, exit after `q` became 1.55 → 501.7 ms.
- Verdict: approve after one change (timeouts must not arm the exit flush, or document it).
- Why: unintended exit-time behaviour change.
- Revisit if: n/a.
- Evidence: `claude/review-drain.md`.

### Review: rozi `perf/seed-pump-active-first` (b0f325c3)
- Idea: check ordering, fairness and backpressure of the active-first seed pump.
- Where: `claude/review-seed/`, `claude/review-seed-pump.md`.
- Result: Native 8-pane first frame 1.72× faster; usable and full history did not regress (Native, Ghostty); agy's Ghostty usable regression did not reproduce; Rozi tests 246/246.
- Verdict: approve after one change (low-water mark for the busy-poll under slow-drain backpressure, from code reading, not reproduced).
- Why: the runnable predicate keeps the server polling without progress.
- Revisit if: n/a.
- Evidence: `claude/review-seed-pump.md`.

### Review: rozi `perf/stream-capture-json` (46ffe50b)
- Idea: zero-clone capture responses and streamed JSON.
- Where: `claude/review-stream/`, `claude/review-stream-capture.md`.
- Result: byte-identical output on UI, headless and remote paths incl. the 8 MiB limit; client PSS peak 102.6 → 84.9 MiB (5/5).
- Verdict: approve (recommended fix: `BufWriter::drop` retries after a write error, keeping a stalled reader's thread 3 s longer).
- Why: correct and measurably cheaper.
- Revisit if: n/a.
- Evidence: `claude/review-stream-capture.md`.

### Review: `fix/replay-modify-other-keys` (a8d6e29)
- Idea: replay `CSI > 4 ; n m` when a program set modifyOtherKeys.
- Where: `claude/review-mok/`, `claude/review-mok.md`.
- Result: ordering vs RIS and alt screen correct; a negative control (revert `write_modes`) fails the test; a probe across engines listed pre-existing replay gaps (DECSTBM, DECOM, DECSC, charsets, kitty stack, XTSAVE).
- Verdict: approve (nit: the test covers only the default engine in CI).
- Why: small, correct, tested.
- Revisit if: the pre-existing replay gaps are scheduled.
- Evidence: `claude/review-mok.md`.

### Review: `perf/native-binary-history-snapshot` (TLNH, 93a8f96)
- Idea: re-check every Phase 1 TLNH finding in tui-lipan's scope, fuzz the decoders, and merge with my PR 4.
- Where: `claude/review-tlnh/{clean,pr,merged}`, `claude/review-tlnh.md`.
- Result: 0 panics on 20 hostile payloads; 3.2M seeded fuzz executions, 0 crashes; round trips identical on 15 corpora alone and merged with PR 4; emoji UI-thread gain reproduced (28.3× vs 28.2×). A 40-column row could render 80 columns.
- Verdict: approve after one change (validate decoded cell widths) plus docs.
- Why: width validation was the remaining unsafe path.
- Revisit if: n/a.
- Evidence: `claude/review-tlnh.md`.

### Review: rozi `perf/viewport-first-binary-attach` (0320c147), round 1
- Idea: verify Phase 1 Rozi items (mismatch loop, reassembly cap, versioned capability, resize race, Kitty `sb=0`) and the dense headline.
- Where: `claude/review-vp/`, `claude/review-vp-attach.md`.
- Result: all Phase 1 Rozi items fixed except `--remote` (not run); 8-pane dense first frame 26.2 ms (25.0×), usable 27.4 ms. 1-pane Latin echo 31 ms vs 0.5 ms (usable 0.91× vs parent); TLNH Latin decode 24.0 ms vs 15.0 ms VT restore, on the reader thread. Search right after attach said "No matches" for Latin history (3/3).
- Verdict: request changes (two required, four should-fix).
- Why: painted is not usable on large non-dense histories; search never rescans.
- Revisit if: n/a (round 2 below).
- Evidence: `claude/review-vp-attach.md`.

### Review: rozi PR 5 fixes 54e6a659 + tl 1c509cf, round 2
- Idea: verify the round-1 fixes, `--remote`, and the new async decode worker for ordering defects.
- Where: `claude/review-vp/` (`build2.sh`, `src-fault2` fault injection, `race-test.patch`), `claude/review-vp-attach-2.md`.
- Result: R1 fixed for Latin (1-pane echo 2.8 ms, usable 1.87×), R2 12/12, S1–S4 fixed, `--remote` 18/18, version mixes 16/16. New: N1, `clear` during hydration resurrects history on the client (6/14 Latin runs vs 0/14 on 0320c147); N2, a decoded snapshot delivered after a later same-generation PaneReset (unit test 10/10). Should-fix: Han 8-pane hitches 28–46 ms, corrupt/truncate fall back twice (24 MB), Han complete 0.96× and +11 MB PSS, exit during phase 2 may leave "Loading history".
- Verdict: request changes.
- Why: two new ordering defects from the async worker.
- Revisit if: n/a.
- Evidence: `claude/review-vp-attach-2.md`, `claude/review-vp/raw/r2-*`.

## Measurement pitfalls

- **ASLR-dependent cache collisions.** The first SGR transition cache XORed the style address into the slot hash, so the same input missed 0 or 1.7M times depending on heap layout. This explains the ±40% single-run noise of Phase 1. Fixed by mixing the address before folding (e527dfc).
- **`getenv` in lab instrumentation.** The lab `LAB_BAIL` check called `std::env::var_os` on every bail: 2.5% of instructions and the whole "plain ASCII 3–5%" regression. Cache env reads once or compile them out; production code has no lab env vars.
- **First frame vs usable.** Under viewport-first attach the first-frame marker proves only that the viewport is painted. A typed-echo probe (`usable`) or a full capture is the fair comparison with vt10's reattach end. Ratios differed by up to 2× (4-pane dense 26.7× first frame vs 11.8× usable).
- **Server-vs-server parity.** With `LiveViewportDiff` negotiated, the client forwards `capture-pane` to the server, so `srv_cap == cli_cap` compared the server with itself and hid missing client history.
- **glibc heap state between bench stages.** dense-counter resize 0.83× with identical data came from whether glibc trimmed after the restore stage; `GLIBC_TUNABLES` trim/mmap pinning or skipping restore moved it to 0.97×.
- **Code layout.** Cells of 2–7% moved between variants with no change on their path (PR 2 alone 0.93–0.97×; #681 fix variants trading emoji against build). Check `perf stat` instructions vs cycles and a `codegen-units=1` build before chasing them.
- **Concurrent builds and qualification on other cores.** Corpus rotations run while checks and `qualify.py` compiled were bimodal (1.5–2× slow rotations on all binaries). Rerunning on a quiet machine removed the outliers; the lock serialises benches only, not other work.
- **Single runs.** One binary swung 89–131 ms on dense-counter in Phase 1; decide only from interleaved rotations with pair agreement.
- **Rozi dense reattach bimodality.** Modes of ~90 and ~120 ms appear on base and every build; first frame follows client CPU. Do not attribute it to engine changes without client profiling.
- **Other agents' locked runs.** Phase 1 Rozi absolute times were higher than vt10's (Latin 33 → 40 ms) while another agent's locked runs alternated with mine; compare only within one table.
- **Digest-asserting harness vs ceiling builds.** `rotate.py` asserts equal digests, so output-changing ceiling builds (`nostyle`) need a separate median-of-3 loop.
- **`NO_COLOR` in the shell.** Two `default_background_tests` failed only because `NO_COLOR=1` was set; run ANSI assertions with `env -u NO_COLOR`.
- **perf without frame pointers.** `perf record -g` gave no call chains; use `--call-graph dwarf`.
- **Missing corpus file.** `p2-q-corp` crashed after one rotation because `clusters.raw` did not exist; check inputs before a long chain.
- **`qual/baseline` is a symlink to my PR worktree.** Checking out other commits there for an integrated build detached the PR branch, and relative `git worktree add` paths landed outside the results dir; use absolute paths and a separate worktree.
- **Fault injection placement.** Injecting an invalid flag before the encoder's validation produced a reconnect loop that grew to 7.3 GB, which measured the injection rather than the client; inject after validation.
- **Coalescing frames hide races.** The first N2 race test never fired because pane output frames coalesce; non-coalescing PaneReset control frames for another pane with a small mailbox reproduced it 10/10.

---

## Rozi transport and captures

Part B was written by agy (workstream B).

Complete log of every experiment, prototype, variant, measurement method, review-driven fix, and cross-review performed in vt11 (Phases 1, 1b, 2, and final qualification fix pass). Unless noted, timed benchmarks ran under `flock vt11-results/bench.lock taskset -c 6` with interleaved rotations.

---

## Startup Latency

### 1. Skip 10 ms response-drain sleep via existing `STARTUP_REPLY_OUTSTANDING` flag (v1)
- Idea: Pass a 0 ms poll timeout in `drain_pending_terminal_responses()` when startup capability probes already settled, reusing `STARTUP_REPLY_OUTSTANDING` to track color/image probe timeouts.
- Where: `vt11/agy-lab` (`cb0f829`) and `perf/skip-settled-startup-drain` (`b020d8a`), `tui-lipan/src/style/terminal_colors.rs`, `agy/scripts/bench_p2_drain.py`.
- Result: First frame `11.89 → 1.73 ms` default (6.85×, 7/7) and `11.93 → 1.68 ms` image (7.09×, 7/7) on CPU 6, but Claude's cross-review measured `DROP_DSR` teardown exit regressing `1.55 → 501.7 ms` on image builds.
- Verdict: rejected (superseded by entry #2).
- Why: `exit_flush_plan` also reads `STARTUP_REPLY_OUTSTANDING`, so arming it on color/image probe timeouts or runtime color refreshes triggered a 500 ms exit wait on hosts that never answer DSR.
- Revisit if: never: drain grace and exit-flush policy have distinct lifetimes and must not share one flag.
- Evidence: `vt11-results/agy/PHASE2.md`, `vt11-results/claude/review-drain.md`, `vt11-results/agy/raw/p2_drain_bench.json`.

### 2. Drain-only `STARTUP_PROBE_UNSETTLED` flag for settled startup drain
- Idea: Separate startup-drain settlement into a dedicated `STARTUP_PROBE_UNSETTLED` flag reset in `query_host_capabilities_with`, keeping `STARTUP_REPLY_OUTSTANDING` untouched for `exit_flush_plan`.
- Where: `perf/skip-settled-startup-drain` (`dcd6e1c`), `tui-lipan/src/style/terminal_colors.rs`, `agy/scripts/bench_p2_drain.py`.
- Result: First frame `11.33 → 1.25 ms` default (7/7), `11.38 → 1.28 ms` image (7/7), `DROP_DSR` exit `1.48 → 1.47 ms` (CPU 6); Claude reproduced `11.61 → 1.65 ms` default and `11.55 → 1.52 ms` image (7/7, CPU 4).
- Verdict: adopted (tui-lipan#676).
- Why: Removes the 10 ms fixed startup floor on every Rozi/`tui-lipan` TUI launch with zero exit-teardown regression and 11/11 CI green.
- Revisit if: n/a (shipped in draft PR).
- Evidence: https://github.com/tui-lipan/tui-lipan/pull/676, `vt11-results/agy/PHASE2.md`.

### 3. Overlap `StartupTasks` with terminal setup at client launch
- Idea: Launch client startup tasks in parallel with terminal initialization to shave more off the remaining 6.2 ms `tiny` attach floor.
- Where: `vt11/agy-lab` (`581565bc`), `rozi/src/app/startup.rs`, `agy/scripts/bench_reattach.py` (`VT11_OLD_STARTUP=1`).
- Result: `tiny` first frame `6.21 ms` (drain fix only) vs `6.26 ms` (drain fix + parallel `StartupTasks`), 5 rotations on CPU 6.
- Verdict: rejected.
- Why: Neutral on standard/empty configs (difference <0.1 ms, within noise); only helps when heavy disk/extension startup tasks exist and was unnecessary complexity for Phase 2.
- Revisit if: real-world profiling shows heavy extension/config loading blocking pre-attach startup.
- Evidence: `vt11-results/agy/FINDINGS.md` (§1A), `vt11-results/agy/raw/paired_startup_ablation.jsonl`.

---

## Attach Seed Pump, Framing & Replay Modes

### 4. Zero-sleep seed pump + active-workspace-first attach order (v1, no hysteresis or live bypass)
- Idea: Skip the 1 ms `SERVER_ACTIVE_WAIT` sleep whenever `has_runnable_seed_work()` is true and order attach seeds with the client's visible workspace ahead of hidden workspaces.
- Where: `perf/seed-pump-active-first` (`b0f325c3`), `rozi/src/session/server/{lease.rs,mod.rs,tests.rs}`, `agy/scripts/bench_p2_reattach.py`.
- Result: 8p `dense` (`--hidden-first`, CPU 6, 5 rot.): Ghostty first frame `1239.6 → 841.5 ms` (1.47×, 5/5), Alacritty `1315.5 → 779.3 ms` (1.69×, 5/5); 8p/16p `tiny` server seed duration `5.9–8.3×` faster. However, Ghostty `usable` regressed `1240.0 → 1302.5 ms` (echo 459 ms behind catch-up barrier).
- Verdict: rejected (superseded by entry #5).
- Why: Checking `available > frame_overhead` kept the loop spinning with tiny frames under a nearly full 4 MiB window, and live echo on already-seeded visible panes still queued behind hidden-pane replay.
- Revisit if: never: superseded by low-water hysteresis + live-output bypass.
- Evidence: `vt11-results/agy/PHASE2.md`, `vt11-results/claude/review-seed-pump.md`, `vt11-results/agy/raw/p2_seed_pump_8p_hidden_first.jsonl`.

### 5. Seed pump low-water hysteresis + per-pane live-output bypass & outbox preemption
- Idea: Require `available >= min(SEED_CHUNK, remaining) + PANE_OUTPUT_FRAME_OVERHEAD` in `has_runnable_seed_work()`, and allow live output for `CatchingUp` panes with no queued catch-up to bypass the barrier and jump ahead of other panes' `SeedReplay` frames.
- Where: `perf/seed-pump-active-first` (`f674f513`), `rozi/src/session/server/{lease.rs,mod.rs,tests.rs}`, `agy/scripts/bench_p2_reattach.py`.
- Result: 8p `dense` (`--hidden-first`, CPU 6, 5 rot.): Ghostty ff `1422.2 → 817.5 ms` (1.74×, 5/5), usable `1422.7 → 1146.4 ms` (1.24×, 5/5); Native ff `680.5 → 395.8 ms` (1.72×, 5/5), usable `681.4 → 565.8 ms` (1.20×, 5/5); Alacritty ff `1313.2 → 876.3 ms` (1.50×, 5/5).
- Verdict: adopted (rozi#577).
- Why: Fixes slow-drain busy-polling and makes multi-workspace sessions both paint and respond earlier across all three engines with zero wire change.
- Revisit if: `SharedLayout` later carries per-client active workspace so restoring a non-default workspace gets the same priority.
- Evidence: https://github.com/tui-lipan/rozi/pull/577, `vt11-results/agy/raw/p2_seed_pump_v2_8p_hidden_first.jsonl`, `vt11-results/agy/raw/p2_seed_pump_v2_native_8p_hidden_first.jsonl`.

### 6. Zero-copy framing (`FrameDecoder` cursor / single-buffer encode) & dead `bytes.to_vec()` removal
- Idea: Replace `Vec::drain(..)` in `FrameDecoder` with a read cursor, encode frames into one buffer, and remove a redundant `bytes.to_vec()` clone on live PTY reads.
- Where: `vt11/agy-lab` (`79629034`), `rozi/src/session/protocol/framing.rs`, `rozi/src/session/server/panes.rs`, `agy/scripts/bench_live.py`.
- Result: Standalone local live flood wall time (CPU 6, 5 rot.): `1pane-dense` `153.7 → 150.2 ms` (1.02×), `1pane-latin` `54.7 → 55.3 ms` (0.99×), `4pane-hidden` `247.9 → 239.2 ms` (1.04×), `multiclient-dense` `273.8 → 271.0 ms` (1.01×).
- Verdict: deferred.
- Why: Only 1–4% standalone impact because VT parsing dominated live output; dropped from Phase 2 to keep PRs tight and high-leverage.
- Revisit if: server ingestion + live diff shrink parsing enough that socket framing shows up in profiles.
- Evidence: `vt11-results/agy/FINDINGS.md` (§1F, §3), `vt11-results/agy/raw/paired_live.jsonl`.

### 7. Emit `modifyOtherKeys` (`CSI > 4 ; N m`) in `TerminalScreen::write_modes()`
- Idea: Preserve `modifyOtherKeys` Level 1/2 across VT replay export on primary and alternate screens (pre-existing baseline gap found during Phase 1b adversarial audit).
- Where: `fix/replay-modify-other-keys` (`a8d6e29` → `0f90cd4` looping over all compiled engines), `tui-lipan/src/widgets/terminal/screen.rs`.
- Result: Replay parity passes across Native, Ghostty, and Alacritty (`replay_preserves_modify_other_keys_on_primary_and_alt_screens`); verified by qualifier's `replay_gaps.rs` probe across all 3 engines.
- Verdict: adopted (tui-lipan#677).
- Why: Small, zero-risk correctness fix for all engines that closed a real replay defect surfaced by Phase 1b testing.
- Revisit if: follow-up PRs close the remaining cross-engine replay gaps documented in #677 (kitty keyboard stack, XTSAVE mouse, G0 charset, DECSCUSR).
- Evidence: https://github.com/tui-lipan/tui-lipan/pull/677, `vt11-results/claude/review-mok.md`, `vt11-results/qual/REPORT.md`.

---

## Control captures and memory growth

### 8. Streaming zero-clone `capture-pane` JSON over 128 KiB `BufWriter` (v1)
- Idea: Move owned capture text directly into `serde_json::Value::String` (`ok_pane_capture`/`ok_ui_capture`), measure headless frame length with `CountingWriter`, and stream JSON via `serde_json::to_writer` over a 128 KiB `BufWriter`.
- Where: `perf/stream-capture-json` (`46ffe50b`), `rozi/src/{control.rs,ops/control.rs,ops/control_listener.rs,session/server/headless.rs}`, `agy/scripts/bench_p2_memory.py`.
- Result: Ghostty `default` client PSS drift `+20.81% → +2.75%` (−17.1 MiB peak, 5/5), `static` `+15.33% → −0.81%` (5/5); Alacritty `default` `+42.75% → +7.33%` (5/5), `static` `+38.80% → +4.03%` (5/5) on CPU 6.
- Verdict: rejected (superseded by entry #9).
- Why: Claude's cross-review caught that dropping `BufWriter` after a write error implicitly retried flushing buffered bytes against a stalled/broken control socket.
- Revisit if: never: superseded by `into_parts()` error handling.
- Evidence: `vt11-results/agy/PHASE2.md`, `vt11-results/claude/review-stream-capture.md`.

### 9. Streaming zero-clone `capture-pane` JSON with 64 KiB `BufWriter::into_parts()` non-retry
- Idea: Reduce buffer to 64 KiB and call `BufWriter::into_parts()` on error so `Drop` never retries writes after a transport error, pinned by a `CountingFailWriter` unit test.
- Where: `perf/stream-capture-json` (`cee3ec4c`), `rozi/src/{control.rs,ops/control.rs,ops/control_listener.rs,session/server/headless.rs}`.
- Result: Same PSS reduction as #8 (qualifier reproduced static 100× Native client PSS drift `+74% → +8%`, 3/3); `control` 100/100, `control_listener` 4/4, `headless` 57/57 passed.
- Verdict: adopted (rozi#578).
- Why: Eliminates per-capture `serde_json::to_value` + `to_string` peak allocations and glibc arena drift across all engines with identical wire JSON.
- Revisit if: n/a (shipped in draft PR).
- Evidence: https://github.com/tui-lipan/rozi/pull/578, `vt11-results/agy/raw/p2_stream_cap_{static,default_ghostty,alacritty}.jsonl`, `vt11-results/qual/REPORT.md`.

### 10. Single pooled control responder thread in `control_listener.rs`
- Idea: Replace per-request `std::thread::spawn` in `src/ops/control_listener.rs:30` with one reusable worker thread so the single ~1.35 MiB `PaneCapture.text` string stops being freed across threads.
- Where: design-only (analyzed from `rozi/src/ops/control_listener.rs:30` and `paired_mem_static_new.json`).
- Result: Estimated to eliminate the remaining `+2.1 MiB` (`+6.4%`) client PSS drift in `static` 100× captures (unmeasured).
- Verdict: deferred.
- Why: Streaming JSON (#9) already cut peak PSS by 16–18.5 MiB and drift by 4.6–7.5×; pooling threads adds concurrency/blocking edge cases for a small leftover.
- Revisit if: long-lived agent sessions serving thousands of captures show measurable residual client PSS creep.
- Evidence: `vt11-results/agy/FINDINGS.md` (§1G, §4 PR 4).

---

## Binary History Snapshots (`TLNH` / `TLVH`) & Viewport-First Attach

### 11. `TLNH` v1 Phase 1 prototype (no cell display-width validation, `sb=0` Kitty bug)
- Idea: Serialize Native's compressed `Grid::history` (`Full`, `Packed` + 128-slot `Dictionary`, `Patch` + deduplicated `Record` bases & `Style` table) directly as `TLNH` v1 and prepend it after Phase 1 viewport VT replay.
- Where: `vt11/agy-lab` (`da0f542`), `tui-lipan/src/widgets/terminal/screen/engine/native/grid/snapshot.rs` & `screen.rs`.
- Result: 1p `dense` `92.85 → 7.78 ms` (11.94×, 5/5), 4p `grid` `dense` `310.9 → 12.02 ms` (25.9×, 5/5), 8p `dense` `367.8 → 12.83 ms` (28.7×, 5/5) on CPU 6. However, Phase 1b caught Kitty image drop at `sb=0` (`srv=1 cli=0`), and Claude's PR 4 review found missing display-width validation on decode.
- Verdict: rejected (superseded by entry #12).
- Why: Hostile `TLNH` payloads could forge narrow/wide mismatches so a 40-col row rendered 80 display cols, and `history_size() > 0` skipped Kitty fallback at empty scrollback.
- Revisit if: never: superseded by hardened `TLNH` v1.
- Evidence: `vt11-results/agy/FINDINGS.md` (§1, Phase 1b Part A), `vt11-results/claude/review-tlnh.md`.

### 12. Hardened `TLNH` v1 codec + off-UI-thread `TerminalHistorySnapshot::decode` + sliced prepend
- Idea: Expose opaque `write_viewport_replay_bytes`, `write_history_snapshot`, `TerminalHistorySnapshot::decode` (`Send`), and work-budgeted `prepend_history_snapshot` with hard caps, full display-width/grapheme-cluster validation, Kitty `sb=0` fallback, and a `cargo-fuzz` target.
- Where: `perf/native-binary-history-snapshot` (`93a8f96` → `79ab0f3`), `tui-lipan/src/widgets/terminal/screen/engine/native/grid/snapshot.rs`, `fuzz/fuzz_targets/native_history_snapshot.rs`.
- Result: CPU 6 10k-row microbench (`raw/p2_tlnh_microbench.json`, 5 rot.): UI thread `2.20×` (`latin`), `9.19×` (`han`), `20.67×` (`wide`), `28.16×` (`emoji`), `30.30×` (`dense`), max UI slice `0.039–0.212 ms`; Claude reproduced 3.2M fuzz execs (0 crashes), 15 corpora byte-identical, UI thread `7.4–107×` (CPU 4); Codex ran 6.1M deeper fuzz execs (0 crashes).
- Verdict: adopted (tui-lipan#682).
- Why: Keeps `Grid` internals opaque behind a versioned blob, validates untrusted bytes off the UI thread, and avoids UI-thread stalls via bounded slices.
- Revisit if: Phase 3 flat-arena history adds a `TLNH` v2 page codec behind the same public API.
- Evidence: https://github.com/tui-lipan/tui-lipan/pull/682, `vt11-results/agy/PHASE2.md`, `vt11-results/claude/review-tlnh.md`.

### 13. Branchless `is_narrow_utf8_exact` decode fast path
- Idea: Speed up `validate_record_cells` on plain narrow UTF-8 rows (like 50k non-repetitive Latin) with a single-pass branchless validator matching `bulk::narrow_letters`, without changing the wire format.
- Where: `perf/native-binary-history-snapshot` (`1c509cf`), `tui-lipan/src/widgets/terminal/screen/engine/native/grid/snapshot.rs`.
- Result: Cut 50k non-repetitive Latin `TLNH` decode by ~20 ms (exhaustively verified equivalent across `U+0000..=U+07FF` in `narrow_utf8_fast_path_matches_full_width_validation`).
- Verdict: adopted (tui-lipan#682).
- Why: Zero wire change, exact Unicode equivalence, and directly eliminated the decode bottleneck on accented Latin text.
- Revisit if: n/a (shipped in #682).
- Evidence: https://github.com/tui-lipan/tui-lipan/pull/682, `vt11-results/agy/PHASE2.md`.

### 14. Shift absolute-line state (`semantic_marks`, `active_prompt_mark`, graphics) & bump `history_epoch` on prepend (B1 fix)
- Idea: Shift primary `semantic_marks`, `active_prompt_mark`, and retained `graphics` placement anchors/placeholder lifetimes by `prepended` rows and increment `history_epoch` inside `prepend_history_snapshot`.
- Where: `perf/native-binary-history-snapshot` (`8c4d14f`), `tui-lipan/src/widgets/terminal/{screen.rs,graphics.rs}` & `snapshot.rs` (`prepend_shifts_semantic_marks_prompt_and_survives_resize`).
- Result: Fixed Codex independent-review blocker B1 where a live OSC 133 prompt + resize after prepend wiped 33 of 40 history rows via `clear_prompt`; verified FIXED in Codex fix-check.
- Verdict: adopted (tui-lipan#682).
- Why: Prepending history changes every existing primary absolute line index; without shifting them, shell-integration prompt jumps and resize prompt-clear corrupt client history.
- Revisit if: consumer invalidation from per-slice `history_epoch` bumps ever becomes measurable.
- Evidence: https://github.com/tui-lipan/tui-lipan/pull/682, `vt11-results/codex-review/REVIEW.md`, `vt11-results/agy/FINAL.md`.

### 15. `history_clear_epoch()` monotonic guard against mid-hydration `clear`/`ED3`/`RIS` (N1 fix)
- Idea: Expose `TerminalScreen::history_clear_epoch()` bumped on every primary `CSI 3 J` (even at empty scrollback) and `RIS`/`reset()`, so server and client drop stale in-flight Phase 2 snapshots if the user clears history mid-hydration.
- Where: `tui-lipan#682` (`a1d8f51`) + `rozi#579` (`bad19c02`), `screen.rs`, `native.rs`, `rozi/src/session/server/lease.rs`, `rozi/src/pane/mod.rs`.
- Result: Eliminated N1 history resurrection (was 6/14 Latin runs on `54e6a659`); live `clear` at 0/5/15/30/60 ms after first frame and dense at 5 ms passed 6/6 (`client == server`, 1 line, 0 resurrected rows), plus unit test `clear_ed3_and_ris_before_or_during_hydration_never_resurrect_history`.
- Verdict: adopted (tui-lipan#682 + rozi#579).
- Why: Once live output preempts Phase 2 history, a live `clear` can land before hydration completes; `total_scrollback_rows` alone cannot detect a clear on an empty scrollback.
- Revisit if: Phase 1 viewport replay ever stops emitting exactly one leading `RIS` and zero `ED3` (assumed by client's `base + 2` guard).
- Evidence: `vt11-results/agy/FINAL.md`, `vt11-results/claude/review-vp-attach-2.md`.

### 16. Viewport-first binary attach v1 (decode on reader thread + hold live output behind pane history)
- Idea: Implement versioned `native-pane-snapshot-1`, Phase 1 viewport replay + Phase 2 chunked `TLNH`, bounded `HistorySnapshotReassembler`, and `RequestPaneReplay` fallback, decoding `TLNH` on the transport reader thread while holding live output for the streaming pane.
- Where: `perf/viewport-first-binary-attach` (`0320c147`), `rozi/src/session/{client.rs,server/lease.rs,protocol/*}`.
- Result: 8p `dense` ff `26.2 ms` (25.0×) / usable `27.4 ms` (23.1×), 9/9 E2E passed. However, Claude's round-1 review caught 31/22 ms Latin/Han echo stalls, 1p Latin usable `0.91×` vs parent, 8p Latin ~270 ms hitches, and scrollback search returning `"No matches"` right after attach (3/3).
- Verdict: rejected (superseded by entry #17).
- Why: Synchronous 24 ms `TLNH` decode on the transport reader stalled incoming live frames, holding live output delayed echo on non-repetitive panes, and search did not rescan when Phase 2 landed.
- Revisit if: never: superseded by dedicated decode worker + live-output preemption + search rescan.
- Evidence: `vt11-results/agy/PHASE2.md`, `vt11-results/claude/review-vp-attach.md`.

### 17. Dedicated `HistoryDecodeWorker` thread + live-output preemption (`SeedHistory`) + search rescan
- Idea: Move `TerminalHistorySnapshot::decode` to a per-connection worker thread, let live output preempt `OutboxClass::SeedHistory` in the outbox (without holding the streaming pane), add `history_pending` on `PaneReset` so search shows `"Loading history…"` and rescans on hydration, and fix S1–S4 (per-pane unknown-flag fallback, weighted mailbox accounting, shed resyncs reusing `TLNH`, fallback dedup).
- Where: `perf/viewport-first-binary-attach` (`54e6a659`), `rozi/src/{session/client.rs,session/server/lease.rs,session/server/mod.rs,ops/search.rs,update/session/pane_events.rs}`.
- Result: Locked CPU 6 v3 (`p2_vp_v3_{1p,8p}.jsonl`, 5 rot., vs parent `f674f513`): 1p Latin echo `30.9 → 1.59 ms`, usable `46.0 → 21.8 ms` (2.19×, 5/5); 8p Latin usable `476.3 → 30.4 ms` (15.6×, 5/5), `train_max` `270 → 8.05 ms`; 8p dense wire `1.79 MiB` (S3 fixed); `search-latin` 3/3 pass; `--remote` shim 3/3 pass.
- Verdict: adopted (rozi#579, hardened further by #18–#19).
- Why: Eliminated all reader-thread and live-output stalls on local 1p and 8p workloads while keeping per-pane fallback and bounded memory.
- Revisit if: S5 (8p echo-train tail `0.7–0.9 ms` p50, `8–19 ms` max) needs further profiling.
- Evidence: `vt11-results/agy/PHASE2.md`, `vt11-results/agy/p2_vp_v3_{1p,8p}.jsonl`, `vt11-results/claude/review-vp-attach-2.md`.

### 18. Mailbox-lock reset-epoch guard (N2) + pane exit during Phase 2 (S8) + decode worker stop flag
- Idea: Re-check per-pane reset epoch under the mailbox lock (`push_blocking_if`) so an async decoded snapshot can never land after a later same-generation `PaneReset`, clear `history_loading` + rescan search on pane exit, and give the decode worker its own stop flag so disconnect never hangs on join.
- Where: `perf/viewport-first-binary-attach` (`bad19c02`), `rozi/src/{session/client.rs,session/queue.rs,update/session/pane_events.rs,update/session/tests.rs}`.
- Result: Fixed N2 (was 10/10 failing under busy UI; new regression test `decoded_snapshot_never_lands_after_later_pane_reset` passes) and S8 (`pane_exit_during_phase2_clears_history_loading_for_search`); 13/13 live E2E + 6/6 live `clear` pass.
- Verdict: adopted (rozi#579).
- Why: Closed race conditions introduced when decoding moved off the reader thread and live output stopped waiting for Phase 2.
- Revisit if: n/a (shipped in #579).
- Evidence: `vt11-results/agy/FINAL.md`, `vt11-results/agy/p2_vp_v4_{1p,8p}.jsonl`, `vt11-results/claude/review-vp-attach-2.md`.

### 19. Rows-only resize Phase 2 abort/fallback (B2) + `NativePaneSnapshot1` capability table (B3)
- Idea: Track `anchor_rows` alongside `anchor_cols` on server `PaneHistoryReplay` (aborting/requeuing in-flight Phase 2 streams on rows-only resize), set client `history_geometry_changed` on any cols/rows resize while Phase 2 is pending/decoding (even after `END`, falling back via `RequestPaneReplay`), clear stale selection/copy-mode matches on prepend, and add `NativePaneSnapshot1 => "0.3.2"` to `control::tests`.
- Where: `perf/viewport-first-binary-attach` (`3c18530b`), `rozi/src/{session/server/lease.rs,pane/mod.rs,update/session/pane_events.rs,control.rs}`.
- Result: Fixed Codex blockers B2 (rows-only grow no longer diverges 32 vs 36 history rows) and B3 (`unknown_commands_decode_through_flatten_and_cannot_be_sent` passes under both Native and Ghostty); Codex fix-check verified B1/B2/B3 FIXED with zero new blockers.
- Verdict: adopted (rozi#579).
- Why: Rows-only grows pull rows out of scrollback into the viewport, making any pre-resize history snapshot stale even when column width is unchanged.
- Revisit if: shrink-then-grow back to identical `(cols, rows, total_lines_scrolled)` between Phase 1 and Phase 2 warrants a geometry-generation counter, or late local resize extra full-VT replay becomes noticeable.
- Evidence: `vt11-results/codex-review/REVIEW.md`, `vt11-results/agy/FINAL.md`.

### 20. 4-variant viewport-first / `TLNH` / live-output ablation
- Idea: Measure `(a)` parent `f674f513`, `(b)` viewport-first + plain-VT `PaneReset` history (live held), `(c)` viewport-first + `TLNH` (live held), and `(d)` full PR 5 (`bad19c02`) in a scratch copy to isolate where `TLNH` earns its complexity.
- Where: scratch build from `bad19c02` (not committed), `agy/abl_{1p,8p}.jsonl` (5 interleaved rotations, locked CPU 6).
- Result: 8p Latin usable: `a` `505.1` → `b` `298.9` → `c` `116.0` → `d` `29.6 ms`; 8p Han usable: `a` `492.8` → `b` `525.9` → `c` `132.7` → `d` `31.1 ms`; 8p dense complete/wire: `a` `1096 ms / 102.3 MiB` → `d` `431 ms / 1.8 MiB`; 1p Han complete/wire: `a` `217.1 ms / 7.4 MiB` → `d` `229.0 ms / 10.0 MiB`.
- Verdict: inconclusive (diagnostic; motivated entries #21 and #22).
- Why: Proved first-frame wins come from viewport-first, usable wins require prepending history + live-output preemption (not full-VT `PaneReset`), and `TLNH` alone hurt wire size on plain Latin/Han.
- Revisit if: n/a (completed diagnostic measurement).
- Evidence: `vt11-results/agy/FINAL.md`, `vt11-results/agy/abl_{1p,8p}.jsonl`.

### 21. Per-pane encoded-size gate (`TLNH` vs compact VT history `TLVH` v1)
- Idea: Add a compact VT scrollback payload (`TLVH` v1) decoded off-UI-thread via a fresh 1-row `NativeEngine` into the same `TerminalHistorySnapshot`, and have `write_history_snapshot` choose `TLNH` only when `tlnh_bytes * 10 < vt_bytes * 9` (skipping `TLNH` on plain unstyled scrollback, aborting VT early via `BoundedVecWriter` when `TLNH` wins).
- Where: `perf/native-binary-history-snapshot` (`f4f7e79`), `tui-lipan/src/widgets/terminal/screen/{replay.rs,engine/native.rs,engine/native/grid/snapshot.rs}`, `screen.rs`, `docs/widgets/terminal.md`.
- Result: Locked CPU 6 (`agy/fix-{ssh1,one,eight}.jsonl`, 5 rot. vs `qual/bin/rozi-base`): Han wire `10,204 → 7,617.8 KiB` (+4 B vs VT), Latin `7,880 → 7,635.9 KiB` (+12 B vs VT), 1p Han local complete `212.5 → 210.9 ms` (1.01×, S7 fixed), while keeping `TLNH` on dense (`211.6 KiB`, 56×), wide (`647.2 KiB`, 11.8×), and emoji (`403.7 KiB`, 4.7×). 24/24 `snapshot::tests::`, 69/69 `native::`, 3-way clippy, `check-format` pass.
- Verdict: adopted (tui-lipan#682).
- Why: Eliminates the +34% Han / +3% Latin wire penalty without losing viewport-first, off-thread decode, live-output preemption, or any dense/wide/emoji `TLNH` win.
- Revisit if: WAN compression (`zstd`) is ever added on top of `TLVH`/`TLNH`.
- Evidence: https://github.com/tui-lipan/tui-lipan/pull/682, `vt11-results/agy/fix-{ssh1,one,eight}.jsonl`, `vt11-results/agy/FINAL.md`.

### 22. Ack-clocked `Ping`/`Pong` Phase 2 link pacing for remote clients (`HISTORY_PACE_PING_FLAG`)
- Idea: Pace Phase 2 history chunks on `!shares_filesystem` (SSH/remote) links with 64 KiB chunks and a `Ping`/`Pong`-clocked sliding window (128 KiB initial → 320 KiB steady) tagged with `HISTORY_PACE_PING_FLAG` so the client reader replies without waking the UI or triggering heartbeat metrics polls, preventing link bufferbloat ahead of live keystroke echo.
- Where: `perf/viewport-first-binary-attach` (`214b1dce`), `rozi/src/session/{protocol/constants.rs,client.rs,server/mod.rs,server/connection.rs,server/lease.rs,server/tests.rs}`.
- Result: Qualifier SSH sim (20 ms / 50 Mbit, 1p, locked CPU 6, 5 rot., `agy/fix-ssh1.jsonl` vs `qual/bin/rozi-base` and `rozi-int2` `prev`): Han `usable` `1480.0` (base) / `1849.4` (prev, 0.80×) → **`225.9 ms`** (**6.55×** vs base, 5/5; key echo `40.5 ms` = 1 RTT), `seed_done` `1483.0 → 1444.1 ms` (5/5), `complete` `1640.3 → 1657.7 ms` (was `2037.5 ms`); Latin `usable` `1479.2 → 225.9 ms` (**6.55×**, 5/5); Dense `usable` `2171.1 → 230.4 ms` (**9.42×**, 5/5), `complete` `2194.9 → 271.6 ms` (**8.08×**, 5/5); local 1p/8p wins fully preserved (8p Latin/Han/dense usable 17–26× faster than base).
- Verdict: adopted (rozi#579).
- Why: Directly fixes qualification regression item 1 with zero protocol version bump, keeping live echo at 1 RTT over slow links while sustaining full 50 Mbit/s line rate for history transfer.
- Revisit if: adaptive BDP estimation is needed for very high-RTT/high-bandwidth links (>320 KiB BDP, e.g. 100 ms × 100 Mbit).
- Evidence: https://github.com/tui-lipan/rozi/pull/579, `vt11-results/agy/fix-{ssh1,one,eight}.jsonl`, `vt11-results/agy/FINAL.md`.

### 23. Local `memfd` + `SCM_RIGHTS` shared-memory history transfer
- Idea: Transfer local `TLNH` snapshots via `memfd_create` + `SCM_RIGHTS` + `mmap` (Wayland `wl_shm` pattern) instead of framed Unix-socket chunks.
- Where: evaluated in design only (`vt11-results/agy/FINDINGS.md` §1, §2).
- Result: Estimated <0.3 ms saved on dense/wide/emoji (212–647 KiB) and ~3 ms on 8–10 MiB local Latin/Han; 0× over SSH (unmeasured).
- Verdict: rejected.
- Why: Breaks `--remote-serve` SSH, requires three OS backends (Linux `memfd`, macOS/NetBSD `shm_open`+`SCM_RIGHTS`, Windows `CreateFileMapping`), and framed Unix-socket transfer already captures ~95% of the win.
- Revisit if: `Grid::history` is rewritten into a flat relative-pointer arena (`rkyv`/mmap) where zero-copy decode becomes feasible on local attachments.
- Evidence: `vt11-results/agy/FINDINGS.md` (§1 rank 9, §2).

### 24. 4-entry wrapped-row patch predictor in `Grid` for narrow `dwindle` panes
- Idea: Generalize Native's 1-entry `Grid::predictor` to a 4-entry LRU so lines soft-wrapping across 2 physical rows in narrow tiled `dwindle` panes still archive as `Content::Patch` instead of uncompressed `Content::Full`.
- Where: root-caused in `tui-lipan/src/widgets/terminal/screen/engine/native/grid.rs:492,512`, measured baseline cliff in `raw/paired_reattach_4pane_dwindle.jsonl`.
- Result: On 4p `dwindle` `dense`, 1-entry predictor misses inflated `TLNH` from `0.95 MiB` (`grid`) to `36.2 MiB` and client PSS to `100.9 MiB` (`new_novp` full seed `93.4 ms` vs `12.5 ms` in `grid`).
- Verdict: deferred.
- Why: Viewport-first already masked first-frame impact (`600.9 → 16.0 ms`, 37.6×), and modifying `Grid`'s predictor belonged outside frozen Phase 2 scope.
- Revisit if: narrow multi-pane `dwindle` sessions show high RAM or slow full hydration on styled wrapped output.
- Evidence: `vt11-results/agy/FINDINGS.md` (§1 rank 5, §2, §3, §4 PR 5), `vt11-results/agy/raw/paired_reattach_4pane_dwindle.jsonl`.

### 25. Optional `zstd`/`lz4` WAN compression & lazy scroll-up `GetLines` fetch on `TLNH`
- Idea: Compress `TLNH`/`TLVH` frames over WAN (flag bit in header byte 5) or fetch scrollback lazily on scroll-up/search (WezTerm `GetLines` model) so high-entropy UTF-8 uses less SSH bandwidth.
- Where: design analysis (`vt11-results/agy/FINDINGS.md` §1 rank 6, §2).
- Result: Unprototyped; Phase 1 SSH `latin` full hydration was `0.98×` raw (`3,274 → 3,339 ms`) before `TLVH` + pacing.
- Verdict: deferred.
- Why: `TLVH` + `Ping`/`Pong` pacing already fixed SSH `usable` (`6.55×` faster) and matched VT wire size without adding compression crates or on-demand scrollback RPC complexity.
- Revisit if: users on <10 Mbit WAN links need faster full-scrollback completion (`complete`) or zero background transfer on idle panes.
- Evidence: `vt11-results/agy/FINDINGS.md` (§1 rank 6, §2), `vt11-results/agy/raw/paired_ssh_reattach.jsonl`.

---

## Server-Authoritative Live Viewport Diff (`TLVD`)

### 26. Server-authoritative `TLVD` live viewport diff + hidden-pane suppression (`LiveViewportDiff`)
- Idea: Replace live client VT re-parsing with dirty-row binary viewport diffs (`FRAME_KIND_PANE_VIEWPORT_DIFF = 8`, instant single-row diff for ≤512 B typing, 8 ms coalesced diff for floods, 0 bytes for hidden panes via `PanePresentationInterest`, server-forwarded `capture-pane`).
- Where: `vt11/agy-lab` (`da0f542` + `79629034`), `tui-lipan/src/.../snapshot.rs`, `rozi/src/session/{server/lease.rs,client.rs}`, `agy/scripts/{bench_live.py,bench_live_ssh.py,bench_echo.py,test_adversarial_phase1b.py,vt11_phase1b_adversarial.rs}`.
- Result: SSH live flood (20 Mbps / 20 ms RTT, CPU 6, 5 rot.): `1pane-dense` `2855.8 → 118.9 ms` (**24.0×**, 169× less wire), `1pane-latin` `3226.4 → 55.1 ms` (**58.6×**, 204× less wire); local client CPU cut **61.4×** (`1pane-dense`), **207.2×** (`4pane-hidden`), **83.4×** (`multiclient-dense`, wall `273.8 → 96.0 ms` = 2.85×); echo `155.0 µs` p50 (vs `153.0 µs` base). However, Phase 1b adversarial testing exposed **5 failing gaps**: (1) small inline Kitty images & `a=d` deletes dropped/ghosted (`media.is_empty()`), (2) `ProgramModes` (`mouse_mode`, `modifyOtherKeys`), `alternate_scroll`, and OSC 22 `pointer_shape` dropped, (3) OSC 52 clipboard silently dropped (`srv_clip=1 cli_clip=0`), (4) `BEL` and hidden-pane activity/bell badges dropped (`srv_bell=1 cli_bell=0`), and (5) post-attach scrollback missing in Copy Mode and scrollback search (`0/0: No matches for NEEDLE_POST_ATTACH`).
- Verdict: deferred (explicitly excluded from Phase 2 per `agy-p2.md`).
- Why: Huge real wins on SSH floods, hidden workspaces, and multi-client fan-out, but not safe for default-on local panes until all 5 side-channel and post-attach scrollback gaps are closed.
- Revisit if: Phase 3 adds `graphics_generation` VT fallback, `ProgramModes`/pointer/bell header fields, `PaneClipboard` + `PaneActivity` control edges, and `FetchHistoryRange`/server-search RPCs (starting with `--remote` SSH & hidden panes).
- Evidence: `vt11-results/agy/FINDINGS.md` (§1E–1H, Phase 1b Part A), `vt11-results/agy/raw/paired_{live,ssh_live,echo}.jsonl`, `vt11-results/agy/scripts/test_adversarial_phase1b.py`.

---

## Measurement Methods & Harnesses

### 27. Byte-throttled Unix SSH proxy vs real `--remote` SSH shim + `relay.py`
- Idea: Model WAN reattach and live floods first via a custom byte-throttled Unix socket proxy (`20 Mbps / 20 ms RTT` in Phase 1; `16 Mbps / 50 ms RTT` in Phase 2), then switch to real `rozi --remote` through an isolated SSH shim + the qualifier's `relay.py` (`20 ms` one-way, `50 Mbit`).
- Where: `agy/scripts/{bench_ssh_sim.py,bench_live_ssh.py,test_p2_vp_v2_extra_e2e.py}`, `qual/scripts/{bench.py,relay.py}`.
- Result: Real `--remote` shim + `relay.py` ran end-to-end through `remote/proxy.rs` (`--remote-serve`) and caught the exact link-queueing regression (`Han usable 1849 ms`) that local testing missed, then verified the fix (`225.9 ms`, 5/5).
- Verdict: adopted.
- Why: Driving `--remote` through `relay.py` exercises the real `proxy.rs` stdio bridge, preamble, and `!shares_filesystem` path with deterministic latency and bandwidth.
- Revisit if: testing over real OpenSSH TCP congestion control / 2 MiB SSH channel windows is needed to validate BDP tuning beyond `relay.py`.
- Evidence: `vt11-results/agy/raw/paired_ssh_{reattach,live}.jsonl`, `vt11-results/agy/raw/p2_vp_ssh_16mbps_50ms.jsonl`, `vt11-results/agy/fix-ssh1.jsonl`.

### 28. Isolated `static` (100× zero-rollover) vs `default` (1M→2.5M rollover) capture memory harness
- Idea: Add a `static` mode (50k fixed scrollback, 100 consecutive full captures, zero new PTY output) alongside vt10's `default` rollover mode in `bench_memory.py` / `bench_p2_memory.py`.
- Where: `agy/scripts/{bench_memory.py,bench_p2_memory.py}`, `agy/raw/paired_mem_{static,default}_{base,new}.json`, `agy/raw/p2_stream_cap_*.jsonl`.
- Result: Separated server PSS (`0.0%` flat in `static` vs `−8.6%` eviction sawtooth in `default`) from client per-capture glibc arena growth (`+44.28% → +6.37%` Native, `+15.33% → −0.81%` Ghostty, `+38.80% → +4.03%` Alacritty).
- Verdict: adopted.
- Why: Prevented scrollback-eviction noise from masquerading as a memory-leak fix and gave deterministic 5/5 signal on client PSS drift.
- Revisit if: n/a (standard measurement recipe for capture memory).
- Evidence: `vt11-results/agy/FINDINGS.md` (§1G, §3 #4), `vt11-results/agy/PHASE2.md`.

---

## Reviews of Workstream A (Claude)

### 29. Phase 1b critical review of `vt11/claude-lab` (`c10`) and `vt11/claude-pens` (`p6`)
- Idea: Audit Workstream A's ingestion optimizations read-only against our protocol changes to identify real synergies, conflicts, and pre-merge issues.
- Where: read-only review of `vt11/claude-lab` (`77b28d1..32091fa`) and `vt11/claude-pens` (`e527dfcd..42e92382`), written in `agy/FINDINGS.md` (Phase 1b Part B).
- Result: Confirmed zero conflict with `TLNH` (`pens.rs` is ephemeral, `save_ascii` preserves `Content::Patch`, `Row::Again` shrinks `TLNH` to 4 B/row); flagged eager 8 KiB `Pens` allocation on every `NativeEngine::new()`, `dense` export/resize dips (`0.83–0.85×`), and the mistaken 15.4 ms fixed-floor premise; advised keeping `TLNH` opaque for future `u16` pen-id/arena work.
- Verdict: adopted (shaped Phase 2 PR split and lazy `Pens` design).
- Why: Clarified division of labor — Workstream A speeds up server PTY ingestion and VT fallback, Workstream B speeds up client attach, framing, captures, and remote sync.
- Revisit if: Phase 3 re-evaluates persistent `u16` pen IDs / flat arena pages (`floor2.rs`).
- Evidence: `vt11-results/agy/FINDINGS.md` (Phase 1b Part B).

### 30. Cross-review of Claude Native ingestion stack (`vt11-native`, 4 branches)
- Idea: Audit and adversarially fuzz `vt11/native-{run-path,sync-frames,inline-sgr,styled-history}` (`57f0d52..2268e9e`, rebased `9960581..cbf22dd`) for stash ordering, `vte 0.15` parity, pen-table overflow, partial `Again` splits, chunk invariance, and memory/perf regressions.
- Where: read-only `git archive` copies of `tui-lipan-worktrees/vt11-native`, written in `agy/review-native-stack.md`.
- Result: 0 correctness/chunk-invariance mismatches across 12,607 differential, stateful, semantic, and every-byte-cut checks vs `58d2d98`, plus locked CPU 6 spot-checks (`dense_counter_feed` 1.75×, `restore` 2.05×, `sync_frames` 1.61×). Found 1 required defect in PR 4: `self.pens` only trimmed at entry to `ingest_styled`, causing **+83.4 MiB** (30× base RSS) permanent retention across 8 panes on a single 65k-truecolor read (and 0.78× throughput), plus 2 optional nits (skip `advance()` on empty held-frame tail in PR 2; `Row::Again` live copy in PR 4).
- Verdict: adopted (PRs 1–3 approved; PR 4 approved after fix in entry #31).
- Why: Catching unbounded per-read `Pens` growth prevented multi-pane truecolor dumps/replays from permanently bloating Rozi server RAM by ~10 MiB/pane.
- Revisit if: `Row::Again` live-copy nit (`dense_feed` 0.95× on 4 KiB chunks) matters later.
- Evidence: `vt11-results/agy/review-native-stack.md`.

### 31. Delta re-review of Claude Native stack (`2268e9e..2b35399`, PRs `#678`–`#681`)
- Idea: Verify the fixes to `BoundedParser::join_stash` (`#678`), empty-tail `advance()` guard (`#679`), and `Pens::trim` + `Pens::release` (`#681`), and independently reproduce the 8-pane truecolor RSS reduction under `bench.lock` on CPU 6.
- Where: read-only `git diff 2268e9e 2b35399` in `tui-lipan-worktrees/vt11-native`, written in `agy/review-native-delta.md` and posted on `#678`/`#679`/`#681`.
- Result: 70/70 `native::` tests and `clippy -D warnings` clean; 0 differential mismatches across chunk sizes `1, 7, 15, 257, whole` on `65k`, `512+1`, and `overflow_sync` payloads; 8-pane 65k-truecolor RSS delta dropped from `+81.52 MiB` (`2268e9e`) to **`+1.52 MiB`** (`+1.00 MiB` vs base `+0.52 MiB`, 53× reduction, matching Claude's `+0.9 MiB`).
- Verdict: adopted (approved `#678`, `#679`, `#681`).
- Why: Both the required RSS defect and the PR 2 nit were cleanly resolved with zero correctness or chunk-invariance regressions.
- Revisit if: optional nit (`512+1` boundary retaining empty `Vec`/`HashMap` capacity `<= 2*CAP`, `+2.9 MiB` across 8 panes) ever warrants checking `ids.capacity() > 2 * KEEP`.
- Evidence: `vt11-results/agy/review-native-delta.md`, https://github.com/tui-lipan/tui-lipan/pull/678, https://github.com/tui-lipan/tui-lipan/pull/679, https://github.com/tui-lipan/tui-lipan/pull/681.

---

## Measurement Pitfalls

- **Measuring only `first_frame_ms` without `usable_ms` (keystroke echo):** Early reattach benchmarks waited only for the last visible pane's finish marker (`first_frame_ms`). That hid massive post-first-frame input stalls: 240–450 ms behind the catch-up barrier on PR 2 v1, 31 ms / 270 ms hitches during reader-thread `TLNH` decode on PR 5 v1, and **1,674 ms** queued behind history on simulated SSH before pacing. Sending an immediate post-first-frame keystroke (`¤`) plus a 25-key `--echo-train` caught every stall.
- **Checking server seed completion instead of client full-scrollback parity:** Waiting for server metrics `attach_seed.active_clients == 0` only proves the server flushed bytes into the kernel socket, not that the client decoded/hydrated them or matched the server. Asserting byte-for-byte `client capture-pane --scrollback full == server` caught hydration tail latency, live `clear` resurrection (N1), and rows-only resize divergence (B2).
- **Templated vs non-repetitive corpora (`latin` / `han`):** Phase 1 and early PR 4 microbenchmarks used templated/repetitive Latin and Han strings where Native's dictionary/patch layers compressed `TLNH` to 5× smaller than VT. Switching to Claude's non-repetitive random-character generators exposed that raw `TLNH` was actually `+3%` larger on Latin and `+34%` larger on Han, directly driving the `TLVH` size gate.
- **Rollover memory benchmark conflation:** `vt10`'s `default` memory test (1M→2.5M line rollover during 31 captures) mixed server scrollback-eviction sawtooth (`−8.6%` PSS even on baseline) with client per-capture glibc arena growth (`+50.6%`). Adding a zero-rollover `static` 100× capture mode cleanly separated them (`0.0%` server, `+44.3% → +6.4%` client).
- **Local `--remote` SSH shim triggering askpass dialogs:** Running `--remote` tests with a local `ssh` shim without unsetting `ROZI_ASKPASS_*`/`SSH_ASKPASS*` (and configuring `batch_mode = true`, `install = "never"`) triggered Rozi's local askpass broker and stalled even on baseline.
- **Unbounded queue in `relay.py` bypassing `SEED_SEND_WINDOW`:** `qual/scripts/relay.py`'s reader thread drains `stdout` into an unbounded Python `queue.Queue()`, so server socket backpressure (`SEED_SEND_WINDOW = 4 MiB`) never throttles Phase 2 writes on the local Unix socket. While slightly more aggressive than OpenSSH's 2 MiB channel window, it accurately exposed the real link-bufferbloat failure mode and validated ack-clocked pacing.
- **Standalone PR vs integrated stack offsets:** Comparing standalone `rozi#579 + tui-lipan#682` (`fix`) against `qual/bin/rozi-int2` (`prev`, which also stacks `#676` ~10 ms startup drain, `#678–#681` fast ingest, and `#578` streaming capture) introduces a systematic ~10 ms `first_frame`/`usable` and ~20 ms `complete` offset unless accounted for.
- **Approximation artifact in ablation variant `(b)` on `dense`:** Implementing plain-VT viewport-first `(b)` via the existing atomic-fallback path failed to show the expected first-frame win on 1p `dense` (`93.1 ms` vs `94.5 ms` parent) and only half on 8p `dense` (`165.5 ms`), making dense `(b)` unreliable as evidence about plain-VT viewport-first.
- **Fixed 40-column oracle in shipped fuzz target:** `fuzz/fuzz_targets/native_history_snapshot.rs` hardcoded a 40-col screen and asserted `line.width() <= 40`, which false-positives on valid Extended_Pictographic ZWJ clusters (noted in Codex's review; independent header-width fuzzing ran 6.1M execs with 0 crashes).
- **Shared-L3 contention & `git archive` mtimes:** Unpinned runs and concurrent builds skewed latency; pinning timed runs with `flock bench.lock taskset -c 6` and rotating variant order per rotation kept paired agreement deterministic. Clean `git archive` copies for cross-review needed `find -exec touch {} +` so Cargo did not reuse stale build artifacts.

---

## Independent qualification

Part C summarizes the findings from `qual/REPORT.md`.

- #579 Han over slow links 0.80x: fixed with the per-pane TLVH size choice and ack-paced remote history
  (214b1dce).
- #681 short:64 +34%: fixed with a 256-byte read gate (1b4fcf6).
- Pre-existing Rozi client UTF-8 corruption under flood: rozi#580.
- Small remaining: truecolor 0.85-0.93x, emoji and rozi-latin at 64 KiB 0.95x, scroll +4-5% on some
  workloads, echo about 1 ms during 8-pane hydration.

### Final independent re-check (int3: tui-lipan #681 1b4fcf6, rozi#579 214b1dce)

- Simulated SSH (20 ms, 50 Mbit), 1 pane, Han, 5/5 vs base: usable 1483 → 217 ms (it was 1850 before
  the fix). First key echo 40.5 ms, one RTT. Complete 1643 → 1638 ms. Link bytes equal VT (7.46 MiB).
  Latin behaves the same. Dense: usable 9.8× faster, 53× less data.
- `short:64` fixed: fill 4.97 base / 6.84 before / 4.91 ms; roll 4.57 / 6.45 / 4.38 ms.
- Client == server on every reattach; qualify.py 36,330 splits pass; tui-lipan 5,818 tests pass.
- Small costs left by the fixes:
  - Remote echo during hydration is 52 ms vs 41 ms.
  - Local Han is now sent as VT: echo 8.7 ms vs 3.6 ms, usable 21 ms vs 17 ms (still 2.9× base).
  - The vt10 emoji-scroll gain is lost.
  - `build:64` restore is +8%.
  - Corpus ingest is 1–4% behind int.
  - SSH dense complete went from 243 to 271 ms (still 8× base).
- Native-default verdict: no Native-specific correctness blocker. Remaining blockers: Rozi platform CI
  (needs tui-lipan 0.56), rozi#580, echo next to a flooding pane, vt10 leftovers and truecolor ingest.

## Reading the reattach results (Codex)

### What became faster when the viewport went first?

- Idea: separate the time to see the pane, the time to type in it and the time until a client
  has all the history. The vt10 proposal was to fetch history on demand. The vt11 implementation
  sends it in the background without waiting for a scroll or search.
- Where: final independent comparison, five interleaved rotations on CPU 4. Baseline was tui-lipan
  `58d2d985` and Rozi `83b561dc` with the test engine selector. The integrated `int3` builds were
  tui-lipan `6d4def72` and Rozi `1cd52aa8`. They include [#682](https://github.com/tui-lipan/tui-lipan/pull/682)
  at `f4f7e79f` and [Rozi #579](https://github.com/tui-lipan/rozi/pull/579) at `214b1dce`.
- Result: one pane over simulated SSH (20 ms each way, 50 Mbit/s). Times are medians in ms
  from attach. Usable means the first key sent at the visible frame has echoed. Complete
  requires the client's full scrollback to match the server's.

  | History | First frame | Usable | Complete | Transferred |
  |---|---:|---:|---:|---:|
  | Distinct Latin | 1,438.6 → 175.9 | 1,479 → 217 | 1,631 → 1,627 | 7.47 → 7.47 MiB |
  | Distinct Han | 1,442.4 → 176.5 | 1,483 → 217 | 1,643 → 1,638 | 7.45 → 7.46 MiB |
  | Dense styles | 2,129.7 → 179.9 | 2,170 → 221 | 2,195 → 271 | 11.59 → 0.22 MiB |

- Verdict: adopted viewport-first attach, paced history delivery and per-pane format selection.
  Every workload became usable sooner in all five pairs. Completion improved in five pairs
  for dense styles and only three each for Latin and Han.
- Why: pacing lets keystrokes through during transfer. With pacing alone, Han was already usable
  sooner while still sending 10 MiB. Choosing VT history for Han saved bandwidth. Dense styles
  benefited from the compact binary representation as well as pacing.
- Revisit if: users need to search old output immediately or type continuously while history loads.
  In the separate 25-key test during Latin and Han transfers, median echo rose from 40.6 to
  52.4 ms. That cost is invisible in a single first-key result.
- Evidence: I recomputed the medians from `qual/raw/int3-ssh1-notrain.jsonl`, `int3-one.jsonl`
  and `int3-eight.jsonl`. See also `qual/REPORT.md`, section “Final heads (int3)”,
  `qual/raw/int3-ssh1.jsonl` and `qual/raw/int3-nogate/`.

### Measurement pitfalls

- Keep the pane count with the speedup. Local dense history became usable in 101.6 → 11.7 ms
  for one pane and 652 → 17.2 ms for eight panes (four visible). The 38× result belongs to
  the latter. The early 14× single-pane result used a different prototype.
- The end of a server write cannot establish that the client can search the oldest row. For
  search, check that row on the client. For recovery, compare the entire retained history.
