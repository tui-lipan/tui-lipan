# Four-engine audit before the Native replay fixes

On 15 December 2026, the audit recommended keeping Native opt-in at
`4bbe5c3`. Native beat Alacritty on plain and styled input and used less
memory in Rozi. Reconnecting could still change line drawing, editing a
restored row could change copied text, and selective erase removed protected
characters.

The [follow-up](native-replay-and-throughput.md#what-went-missing-on-reconnect)
documents how those defects were fixed. Native later passed
[extended qualification](extended-qualification.md) and became the
[framework default](../../widgets/terminal.md#native-engine). All results
and recommendations below refer to the earlier build.

| Engine | Strongest evidence for it | Limitations observed in this audit |
|---|---|---|
| Native | Exact numbered history and seeded Latin floods, compact memory, fast ingestion and spare-capacity reflow | Live replay divergence, inconsistent tails under compilation, slow full-history widening and large synchronized writes |
| Alacritty | Mature integration, quick snapshots and replay export | Wrong text in 12/12 Latin floods, weak clustering and substantially slower reflow |
| Ghostty | Selective erase, clustered Unicode, mixed emoji and large synchronized updates | Replay divergence, small-read cost, higher memory, Zig build |
| rio-vt | Fast dense controls, small reads and damage-based snapshots | No equivalent adapter or Rozi evidence. Linking with Ghostty failed. Slower multilingual streams and higher retained memory here |

[Release criteria](../../native-terminal-readiness.md) · [Experiment history](../README.md) ·
[Engine samples](default-engine-audit/engines.tsv) · [Session percentiles](default-engine-audit/latency.tsv) ·
[Live PSS](default-engine-audit/rollover.tsv)

## Candidate and scope

I checked upstream PR states against local history. I began at `b3368bb`.
[Main at 4bbe5c3](https://github.com/tui-lipan/tui-lipan/commit/4bbe5c3a65fb820abcc98585e48fe319344cede2)
changed only the README. Both revisions have identical implementation and benchmark sources.

- [#611](https://github.com/tui-lipan/tui-lipan/pull/611) introduced Native.
  The terminal PRs in the #613–659 series are marked merged, including
  [#658](https://github.com/tui-lipan/tui-lipan/pull/658) and #659. Some went into
  intermediate branches. [#689](https://github.com/tui-lipan/tui-lipan/pull/689)
  restored missing review fixes. A merged label alone cannot certify a behavior.
- #660–674 and #676–682 landed, including the read-boundary, synchronized-frame,
  styled-history and viewport replay work. So did [#686](https://github.com/tui-lipan/tui-lipan/pull/686)
  (`34cc81a`, CSI and styling), #692, #693 and #695. The latter three touch the host
  and renderer. [CI passed](https://github.com/tui-lipan/tui-lipan/actions/runs/49585867571),
  including standalone Native checks and targeted macOS PTY and Windows PTY/ConPTY jobs.
  That leaves the full interactive platform matrix unverified.
- Rozi master `9bfc6e6d` includes [#575](https://github.com/tui-lipan/rozi/pull/575).
  [#572](https://github.com/tui-lipan/rozi/pull/572), [#577](https://github.com/tui-lipan/rozi/pull/577),
  [#578](https://github.com/tui-lipan/rozi/pull/578) and [#579](https://github.com/tui-lipan/rozi/pull/579)
  were open. Do not book the vt11 viewport-first, scheduling or streaming gains.
  Rozi explicitly selects an engine and its Ghostty-enabled build defaults to Ghostty.
  Changing the framework constructor alone cannot roll Native out to Rozi.

**Lab setup.** Linux x86-64, Ryzen 7 9700X, performance governor, Rust 1.96.1,
Zig 0.17.1, Cargo release, Alacritty 0.26.0, patched libghostty-vt 1.0.2 (sys 0.3.2),
rio-vt 0.5.32 with default features. Integrated screens enabled terminal-native,
terminal-ghostty and terminal-images. I built a disposable Rozi archive with the local
dependency, ghostty-engine, terminal-native, LTO disabled and 16 codegen units. It needed
the three view-file accessor changes from Rozi `8fa1e0e4` to compile. In that copy only,
an explicit environment selector at `src/pane/engine.rs::screen` passed the requested
kind to `TerminalScreen::with_engine` in both processes. No change to config defaults,
wire format or transport. These are experimental Rozi results.

## Correctness

### Continue a real session after a character set change

**Blocker.** A replay can draw an exact screen and leave the next byte wrong.
Use a raw child. Write the first fragment, wait for the client to draw it, detach,
reattach a new client, then release the child to send the second fragment.

| First fragment | Next bytes | Live server | Reattached client |
|---|---|---|---|
| `MARK ESC ( 0 l q` | `q k ESC ( B !` | `MARK┌──┐!` | `MARK┌─qk!` |

Spaces separate operations. In Python the writes are `b"MARK\x1b(0lq"` and
`b"qk\x1b(B!"`. One independent session per integrated engine reproduced this,
including literal `qk!` in the emitted client frame. Server and UI control captures
disagreed on all three. No resize or history pressure required.
The direct 120×40 screen probe below also fails without Rozi. The shared defect
prevents an unconditional replay claim. It gives no reason by itself to prefer Alacritty.

### Separate VT behavior from replay behavior

For each row, feed the prefix, export replay bytes to a fresh same-engine screen,
send the suffix to both, then compare full physical text. The live column tests
the original screen. Use [xterm controls](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)
for G0/G1, SO, DECSCA and DECSEL. Here CSI is ESC followed by `[`.

| Prefix → suffix | Live observation | Difference after replay |
|---|---|---|
| `ESC ( 0 l q` → `q k` | All four draw `┌──┐` | N, A and G end in literal `qk` |
| `ESC ) 0 SO l q` → `q k` | Same on G1 | Same failure on all three |
| `ESC ( 0 l ESC 7 ESC ( B xyz` → `ESC 8 qk` | All four draw `┌─┐z` | N gives `┌qkz`, A/G give `qkyz` |
| `CSI 1 " q A CSI 0 " q B` → `CSI ? 2 K !` | Expected `A !`. G correct, N erases both, A/R keep both | G loses protection too |
| `abcd CR CSI 4 h` → `x` | All four give `xabcd` | N correct, A/G give `xbcd` |
| `CSI 120 G A` → `X` | N/A/G advance to row 2 | N preserves pending wrap, A/G overwrite A |
| `CSI ? 2026 h HELLO` → `CSI ? 2026 l !` | All end in `HELLO!` | N/A restore only `!`, G retains text |

N, A, G and R denote Native, Alacritty, Ghostty and rio-vt throughout. R used
`bounds_to_string` for direct text, with no portable replay adapter. One trial per
case. The open synchronized frame is a checkpoint-contract question. Its prefix was
invisible to N/A at export. Either defer checkpoints until commit or transfer pending
bytes atomically with the stream offset. Whether Rozi checkpoints that exact cut is
unverified. Repeating A with CSI 3 b, returning from 1049 and continuing a combining
mark all preserved text on the three self-replays.

The selective erase case is more concerning than an unsupported mode query.
A protected A must survive and an ordinary B must go. Native treats this input
destructively. Decide which DEC features the project promises and test the private
intermediate dispatch even if protection remains unsupported. Restore designation,
shift and saved charset state after painting replay contents, including on an
alternate screen. Test the first subsequent graphic and DECRC separately.

### Unicode width and text retention

I used every fully qualified entry in [Unicode 17 emoji-test.txt](https://www.unicode.org/Public/17.0.0/emoji/emoji-test.txt)
as a fresh input. Set or reset DEC mode 2027 explicitly, print the sequence followed
by `!`, then read the cursor (CPR for N/A/G, grid position for R). A single two-cell
cluster should leave the next print at one-based column 4. Check extracted text
separately. [UTS #51](https://www.unicode.org/reports/tr51/) supplies the test set.
The two-cell expectation is a terminal policy for this experiment.

| Out of 3,944 | N | A | G | R |
|---|---:|---:|---:|---:|
| Column 4, mode set | 3,944 | 1,462 | 3,944 | 3,944 |
| Column 4, mode reset | 1,462 | 1,462 | 1,203 | 1,462 |
| Exact text, mode set | 3,944 | 3,944 | 3,944 | 3,944 |
| Exact text, mode reset | 3,944 | 3,944 | 3,944 | 3,932 |

R's 12 reset-mode text misses were keycaps. Native starts with clustering disabled.
In a separate split-write probe with clustering requested, woman + ZWJ/laptop + `!`
ended at column 4 on N/G and 6 on A. Heart + VS16 + `!` ended at 4 on N/G and 3
on A. A correctly placed flag cannot predict either. Require application agreement
before changing the width default. These checks cover no fonts, shaping or bidi.

### An apparently exact restore changes a tab on the preceding row

**Native-specific blocker.** I extended the continuation check beyond the old 239
comparisons to every original stream from the 100,000-seed #663 edit generator.
For each, start four independent source/restore pairs at four rows, width
`2 + seed % 8`, history 20. Compare snapshot text, physical export, cursor including
visibility, wrap flags and color lines. One pair differed after printing `!` (seed
58815), zero immediately, zero after doubling width and zero after DECRC then `!`.
Text, export and color lines differed together. Cursor and wraps matched.
Seed 58815 triggered neither differential flag. Restricting replay tests to
cross-engine disagreements would have missed it.

To reproduce the reduction, use **4 rows × 9 columns**, history 20.

1. Process `"\t中\x1b[?6l\t\t\x1b[2;1H"` as UTF-8. Export replay bytes and
   process them on a new screen of the same kind.
2. Both Native exports initially equal `"\t       \n中\n\n"`.
3. Send `!` to both. The live first row is HT, seven spaces, HT. The restored
   first row is HT, eight spaces. Both second rows contain `!`.
4. Removing the wide glyph and origin reset together (`"\t\t\x1b[2;1H"`) eliminates
   the difference. Alacritty and Ghostty each match their own replay on the reduction.
   Ghostty exports spaces throughout.

The copied text depended on whether the screen had been restored. The
last-column tab shared a position with the wide character's padding. The
first edit exposed the difference. Comparing only the two initial screens
would have missed it.

### Reconcile historical evidence

- The release all-feature corpus passed all five ordinary tests, including the three
  engine runs over 27 fixtures. The fixture policy requires known defects to persist
  exactly. Three declarations cover Alacritty split UTF-8 in two fixtures and one
  covers Ghostty's tab export. No matching exemption for Native.
  With each of Native and Ghostty forced in turn via `TUI_LIPAN_TEST_ENGINE`,
  the all-feature release library filter `widgets::terminal::` passed 619 tests
  with three ignored. Local build, lint, fmt, default tests and check-format passed.
- The all-feature and terminal-native release sweeps each passed one million
  malformed streams, 50,000 structured streams, 8,502,396 edit offsets and 50,907 fixture offsets.
  These test whole versus split delivery. They cannot detect the continuation
  failure above if both partitions lose the same state.
- I linked the frozen vt9-results/extra-cuts programs against this release build.
  The 50,000 structured hashes matched the archive and gave zero partition mismatches.
  The 10,000 reflow histories include one-column passes and REP after resize.
  No chunk mismatch on the 2,000 whole-input controls. Against the frozen output,
  changes were confined to wire hashes and eight composite restore hashes that
  themselves include wire bytes. No change in source text, cursor, style, wrap or
  history observation hashes. I separately reconstructed each of the 10,000 sources and
  compared each with its restored screen after DECRC, `!` and CPR. Zero differences
  in text, physical export, cursor, wraps, color lines or replies, including the eight.
- `diff.rs` reproduced [#689's findings](production-qualification.md#what-reached-main-codex).
  In the [flag comparison](default-engine-audit/flags.tsv) for 100,000 traces,
  viewport flags stayed at 1,024 and broader consensus flags went from 910 to
  903. The union fell from 1,442 to 1,435. Nine cleared. The
  two additions, seeds 26912 and 53992, were already explained in #689 by margin
  overwrite and pending wrap through DECRST 6. Native physical/reply/wrap digest
  changed on 435 seeds, wire digest on 455. This is a different cohort from the
  older 137/130 flags in the readiness guide. Publish the generator, comparison
  fields and seed list alongside each count. The old 239 original/reduced pairs
  were not individually requalified.

Run the [release commands](../../native-terminal-readiness.md#repeatable-checks)
with `--release`. For the differential experiment use the same OPS, PRNG and
24 operations as `native_edit_byte_cuts`. A viewport flag means A/G agree on
snapshot text and cursor while N differs. Add absolute export, wraps and drained
replies for the second flag. Compare before resize. For reproducibility the SHA-256
of my `diff.rs` output is `ce929915bdafc92f6d10d7da948e7b82032b05474a5643c4400d31c467f78265`.
The historical programs live outside this checkout.

## Throughput and frame work

### Borrow rio-vt's workloads

I inspected the [published benches](https://github.com/raphamorim/rio/tree/54f7f9257ba84af84cccfc087fe4be50da6f1ded/rio-vt/benches)
and [upstream at 2956580](https://github.com/raphamorim/rio/tree/2956580a62e1b3fd68b276cb6b35488bdfe41586/rio-vt/benches).
The crate ships vt_input and vt_sync. Upstream adds Latin, Cyrillic, CJK, emoji,
64 KiB slices and vt_frame. I used the upstream additions on the **same published
engine**. No inference about unmeasured upstream performance.

- vt_input uses Criterion, sample size 20, fresh parser and grid per batch and a
  separate counting sink. vt_sync pairs bracketed and unbracketed frames and
  varies write size. vt_frame times consuming damage into a persistent snapshot
  separately from parsing. I borrowed their generators and timing boundaries.
  Parser-only results would omit the grid work being selected here.
- My runs used six fresh-process rotations per case starting NAGR and moving the
  first engine to the end each round. CPU 6, 120×40, 2,000 history rows, 4 MiB target
  rounded to complete lines or frames, monotonic wall time around feed only.
  Exclude generation, construction, final export and destruction. The host also ran
  builds and qualification tests. Treat small margins as provisional.
- N/A/G call `TerminalScreen::process_bytes`. R feeds `Processor::advance` into
  Crosswords with VoidListener and no framework observers. Separate executables
  were required. Linking both libraries into the same executable produced duplicate
  simdutf C++ symbols from the Ghostty archive and Rio's Rust dependency. Resolve
  this before claiming a four-engine feature matrix.
- The [raw table](default-engine-audit/engines.tsv) records case.read-size.actual-bytes
  and MiB/s. 9999999 means whole buffer. The last column counts rotations in
  which N beat **both integrated** alternatives. Medians are rounded.

| Input | Read | N | A | G | R | N wins / 6 |
|---|---|---:|---:|---:|---:|---:|
| plain | whole | 1750 | 161 | 940 | 1215 | 6 |
| plain | 64 KiB | 1179 | 106 | 758 | 818 | 6 |
| plain | 64 B | 306 | 117 | 27 | 990 | 6 |
| mixed ANSI | whole | 224 | 125 | 143 | 267 | 6 |
| mixed ANSI | 64 KiB | 118 | 72 | 89 | 200 | 6 |
| mixed ANSI | 64 B | 104 | 75 | 20 | 236 | 6 |
| two styles | whole | 166 | 113 | 123 | 211 | 6 |
| bare CSI | whole | 178 | 127 | 175 | 267 | 5 |
| distinct fg/bg half-blocks (unique) | whole | 201 | 185 | 154 | 256 | 6 |
| synchronized frames | 4 KiB | 366 | 159 | 361 | 837 | 3 |
| synchronized frames | whole | 135 | 161 | 537 | 853 | 0 |
| unbracketed frames (raw) | 4 KiB | 370 | 159 | 365 | 840 | 3 |
| Latin | whole | 929 | 133 | 665 | 207 | 6 |
| Cyrillic | whole | 1031 | 145 | 609 | 120 | 6 |
| multilingual CJK (east) | whole | 448 | 53 | 384 | 132 | 4 |
| Rio emoji status (em) | whole | 124 | 94 | 250 | 88 | 0 |
| Rio emoji status | 64 KiB | 141 | 83 | 244 | 100 | 0 |
| numbered Japanese (cjk) | 4 KiB | 259 | 101 | 315 | 169 | 0 |
| clustered continuous text (emoji) | 4 KiB | 72 | 75 | 51 | 99 | 3 |

Numbered Japanese uses 45,000 zero-based six-digit labels, a space, ten copies of
日本語 and CRLF. Continuous text sets 2027 then repeats 🧑🏽‍🚀🇵🇱é❤️中 100,000 times.
The two CJK rows vary content and chunking together. The emoji rows also vary
mode and wrapping. The reversals rule out a single Unicode ranking.
Mode-dependent widths and ED 2 history policy change work done. G retained zero
history rows on the frame cases where N/A/R retained 2,000.

### Large synchronized writes

On Native, [three further trials](default-engine-audit/sync.tsv) at each size gave
whole-write medians of 305, 251, 144 and 129 MiB/s at 256 KiB, 1, 4 and 8 MiB. At 8 MiB, the 4 KiB median
was still 384 MiB/s. In
[`native.rs` at the audited revision](https://github.com/tui-lipan/tui-lipan/blob/4bbe5c3a65fb820abcc98585e48fe319344cede2/src/widgets/terminal/screen/engine/native.rs#L518-L520) the synchronized path
appends up to 2 MiB to `held` **before** finding the first end marker and
resubmitting the remainder. For the 4,199,443-byte case the first frame needs
about 5 KiB. Successive short frames repeatedly copy the unconsumed suffix.
This explains a mechanism consistent with the curve. Savings from changing it
remain unverified. Search incoming bytes first, handle split terminators at the
join and copy only through the marker. Keep bounds and run all partition tests.
Prioritize actual large-write callers such as replay before tuning normal PTY reads.

### Compare with the last implementation before #686

[Ten paired runs](default-engine-audit/previous.tsv), same harness, alternating
order for the two-Native cases. P is `14ddce2`. For Neovim and btop rotate five
engines and reverse order for the second five. Concatenate 128 copies of the
repository's nvim-edit.vt or btop-sample.vt at the common 120×40 geometry using
4 KiB reads. This is a parsing workload. The individual recordings were captured
at 80×24 and the fixture tests use their original geometry.

| MiB/s | P | N | A | G | R | N beats P |
|---|---:|---:|---:|---:|---:|---:|
| Neovim | 240 | 247 | 155 | 148 | 436 | 9/10 |
| btop | 234 | 266 | 159 | 144 | 202 | 10/10 |
| Plain 64 B | 311 | 322 | | | | 8/10 |
| Mixed 64 KiB | 181 | 188 | | | | 6/10 |
| Rio emoji 64 KiB | 192 | 191 | | | | 5/10 |
| Numbered Japanese 4 KiB | 278 | 271 | | | | 0/10 |
| Synchronized whole | 138 | 144 | | | | 10/10 |

No median throughput regression exceeded 5% in this subset. Investigate the
consistent 2.3% Japanese loss on a quiet host. The absolute mixed and emoji rates
moved substantially between campaigns. Use only within-campaign pairs.

### Snapshot work after a change

Medians in microseconds per update over six rotations. Each process primes 200
history lines and 40 rows of ten colored runs, warms 100 frames and averages the
next 2,000. Use upstream vt_frame cursor, typing, status, reverse index and redraw
preparations outside the timer. N/A/G time `render_snapshot()` including dropping
the returned handle. R consumes damage, resets it and copies visible styled rows
into persistent storage, clearing dirty flags. R's narrower contract is a design
lead. It does not measure a complete tui-lipan snapshot.

| Change | N | A | G | R | N wins / 6 |
|---|---:|---:|---:|---:|---:|
| Cursor only | 8.18 | 7.86 | 9.68 | 0.11 | 3 |
| Type one character | 6.87 | 5.97 | 7.70 | 0.27 | 2 |
| Cursor and status | 8.11 | 7.60 | 10.65 | 0.29 | 3 |
| Reverse scroll inside margins | 15.36 | 15.35 | 50.55 | 8.29 | 4 |
| Rewrite styled screen | 25.95 | 24.26 | 64.26 | 11.69 | 3 |

Measure the cost of publishing equivalent text, cursor, attributes and selection
before considering Rio's damage tracking for Native. An ASCII ingestion win buys
little when a user types one character.

## History, memory and resizing

### Full history versus spare capacity

Six rotations, separate process per measurement. Feed 350,000 lines at 120×40,
50,000 history, 4 KiB reads within batches of 1,000. For zero-based i use foreground
RGB (i mod 255, floor(i/255) mod 255, floor(i/65536)), seven decimal digits, space,
90 x's, reset and CRLF. Measure proportional set size (PSS) relative to a newly
constructed screen every 50,000 lines. No forced idle compression. Every engine
retained exactly 50,000 history rows and the expected 50,039 nonblank lines after
trimming terminal whitespace. All six repeats agreed.

| Median per process | N | A | G | R | N wins / 6 |
|---|---:|---:|---:|---:|---:|
| PSS delta after last batch, MiB | 17.54 | 18.77 | 54.08 | 54.84 | 6 |
| 100 jumps with snapshot, ms | 2.36 | 2.15 | 5.47 | — | 0 |
| Replay export, ms | 66.09 | 48.82 | 88.21 | — | 1 |
| Fresh import, ms | 12.49 | 40.50 | 19.65 | — | 6 |
| Narrow 120 → 70, ms | 11.14 | 98.96 | 10.49 | 14.95 | 1 |
| Widen 70 → 120, ms | 6.87 | 44.24 | 4.15 | 1.63 | 0 |
| History rows after both | 24,981 | 24,981 | 25,889 | 24,981 | — |
| Spare narrow 120 → 73, ms | 1.02 | 40.60 | 2.17 | 3.20 | 6 |
| Spare widen 73 → 120, ms | 0.81 | 24.69 | 1.52 | 0.72 | 6 |

Raw `life` and `spare` timings are microseconds (`n` narrow, `w` widen).
Jump to offsets 0, 500, …, 49,500 and return to live. Integrated replay exports
were each 6,556,306 bytes and restored the entire physical text exactly. Export
and import were timed separately. R has no comparable framework export or scroll
operation here. N/A/G did the reads and dropped the restored screen before resize.
R did no replay. On narrowing, wrapping consumes capacity. Every final string
matched a suffix of the generator, but G retained more lines. Do not equate
measured speed with equal work or promise identical eviction boundaries.

The spare test uses 10,000 rows with a five-digit counter, space, 14 copies of
文字abc and CRLF. Column 73 falls just after a wide glyph. All four
returned the full original text and 9,961 history rows in all trials. Both tests
use mostly repeated payload. They do not replace independent random rows, retained
allocation checks after widening or checks of styled trailing blanks.

### Shift the margin one cell and randomize glyphs

I ran [six further rotations](default-engine-audit/margin.tsv) without the concurrent
builds. Use the same spare geometry but narrow to **72** columns, cutting the second
wide glyph of a group. Keep the labels and ASCII fixed. Compare the repeating
payload with two independently varying ideographs in every group. For group j,
advance the same unsigned 64-bit xorshift (13 left, 7 right, 17 left) once from
the row's evolving state, initially row index + 1. Add state mod 20,000 and
(state shifted right 32) mod 20,000 respectively to U+4E00.

| Median ms | N | A | G | R | N wins / 6 |
|---|---:|---:|---:|---:|---:|
| Fixed narrow | 0.62 | 27.67 | 1.50 | 1.95 | 6 |
| Distinct narrow | 2.62 | 27.70 | 1.49 | 1.84 | 0 |
| Fixed widen | 0.57 | 14.45 | 1.04 | 0.57 | 6 |
| Distinct widen | 1.79 | 14.76 | 1.04 | 0.55 | 0 |

All 48 round trips returned the complete input text and 9,961 history rows.
Native's narrow cost grew 4.2×. This replicates the sensitivity behind the
[earlier cache experiment](production-qualification.md#reflow-split-cache-for-patched-history-lines).
The specific cause on this revision is unverified. Profile distinct rows before
reintroducing a bypass. Compare within this block because the background load
changed from the 73-column campaign.

### One million lines through Rozi

One private local session per engine. 120×40 outer PTY, 35 pane rows, 50,000
history. A raw child wrote 20 blocks of 50,000 lines, in groups of 500, foreground
RGB from the low three bytes of the index, seven digits, a space, 68 x's, reset
and CRLF. At each boundary wait for an unambiguous changing marker in client
output, settle 80 ms, sample both Linux smaps_rollup files and release the child.
[All 60 PSS samples](default-engine-audit/rollover.tsv) precede full captures.

| Absolute PSS, MiB, 250k → 1M | N | A | G |
|---|---:|---:|---:|
| Server | 28.9 → 28.6 | 35.6 → 35.4 | 65.8 → 65.8 |
| Client | 39.8 → 40.2 | 46.8 → 47.6 | 77.5 → 77.7 |

No sustained 10% growth in the 15 subsequent rollovers. The private server
endpoint and UI socket each returned 50,035 lines including the marker. For each,
all 50,034 data rows matched regenerated indices 949966 through 999999 and payload.
Color fidelity and repeated capture memory remain unverified. Keep the
[static capture control](parser-and-session-transport.md) separate from rollover.
These numbers give no reason to introduce an allocator change or a new history
arena. Look first at the cost of exporting a retained history and widening it.

## Live application evidence

### Check the generator as well as both endpoints

I adapted the generator from [Rozi #580](https://github.com/tui-lipan/rozi/issues/580)
to twelve consecutive floods on one attached session per engine,
in order N, A, G. Each sends 12,000 dense per-cell SGR rows then 50,000
seeded Latin rows (Python random seed 222, 77 draws per row from
`aüšłêßéź`). Wait for the final marker, settle 120 ms and read the last 50,000
data rows through each endpoint. Keep draining the outer PTY while capturing.
An initial undrained Native pilot timed out on the sixth UI capture after five
clean pairs. It is excluded from the [completed series](default-engine-audit/flood.tsv).

| Compared with the generator | N | A | G |
|---|---:|---:|---:|
| Floods with wrong server text / 12 | 0 | 12 | 0 |
| Wrong server rows / 600,000 | 0 | 78 | 0 |
| Wrong client rows / 600,000 | 0 | 79 | 0 |
| Client/server differences | 0 | 1 | 0 |

Alacritty flood 9, job 13187 had `ßaé` on the server and `ßé` on the client.
It persisted on a second UI capture one second later. The other 78 incorrect
rows would pass a client-equals-server oracle. The split UTF-8 defect in the
[fixture at the audited revision](https://github.com/tui-lipan/tui-lipan/blob/4bbe5c3a65fb820abcc98585e48fe319344cede2/tests/fixtures/terminal-corpus/utf8-split.toml) is a lead.
The actual PTY cuts were not traced. Twelve correlated trials cannot clear
the historical Native or Ghostty incidents.

### Interactive smoke tests

In fresh private homes and XDG/runtime directories I attached a real PTY client
to a named server. On each engine I opened a file with Japanese text and distinct
top and bottom markers in Vim with no user config, Neovim --clean, less and
less inside a private nested tmux. I checked emitted marker fragments and full
server markers, navigated to the end, resized 120×40 → 95×34, sent G again,
quit and restored the original size. All 12 combinations reached both markers
and recovered the last marker after G. On resize alone only Vim and Neovim
retained the bottom marker on all engines. The pagers' repositioning needs
an application-level expectation. All three sessions detached and reattached
with a shell marker visible. This checks useful paths without certifying all
styles, input modes, images, paste, remote clients or cold resurrection.

### Key to client frame

The UI ran in a local PTY at 120×40 with animations off. Send cycling lowercase
ASCII bytes to the attached client. A raw Python child assembles and verifies
one or eight identical bytes, writes CR and one distinct Cyrillic code point
(U+0410 plus the input byte) per byte. Stop the monotonic timer when the
whole expected sequence and a following synchronized-frame end marker arrive
at the outer PTY. This excludes monitor delay. The burst deliberately measures
one child response after all eight keys. It does not model eight split echoes.

Rotate NAG, AGN, GNA, repeating. Discard 80 warm-up keys per mode. Each session
runs singles then bursts. The initial series (`lat`) used 2,000 keys each, 1 ms
between singles and 250 bursts. The extended series used 2,000 singles paced
500 µs after each response and 1,000 back-to-back eight-key writes, each awaiting
its reply. No overlap between sessions. A direct PTY control with the same child
and initial cadence had median session p99 of 26.0 µs single and 6.6 µs burst
over five runs. It ends on the response bytes. Do not subtract these percentiles.

| Median session p99, µs | N | A | G | N / faster reference, paired median [95%] | Pairs over 1.10 |
|---|---:|---:|---:|---|---:|
| Initial single | 153.5 | 157.6 | 162.7 | 0.93 [0.90, 0.99] | 0/5 |
| Initial burst | 170.4 | 160.9 | 158.8 | 1.03 [0.85, 1.35] | 1/5 |
| Idle single | 122.8 | 121.7 | 134.8 | 0.97 [0.92, 1.04] | 0/10 |
| Idle burst | 137.1 | 136.5 | 149.7 | 1.01 [0.97, 1.11] | 3/10 |
| Compiling single | 184.9 | 178.7 | 204.6 | 1.02 [0.98, 1.15] | 3/10 |
| Compiling burst | 190.7 | 217.6 | 241.9 | 1.01 [0.89, 1.02] | 0/10 |
| Neighbor single | 176.7 | 274.7 | 221.7 | 0.81 [0.75, 0.86] | 0/5 |
| Neighbor burst | 194.0 | 288.1 | 213.6 | 0.86 [0.80, 1.14] | 1/5 |

[Every session](default-engine-audit/latency.tsv) includes nearest-rank p99,
median and maximum. Approximate percentile intervals use 20,000 resamples of
complete three-engine blocks with replacement, computing the median of
N/min(A,G). Five blocks give little precision. Initial runs overlapped builds.
During the extended compilation series (`loaded`), compiler or linker CPU
ticks advanced on 367 of 367 successive ~250 ms intervals, versus 0 of 338
idle. Sampled across the campaign, with variable worker counts. For `near2`
a visible lower split targeted 128 colored rows of 78 printable characters
every 4 ms. This is offered load. Sustained delivered rate was unverified.

**Idle passes the absolute limit. Loaded equivalence remains inconclusive.**
The first compiling single-key block had p99 of 6.50, 3.62 and 4.18 ms for
N/A/G. All three also exceeded 1.5 ms in block three. A median-only verdict
would conceal both. No scheduler trace attributes the excess to an engine.
Native did well next to a busy pane. Keep this as a separate workload and
repeat with unconstrained floods, split replies and transport tracing.

## Recommendations at the time of the audit

1. **Fix and freeze the three minimal cases.** Prioritize the live charset
   divergence and Native tab regression. Resolve selective erase explicitly.
   Cover replay into other engines and after a client upgrade. Set a checkpoint
   contract for partial synchronized updates, pending UTF-8 and CSI. Add the first
   subsequent byte or control to ordinary tests. Snapshot equality is insufficient.
2. **Use independent expected results.** Add seeded endpoint-to-generator
   comparisons to the flood gate. Keep #580 open until traced. For VT behavior
   use [esctest2](https://github.com/ThomasDickey/esctest2) for automated control
   cases and [vttest](https://invisible-island.net/vttest/) for visual scrolling,
   margins and character sets. Review each supported profile. A reference vote
   and a corpus that permits known defects cannot establish conformance.
   Add [ucs-detect](https://github.com/jquast/ucs-detect) categories for contested
   widths, variation selectors, regional indicators and scripts outside emoji.
   I reviewed these projects without running their full suites.
3. **Keep the 10% guardrail, define what counts before measuring.** Require the
   actual default candidate to avoid user-visible regressions against Alacritty
   and separately identify gaps against the fastest equivalent implementation.
   The faster reference changes between rows. Requiring a universal win can
   keep an incumbent that loses text. Do not waive the present resize misses.
   Split full and spare capacity, repeated and distinct payloads, and common PTY
   read sizes from giant replay writes. State absolute milliseconds alongside
   ratios. Measure steady, first and repeated exports and post-widen allocations.
4. **Resolve latency uncertainty with paired sessions.** Predeclare an absolute
   stall budget beside the relative bound. Require a confidence interval on
   paired ratios and retain individual misses. Randomize blocks under matched
   compilation and record worker occupancy per session. Use
   [vtebench](https://github.com/alacritty/vtebench) to isolate PTY draining,
   the [loaded echo approach](https://github.com/simota/TerminalBench) for
   contention and [Typometer session measurements](https://github.com/imsnif/benchmark-methodology)
   if claiming visible latency. These endpoints answer different questions.
5. **Repeat on the shipping stack.** Qualify actual selectable Rozi builds and
   the same revision on Linux, macOS and Windows, including paste, reconnect,
   shell exit, mixed upgrades, images and remote sessions. Revisit switching
   only with a documented rollback selector. Pilot rio-vt separately after
   resolving the duplicate symbols and accounting for replies, observer work,
   scrollback, replay and snapshot construction. Revisit a decoded-row cache
   only if profiles show a meaningful scrolling cost. Earlier allocator changes,
   synthetic wrap glyphs and fresh-client digest reconnects do not address the
   measured failures.

## Measurement pitfalls

- A partition pass establishes deterministic ingestion. A self-replay pass
  establishes consistency. Neither answers whether the terminal did the right
  thing. The 100,000-seed experiment found a failure outside both reference flags.
- Endpoints can agree on damaged text. Matching bytes can also occupy different
  columns. Inspect cursor, mode, copy output and the next operation.
- Fixed-size history can discard valid rows during reflow. Compare retained
  suffixes and counts separately. RSS, process PSS and retained allocations
  are different measures.
- Rio's standalone numbers omit adapter costs. The live Rozi build included a
  lab selector and the view compatibility changes above. Upstream PRs, historical results and the lab results
  have separate scopes. None of the microbenchmarks measure presentation on glass.
