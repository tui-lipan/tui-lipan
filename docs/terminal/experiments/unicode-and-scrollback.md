# Unicode, scrollback and replay

Campaigns **vt8–vt10** (#660–#674) tested how to store, resize and replay long histories
of styled text and complex characters. For the original 36,330 splits, see
[how to identify the byte-cut corpus](#identify-the-historical-corpus-before-comparing-results).

[Browse experiments by topic](../README.md)

> Reconstructed by claude (Opus 5.5) on 2026-12-15 from PR bodies and the local `vt8-results/`,
> `vt9-results/` and `vt10-results/` archives kept outside the repository. Paths are relative to those
> folders. Host: Ryzen 7 9700X, Rust 1.96.1, libghostty-vt 1.0.2, alacritty_terminal 0.26.0.

Campaigns: vt8 = #660–#663 (base 41a602ee, #658), vt9 = #664–#668 (base df8099b1, #663), vt10 = #669–#674
(base 63ac6d55, #668). Each started with read-only design notes from two independent agents (Claude
Opus and Gemini), then measured implementation. The design notes' multipliers were estimates; only the
measured tables below were used for decisions.

## Conclusions to remember

- Batching, packing and replay templates gave 10–30× on specific operations (Cyrillic fill 13×, accented
  replay 13.5×, dense replay 31×, identical dense rows 18–33×). Live Rozi fill and reattach moved under
  4% in vt9 because the client re-parses the whole replayed history.
- Changing per-cell styled output was equally slow on all three engines (35–110 MB/s). vt10's profile
  (`style::sgr` 33%, `print_cached` 29%, vte 16%) led to vt11's inline SGR.
- Capture memory growth was allocator retention in Rozi's capture encoding, not engine storage.
- Page-based history with idle compression was proposed three times and never built. Native's packed
  dictionaries reached Ghostty's idle memory without a compressor.

## Unicode ingestion and export (vt8, #660–#663)

### Export plain Unicode history without cells
- Idea: unstyled, unedited hard lines already hold their text. Strip implicit wide markers and write it.
- Where: #660.
- Result: accents replay 55.118 → 3.972 ms, accents text 23.205 → 3.160 ms, distinct Han replay 30.637 →
  7.801 ms.
- Verdict: adopted (#660).
- Why: cell decoding and per-cell output were the largest costs in the profile.
- Revisit if: repeated CJK with column patches (still decodes cells; vt10 #669).
- Evidence: #660.

### Conservative "always breaks" set for clustered rows
- Idea: under DEC 2027 most non-Latin text fell to the scalar path because only a small "standalone" set
  stayed batched. Accept independent bases (Cyrillic, kana, Hangul syllables, box drawing) in bulk.
  Exclude Extend, SpacingMark, ZWJ, regional indicators, InCB consonants, jamo and Prepend.
- Where: proposal `claude.md` idea 1, implemented in #661 with UAX #29 checks.
- Result: Cyrillic 168.537 → 15.584 ms, Hangul 164.484 → 28.519, box drawing 189.344 → 44.322, kana+Han
  132.483 → 29.960. Tradeoff: resize after these fills 6.24 → 9.37 ms (Latin). 64 B reads stay inactive.
- Verdict: adopted (#661).
- Why: the scalar path cost about 10× per scalar.
- Revisit if: the table needs regeneration when `unicode-segmentation` moves.
- Evidence: #661, `vt8-results/claude.md`.

### Keep batching after one unencodable row
- Idea: on a row `encode` rejects (one decomposed `é`), print it through the editor and continue the
  batch instead of `break` for the rest of the read.
- Where: proposal `vt8-results/claude.md` idea 2(b), repeated as B2 in `vt9-results/design/claude.md`.
- Result: not measured.
- Verdict: deferred (unverified whether a later PR covers it).
- Why: not picked in vt8 or vt9.
- Revisit if: NFD-heavy output (macOS file names) shows bulk switching off.
- Evidence: design notes only.

### Share intermediate combining prefixes
- Idea: reuse shared prefixes of joined emoji to save memory.
- Where: first prototype for #662.
- Result: saved some memory but slowed fill.
- Verdict: rejected.
- Why: matching the complete short suffix and base was cheaper.
- Revisit if: never in this form.
- Evidence: #662, `vt8-results/README.md`.

### Shared measured short grapheme suffixes
- Idea: a lazy 64-slot table of suffixes (at most six scalars) reused for repeated wide graphemes.
- Where: #662.
- Result: random emoji fill 80.446 → 41.089 ms, active RSS 58.36 → 21.94 MiB (Ghostty idle 11.57).
- Verdict: adopted (#662).
- Why: every joined glyph had its own style and combining copy.
- Revisit if: styled emoji, adjacent clusters, slot collisions, flags and short reads defeat it
  (`vt9-results/design/agy.md` §1.3 lists six counterexamples; vt9 #665 addressed most).
- Evidence: #662.

### Fixed-buffer SGR in replay
- Idea: format each SGR transition into one 80-byte buffer instead of a `Vec<String>` and `join`.
- Where: #663 (proposal in `vt8-results/agy.md` route 2).
- Result: build-log replay 68.31 → 53.07 ms, column-per-change colors 556.30 → 296.14 ms.
- Verdict: adopted (#663).
- Why: millions of small allocations per replay.
- Revisit if: n/a.
- Evidence: #663.

### Paged logical-line arena with idle compression
- Idea: replace `VecDeque<Saved>` with flat pages (page-local style pool, 8-byte runs, wide bitsets), lazy
  width virtualisation and LZ4 for cold pages (`compress_idle`). Projected 3–15× active RSS and 50–200×
  resize.
- Where: `vt8-results/agy.md` architecture 1. Ghostty's `PageList.zig` was the model.
- Result: not built. Packing costs, random viewport access, wake-up, incompressible input and partial
  eviction were never measured.
- Verdict: deferred.
- Why: Native's records hold reference-counted styles, links and edits, so pages need an
  address-independent encoding first. vt9 and vt10 reached Ghostty's idle memory with dictionaries
  instead.
- Revisit if: idle emoji or cluster memory regresses, or the vt11 ceiling builds are overturned.
- Evidence: `vt8-results/agy.md`, `vt8-results/README.md` "Design evidence".

## Styled replay, grapheme storage and resize (vt9, #664–#668)

### Reuse styled history during export and replay
- Idea: one encoded template per repaint, substituting sparse edits at scalar boundaries.
- Where: #664.
- Result: build-log replay 51.674 → 3.072 ms (16.8×), dense-color replay 290.233 → 9.382 ms (30.9×).
- Verdict: adopted (#664).
- Why: repaint and cell decoding dominated repeated build logs.
- Revisit if: unique styled content (no shared base) needs it.
- Evidence: #664.

### Glyph dictionary keyed on the base only
- Idea: intern two-column glyphs by base character.
- Where: prototype for #665.
- Result: random emoji RSS about 14.5 MiB. Adjacent bases competed for slots.
- Verdict: rejected.
- Why: hashing the first suffix too gave about 5.5 MiB.
- Revisit if: never.
- Evidence: #665, `vt9-results/design/README.md`.

### Pack recurring wide graphemes as one-byte references
- Idea: at most 128 interned glyphs per grid, four probes, codes never change, collisions fall back.
- Where: #665.
- Result: settled emoji RSS 21.96 → 5.56 MiB (Ghostty 11.78), 64 B reads 58.39 → 5.61 MiB, export 15.489 →
  3.024 ms. Mixed clusters still 30.51 MiB (fixed in vt10 #672).
- Verdict: adopted (#665).
- Why: matched Ghostty's idle compression while active, with no compressor or idle work.
- Revisit if: a new vocabulary arrives after the table fills.
- Evidence: #665.

### Lazy cold-prefix resize
- Idea: keep history before the first anchor at its original width, count its rows arithmetically, and
  reflow it only on first read. Projected 30–100× on drags.
- Where: `vt9-results/design/claude.md` idea A.
- Result: not built.
- Verdict: rejected in favor of a conservative fit bound (#666).
- Why: delaying reflow moves cost to search, scroll and reattach, and equivalence must hold through
  partial evictions and one-column resizes.
- Revisit if: live drag resizes become the bottleneck and a composition property test passes first.
- Evidence: `vt9-results/design/README.md` "Reflow".

### Skip scans when lines fit, reuse row buffers across widths
- Idea: a conservative width bound skips the history scan; a split keeps the head allocation.
- Where: #666.
- Result: clustered Latin resize 8.804 → 5.162 ms, distinct Han 7.353 → 4.164, simple emoji 10.130 → 4.877.
  Dense resize 1.925 → 2.505 ms.
- Verdict: adopted (#666).
- Why: most widenings need no work.
- Revisit if: n/a.
- Evidence: #666.

### Small reads and a narrow-letter append cache
- Idea: run parsing down to 16-byte reads and an append-only archive cache for narrow letters.
- Where: #667.
- Result: 64 B Cyrillic 183.277 → 40.751 ms (Alacritty 94.464). Full-width ASCII batch fill regressed
  5.031 → 6.455 ms and linked Unicode 37.649 → 41.320 ms.
- Verdict: adopted (#667). The ASCII regression was fixed in vt10 #671.
- Why: 64 B reads bypassed run parsing.
- Revisit if: n/a.
- Evidence: #667.

### ASCII scratch patches for sparse edit comparison
- Idea: a prefix scan, then an 8-bytes-at-a-time comparison, to recover full-width fill.
- Where: `vt9-results/screen/` patches, outside the stack.
- Result: prefix scan 6.687 → 4.589 ms but entropy rollover 3.549 → 4.000. 8-byte compare 6.393 → 4.375 ms,
  wide fill 15.499 → 16.461, dense restore 426.477 → 454.904.
- Verdict: superseded by vt10 #671 (word-wide span compare).
- Why: each patch moved cost elsewhere.
- Revisit if: n/a.
- Evidence: `vt9-results/README.md` "ASCII follow-up".

### Allocator policy for repeated captures
- Idea: full captures after 1M rows grew combined PSS 13.98%. Try a fixed glibc mmap threshold, presized
  exports and per-row reservations.
- Where: `vt9-results/rozi/`.
- Result: client free arena bytes rose 21,345 KiB while bytes in use rose 203 KiB. A fixed 128 KiB mmap
  threshold cut growth to 1.67%. Presizing the export alone failed. Per-row reservations failed.
- Verdict: rejected (no process-wide allocator policy). Streaming the capture was chosen (vt10, rozi#578).
- Why: a framework cannot pick its users' allocator policy.
- Revisit if: retention returns after streaming.
- Evidence: `vt9-results/design/README.md` "Allocation controls", #668.

### Historical corpus recovery
- Idea: the 36,330 byte-cut comparisons cited since #638 had no committed generator.
- Where: #668, recovered package (`reproduce.py`).
- Result: 1,033 traces and 36,330 splits per configuration, with the original 267 records rediscovered
  byte for byte.
- Verdict: adopted (#668).
- Why: every qualification depends on it.
- Revisit if: never: commit generators with any new corpus.
- Evidence: #668.

## Repeated rows, mixed graphemes and capture memory (vt10, #669–#674)

### Decode wide text once per history walk
- Idea: cache the decoded text of a shared wide-text row for one walk and patch it in column coordinates.
- Where: #669.
- Result: wide export 14.25 → 1.73 ms, wide replay 29.97 → 2.63 ms (stack figures, #674).
- Verdict: adopted (#669).
- Why: CJK rows were decoded once per patch.
- Revisit if: n/a.
- Evidence: #674.

### Identical styled rows as one batch; RIS to vte
- Idea: batch repeated self-contained styled records, and stop a leading RIS from stranding replay on the
  scalar path (proposal: `vt8-results/agy.md` "restore fast-path bailout").
- Where: #670.
- Result: identical dense rows fill 320.9 → 17.9 ms and restore 456.2 → 13.6 ms. Changing counters: no
  gain (restore 773 vs 716 ms).
- Verdict: adopted (#670).
- Why: replay of styled sessions began with RIS, so the run parser never started.
- Revisit if: changing content (done in vt11 #680/#681).
- Evidence: #674, `vt10-results/screen/varying/`.

### Word-wide ASCII validation and bounded OSC on the fast path
- Idea: vectorisable ASCII checks, 8-byte span comparison, OSC 8 links stay batched.
- Where: #671.
- Result: full ASCII fill 6.49 → 3.37 ms, linked Unicode 42.06 → 32.87 ms.
- Verdict: adopted (#671).
- Why: fixed vt9's ASCII regression.
- Revisit if: n/a.
- Evidence: #674.

### Inline mixed graphemes in history
- Idea: one dictionary per grid and inline codes in a record's spare bytes (46 codes on 64-bit).
- Where: #672, #673 (replay with exact 2027 transitions), #674 (reflow without cells).
- Result: mixed clusters RSS 30.54 → 3.77 MiB (Ghostty 14.90). NFD 40/row 107.3 → 3.7 MiB. Regressions:
  history scroll +9–13%, NFD 64/row fill +16% (beyond 46 codes), short replay +14.5%.
- Verdict: adopted (#672–#674).
- Why: one style run per cluster.
- Revisit if: a decoded viewport row cache for scroll (deferred in vt11).
- Evidence: #674.

### Inline 64-bit style word
- Idea: tag fg/bg (including RGB) inline in a 64-bit word to remove `Rc<Style>` traffic.
- Where: `vt10-results/design/neon-HANDOFF.md` route 1.
- Result: not built.
- Verdict: superseded by vt11 interned pen ids (#681). vt11 ceiling builds showed style storage adds at
  most 1.7×.
- Why: storage layout is not the bottleneck.
- Revisit if: never without new evidence (see the vt11 log).
- Evidence: design note, vt11 log.

### Quadratic `escaped()` scan on `]`
- Idea: `escaped()` scans backward past UTF-8 and C0 on every `]`, so CJK text with brackets could be
  O(N²) in one read.
- Where: `vt10-results/design/neon-HANDOFF.md` route 3.
- Result: not measured.
- Verdict: deferred (unverified).
- Why: not tested in vt10 or vt11.
- Revisit if: a 1 MiB `漢]` stream after a non-Ground prefix takes far longer than plain CJK.
- Evidence: design note only.

### Reconnect by sequence and digest
- Idea: the client reports `(generation, seq, digest)` and the server sends only the catch-up.
- Where: `vt10-results/design/opus-HANDOFF.md` route 1.
- Result: not built.
- Verdict: rejected for fresh clients; deferred for reconnects.
- Why: a fresh client holds no state ([Mosh](https://mosh.org/) syncs state, not streams). vt11 solved
  fresh attach with viewport-first TLNH/TLVH.
- Revisit if: reconnects with a surviving client replica become common.
- Evidence: `vt10-results/README.md`.

### Rozi capture encoding
- Idea: build capture JSON without the intermediate `String`.
- Where: diagnostic Rozi build in vt10.
- Result: repeated captures +24.73% → −13.42% PSS by streaming. Moving the text into `Value` alone:
  +35.44%. A `malloc_trim` profile: +14.66%.
- Verdict: streaming adopted (rozi#578); the `Value`-only variant rejected.
- Why: the transient multi-MB strings were retained by glibc.
- Revisit if: n/a.
- Evidence: `vt10-results/README.md`, `vt10-results/rozi/diag/`.

### Skip the disk spool and the reattach export block
- Idea: export straight into frame buffers instead of memory → file → `Vec` → frame, and keep export
  off the server loop.
- Where: `vt10-results/design/opus-HANDOFF.md` routes 2–3, 5.
- Result: not measured in vt10.
- Verdict: deferred (vt11 changed attach to viewport-first, which reduces export size).
- Why: the Rozi protocol work took priority.
- Revisit if: large Ghostty or Alacritty attaches matter.
- Evidence: design note only.

## Reproducing the byte cuts (Codex)

### Identify the historical corpus before comparing results

- Idea: recover the exact #638, #650 and #658 inputs after #663 lacked the original bundle.
  Running every split of a different collection answers a different question.
- Where: the external `tui-lipan-byte-cuts.tar.gz` recovery bundle contains `reproduce.py`,
  `corpus/index.tsv`, `corpus/traces.hex` and the original Rust harness. The inputs came from
  `performance-632`, `performance-650` and `performance-658`.
- Result: I verified the recovered stream and summed the trace index. Each payload of length
  *n* contributes *n* + 1 single splits, including empty prefixes and suffixes.

  | Zero-based IDs | Inputs in harness order | Traces | Payload bytes | Splits |
  |---|---|---:|---:|---:|
  | 0–477 | 239 earlier records, each original then minimized | 478 | 16,624 | 17,102 |
  | 478–498 | Handwritten probes | 21 | 227 | 248 |
  | 499–1032 | 267 later records, each original then minimized | 534 | 18,446 | 18,980 |
  | Total | Duplicates retained | 1,033 | 35,297 | 36,330 |

- Verdict: adopted the ordered stream in [#668](https://github.com/tui-lipan/tui-lipan/pull/668)
  for both feature configurations, giving 72,660 comparisons.
- Why: the oracle is **Native fed the entire trace**. The split run must reproduce its screen,
  history, cursor, wraps, replies, replay bytes and colors. Rediscovering the 137 viewport and
  130 consensus records is a separate comparison against the reference engines. Matching that
  ledger preserves known disagreements without resolving them.
- Revisit if: the stream digest differs. Check the original/minimized ordering and the later
  534 traces first. Running the historical `feed.py` alone yields only 499 traces.
- Evidence: from the extracted bundle, `python3 reproduce.py verify` checks the inputs without
  executing an emulator. Its expected SHA-256 for `corpus/traces.hex` is
  `7835dac7b6a122a7237c3980651f2b96b84414e8939b1288904b1452d67d040f`.
  `python3 reproduce.py test --revision all --features both` exercises the three bundled
  revisions. See #668 for the procedure to test a newer checkout.

## Follow-up on design notes (Codex)

### Brackets bound the reverse scan

- Idea: check the proposed quadratic case by counting predicate evaluations in `escaped()`.
- Where: [vt10 parser](https://github.com/tui-lipan/tui-lipan/blob/58d2d98580770725e4a0039a8c3fb49afe5687f4/src/widgets/terminal/screen/engine/native/parser.rs#L19-L26),
  called on the prefix before each closing bracket. Insert a counter with `inspect` immediately
  before `find` and call the function with `previous = false` on each such prefix.
- Result: repeating `漢]` 250,000 and 500,000 times gave 999,999 and 1,999,999 inspected bytes
  respectively. These are deterministic counts from the extracted function.
- Verdict: rejected the quadratic explanation for this input.
- Why: the first scan sees three UTF-8 bytes. Every subsequent scan stops at the preceding
  `]` because its byte, `0x5d`, is in `0x20..=0x7e`. The total is `4n − 1` for *n* repetitions.
- Revisit if: the stop predicate changes or a profile shows material cost from repeated calls.
  Whole-parser throughput on this case remains unverified.
- Evidence: [call site](https://github.com/tui-lipan/tui-lipan/blob/58d2d98580770725e4a0039a8c3fb49afe5687f4/src/widgets/terminal/screen/engine/native/parser.rs#L223-L229)
  and the correction in `vt10-results/design/HANDOFF-OPUS.md`.

### A rejected row ends one kind of batching

- Idea: check whether vt11's return to fast parsing after a control also restarts bulk Unicode
  history encoding after a combining mark.
- Where: [row encoder](https://github.com/tui-lipan/tui-lipan/blob/1b4fcf62255c91c8a06d28fe25835d7a152620a1/src/widgets/terminal/screen/engine/native/grid/bulk.rs#L329-L346)
  and [dispatch loop](https://github.com/tui-lipan/tui-lipan/blob/1b4fcf62255c91c8a06d28fe25835d7a152620a1/src/widgets/terminal/screen/engine/native.rs#L443-L460)
  at #681.
- Result: `ingest_lines` stops before the rejected row and flushes accepted rows. The caller
  passes the remainder to `ingest_runs`, which can still print Unicode runs and handle CRLF.
  The plain line encoder is entered for eligible reads of at least 512 bytes with no ESC in
  the first 64 bytes.
- Verdict: deferred restarting the plain line encoder within a run (speedup unverified).
- Why: recovering after an escape and resuming compact line encoding are different operations.
- Revisit if: a single decomposed letter near the beginning of otherwise independent Unicode
  rows costs more than one near the end. Use the same CRLF rows and vary read size and position.
- Evidence: [run parser](https://github.com/tui-lipan/tui-lipan/blob/1b4fcf62255c91c8a06d28fe25835d7a152620a1/src/widgets/terminal/screen/engine/native/parser.rs#L166-L232).

### Viewport-first attach still uses the replay spool

- Idea: check whether sending the viewport first removed the temporary file from large attaches.
- Where: Rozi [before vt11](https://github.com/tui-lipan/rozi/blob/83b561dc999854908f0d755dbdb8f5e5b4e84900/src/session/server/mod.rs#L1097-L1118)
  and [at the final recheck](https://github.com/tui-lipan/rozi/blob/214b1dce7b1e09cf4e2aeff295100fe56b319289/src/session/server/mod.rs#L1141-L1165).
- Result: both revisions keep up to 256 KiB per writer in memory. Crossing the limit spills
  the buffered prefix and subsequent bytes to a private file. The later server uses the writer
  for Native history snapshots and for VT replay.
- Verdict: deferred bypassing the spool (performance impact unverified).
- Why: a smaller history representation may avoid the spill. Sending the viewport first changes
  when the client can interact. Neither guarantees less physical disk I/O.
- Revisit if: export stalls are visible. Compare payloads just below and above the threshold,
  measuring server time, client first echo, completion, file writes and peak memory separately.
- Evidence: [Rozi history export branches](https://github.com/tui-lipan/rozi/blob/214b1dce7b1e09cf4e2aeff295100fe56b319289/src/session/server/lease.rs#L2060-L2116).

## Measurement pitfalls

- Isolated serialization multipliers do not describe a session. Report the live Rozi number next to them.
- Repeated synthetic rows flatter every dictionary and template. Include a changing-content case
  (`dense-counter`).
- The vt10 settled run overlapped another agent's probe for two minutes. Use one benchmark lock.
- Alacritty dropped 4–8 Latin source rows per Rozi trial. Treat its Latin timings with caution.
- The rollover capture test mixed server eviction with client allocator growth. vt11 split it into
  `static` and `default` modes.
