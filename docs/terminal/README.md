# Terminal emulation experiments

These experiments compare the Native, Alacritty and Ghostty engines behind the `Terminal`
widget. Rozi is the client and server we used to test live sessions. Start with a topic
below or [read the logs in order](#experiment-logs).

**Native passed the [extended qualification](experiments/extended-qualification.md)**
on tui-lipan `849ffe5` and Rozi `02fdccf`. The framework now uses
[Native by default](../widgets/terminal.md#native-engine) on `main`.
[Rozi chooses its engine separately](experiments/extended-qualification.md#what-changed-after-qualification).
Earlier logs describe the defaults at the revisions they measured.
See the [release criteria](../native-terminal-readiness.md) for how to evaluate a candidate.

The [independent Native audit](experiments/native-correctness-audit.md) shows where a restored
screen diverged from a running session. The [repair results](experiments/native-replay-repairs.md)
cover the fixes, the Rozi memory check and the remaining performance costs.
The [default engine decision](experiments/default-engine-qualification.md)
compares the repaired build on three platforms and shows how to reproduce
the loss on reconnect. [Unicode recovery and loaded input](experiments/continuation-and-latency.md)
covers the fix and shows what happened when all three benchmark slots ran Native.
[Right-margin motion and input on lipan-pty](experiments/margin-and-pty-qualification.md)
explains the next two cursor fixes and why loaded input blocked that build.
[Wrapping over occupied text](experiments/occupied-margin-and-input.md)
covers the lost character at the edge, a comparison with xterm on 492
streams and the effect of sending a keystroke in one socket write.
[Unicode rows and paired input latency](experiments/unicode-rows-and-latency.md)
compares reading the viewport after every batch with letting rows scroll
straight into history. It measures latency against each reference separately.
[Rapid typing under compilation](experiments/rapid-input-under-load.md)
follows up on the inconclusive comparison against Alacritty.

“Adopted” means the idea ran in the cited revision. [#689](https://github.com/tui-lipan/tui-lipan/pull/689)
restored review fixes that the original integration missed. The [before-and-after probes](experiments/production-qualification.md#what-reached-main-codex)
show which behaviors changed on `main`. Repeat the relevant probe on the release commit
before citing a shipping behavior.

## Parsing and ingestion

For a direct comparison of lipan-vt, Alacritty, Ghostty and Rio, start with
[the standalone benchmark](../perf.md#standalone-terminal-throughput).
It measures ingestion, playback, small writes, memory, resizing and screen reads
without the framework or a PTY. The [0.2.0 report](https://github.com/tui-lipan/lipan-vt/tree/v0.2.0/docs/experiments/development-workloads)
adds changing logs, compiler diagnostics, streamed Markdown and unique rows.
The [earlier results](https://github.com/tui-lipan/lipan-vt/tree/main/benches/standalone-vt)
explain why the original 21 cases have a different winner on btop when Rio starts
with grapheme clustering disabled.

For the earlier comparison of standalone and integrated engines, see the
[standalone ingestion comparison](experiments/standalone-ingestion.md).
It separates parser and grid throughput from the work done by the host.
For small reads and output sent to a client, see
[fragmented reads and output recording](experiments/fragmented-reads-and-recording.md).
The follow-up measures standalone parsing, recording and live sessions separately.
[Split reads and repeat commands](experiments/split-reads-and-repeats.md) compares
tiny variable reads and measures the same progress bar sent two ways.
[Insert mode and line redraws](experiments/insert-and-redraw.md) follows the two
small-read losses and compares Bash editing under VT102 and xterm.
[Character shifts and backspaces](experiments/character-shifts.md) shows why the
length of a word and the size of a read can change the cost of the same Bash edit.
[Rozi output and terminal row edits](experiments/output-pipeline.md) traces a gap
between standalone playback and an attached client to the previous contents of the row.

Why did an editor run slowly when a colorful build log was fast? In the original recordings,
96–98% of Neovim's bytes went through the parser one byte at a time.
[Byte counters](experiments/parser-and-session-transport.md#per-path-byte-counters) exposed
where batching stopped. Compare the fixes for [escapes split across reads](experiments/parser-and-session-transport.md#read-boundary-stash-for-sequences-cut-by-a-read)
and [frequent color changes](experiments/parser-and-session-transport.md#inline-vte-exact-sgr-parser).
The [scan and cache comparison](experiments/production-qualification.md#scan-printable-runs-with-and-without-a-styled-row-cache)
separates time spent parsing a row from work done when that row enters history.

## Unicode and grapheme clustering

Start with [how the grid groups characters into visible symbols](experiments/native-engine-foundations.md#grapheme-clustering-and-dec-mode-2027).
For emoji, see how [sharing short sequences](experiments/unicode-and-scrollback.md#shared-measured-short-grapheme-suffixes)
reduced repeated work. For text with combining marks, see [what still runs after a row fails bulk encoding](experiments/unicode-and-scrollback.md#a-rejected-row-ends-one-kind-of-batching).
The [emoji composition controls](experiments/production-qualification.md#change-emoji-composition-without-changing-the-engine)
explain why one repeated sequence predicted the wrong winner in Rozi.

## Scrollback storage and compression

[Compact history in the Alacritty adapter](experiments/external-engines.md#compact-styled-scrollback-below-alacritty)
cut memory across four Rozi panes from 1,255 to 179 MiB. Native later
[packed recurring emoji](experiments/unicode-and-scrollback.md#pack-recurring-wide-graphemes-as-one-byte-references)
and [mixed graphemes](experiments/unicode-and-scrollback.md#inline-mixed-graphemes-in-history).
The latter saved memory but made scrolling 9–13% slower in that round.

## Resize and reflow

The [first reflow cache](experiments/production-qualification.md#reflow-split-cache-for-patched-history-lines)
helped repeated rows and slowed distinct text. Test both with
[independently generated rows](experiments/production-qualification.md#independently-generated-history-benchmarks).
In the [label experiment](experiments/production-qualification.md#change-one-label-byte-before-redesigning-row-sharing),
changing one input byte explained a slowdown that initially looked like a styling cost.
For wide characters, [separating glyph width from styling](experiments/production-qualification.md#wide-glyphs-independent-of-style-runs)
reduced memory for 50,000 distinct rows from 113.70 to 15.13 MiB.
Check [unfinished lines](experiments/native-engine-foundations.md#remove-the-final-newline-before-testing-reflow)
and [history with spare capacity](experiments/production-qualification.md#distinguish-rollover-from-a-resize-with-spare-capacity)
before generalizing a result from a full log.

## Rendering and snapshots

For redraw costs, compare [reusing Ghostty rows](experiments/external-engines.md#reuse-ghostty-row-storage)
with [removing a second grid comparison](experiments/external-engines.md#native-output-grid-as-the-snapshot).
For missing characters in exported text or PNGs, start with the
[flag and variation selector cases](experiments/external-engines.md#preserve-neighbors-of-variable-width-symbols-in-captures).

## Session restoration and transport

[Reusing styled history](experiments/unicode-and-scrollback.md#reuse-styled-history-during-export-and-replay)
made dense replay about 31× faster in isolation. Rozi clients still had to receive and parse
the history. [Viewport-first attach](experiments/parser-and-session-transport.md#reading-the-reattach-results-codex)
let users type while older rows arrived. The measurements separate first frame, first key
echo and complete history. [Reconnect by sequence number](experiments/unicode-and-scrollback.md#reconnect-by-sequence-and-digest)
would require a client that still holds the previous session state.

## Input latency

For a slow response under load, start with the
[192-round comparison](experiments/rapid-input-under-load.md) and
[compiler placement experiment](experiments/rapid-input-under-load.md#does-separating-the-compiler-workers-help).

Use the [paired latency gate](../native-terminal-readiness.md#paired-latency-gate)
to collect a new run or [check all six comparisons](experiments/extended-qualification.md#latency-results).

For periodic stalls, see the [process discovery experiment](experiments/production-qualification.md#isolating-host-latency-codex)
and the [recovered scan-window measurements](experiments/production-qualification.md#a-scan-window-peak-and-a-session-percentile-answer-different-questions).
For bursts of keys, compare the [reader pause experiment](experiments/production-qualification.md#burst-attribution-and-the-pty-reader-pause)
and [adaptive pseudo-terminal (PTY) batching](experiments/production-qualification.md#adaptive-pty-batching-for-split-echoes).
The [Unix PTY benchmark](../perf.md#unix-pty-reads) stops at the reader callback, before the
screen updates.
The [scheduler controls](experiments/external-engines.md#separate-cpu-contention-from-wheel-processing)
and [paired burst analysis](experiments/production-qualification.md#resample-rotations-and-keep-the-faster-reference-variable)
show how CPU placement and sample size affected the conclusions.

## Memory management

Measure memory while the pane is active, after it goes idle and
[after the first full export](experiments/external-engines.md#compare-the-same-history-before-and-after-a-reader-touches-it).
If memory grows with each capture, compare the [allocator experiments](experiments/unicode-and-scrollback.md#allocator-policy-for-repeated-captures)
with [streaming Rozi captures](experiments/parser-and-session-transport.md#control-captures-and-memory-growth).
Keep the history fixed to distinguish client allocations from server eviction.

## Correctness and compatibility

The [four-engine audit](experiments/default-engine-audit.md) shows how a restored
screen could look correct until the next keystroke. The [replay fixes](experiments/native-replay-and-throughput.md#what-went-missing-on-reconnect)
cover line drawing, copied tabs and selective erase.

The [36,330 byte splits](experiments/unicode-and-scrollback.md#reproducing-the-byte-cuts-codex)
check that Native produces the same result whether it receives a trace whole or in two parts.
Agreement with the other engines is a separate question. See [cross-platform reconnection with images](experiments/production-qualification.md#live-reconnect-with-images-across-platforms),
[Native-only builds](experiments/native-engine-foundations.md#testing-the-downstream-build-codex)
and [independent checks of the integrated build](experiments/parser-and-session-transport.md#independent-qualification).
The [cold restart experiment](experiments/production-qualification.md#verify-the-image-source-and-the-visible-pixels-separately)
distinguishes restoring an image from displaying it or having the shell send it again.

## Rejected approaches and open opportunities

| Idea | What the evidence says | When to revisit |
|---|---|---|
| [Clear only the used prefix](experiments/native-engine-foundations.md#erase-only-the-used-prefix-of-a-styled-row) | Rejected. Styled output took 25.52 versus 25.51 ms. | If clearing dominates on mostly empty rows. |
| [Index multibyte offsets](experiments/native-engine-foundations.md#compare-a-multibyte-index-with-a-sequential-walk) | Rejected. ASCII improved but accented text regressed. | If repeated random access can amortize indexing. |
| [Bypass reflow buffering for distinct rows](experiments/production-qualification.md#which-review-changes-to-restore) | Superseded. The old shortcut would skip splitting and rejoining buffered rows. | If a replacement preserves repartitioning across widths. |
| [Buffer the whole replay writer](experiments/production-qualification.md#buffer-the-whole-replay-writer) | Deferred. The prototype was fast but reproduced a style loss. | If small writes still dominate after the later serializer changes. |
| [Specialize the renderer](experiments/production-qualification.md#measure-a-changing-frame-before-specializing-the-renderer) | Deferred. Timing a snapshot and a full frame did not isolate painting. | If changing-frame profiles justify another renderer. |
| [Broaden cluster starts](experiments/production-qualification.md#broaden-the-eligible-cluster-starts) | Reverted. The handoff reported no clear gain (unverified). | If the rest of the cluster can stay batched too. |
| [Force a wrap with a synthetic glyph](experiments/production-qualification.md#a-passing-replay-frame-can-hide-a-changed-previous-character) | Rejected. The next repeat command exposed the synthetic character. | Only with a way to preserve the preceding graphic character. |
| [Quadratic bracket scanning](experiments/unicode-and-scrollback.md#brackets-bound-the-reverse-scan) | Rejected. Each reverse scan stops at the preceding bracket in the proposed input. | If the stop condition changes. |
| [Paged history with idle compression](experiments/unicode-and-scrollback.md#paged-logical-line-arena-with-idle-compression) | Deferred. Packing already reduced active memory. The proposed compressor was never built. | If inactive panes dominate memory again. |
| [Cache decoded viewport rows](experiments/parser-and-session-transport.md#decoded-viewport-row-cache-for-packed-history-scroll) | Deferred. Unpacking rows added work during scrolling. | If live sessions reproduce the slowdown. |
| [Handle common control sequences directly](experiments/parser-and-session-transport.md#native-dispatch-of-common-tui-csis) | Deferred. Profiles identified a cost in Neovim and btop. The projected gain remains unverified. | If recorded applications still spend significant time in control dispatch. |
| [Bypass the replay spool](experiments/unicode-and-scrollback.md#viewport-first-attach-still-uses-the-replay-spool) | Deferred. Rozi spilled exports above 256 KiB to a file. The latency cost remains unverified. | If server export stalls near that threshold. |

## Experiment logs

The campaign IDs match historical branches and benchmark archives. The logs preserve the
original measurements, discarded ideas and reasons for each decision.

| Log | Campaigns | Main question |
|---|---|---|
| [Alacritty and Ghostty before the Native engine](experiments/external-engines.md) | vt0 | [Why build an engine?](experiments/external-engines.md#when-to-prototype-an-engine-codex) |
| [Native engine foundations](experiments/native-engine-foundations.md) | vt1–vt3 | Can a compact Rust engine handle editing, Unicode and replay? |
| [Qualifying Native for production](experiments/production-qualification.md) | vt4–vt7 | How does it behave in real applications across platforms? |
| [Unicode, scrollback and replay](experiments/unicode-and-scrollback.md) | vt8–vt10 | What can we share or skip when storing and replaying history? |
| [Native parsing and Rozi session transport](experiments/parser-and-session-transport.md) | vt11 | How quickly can a reattached user see output and type? |
| [Four-engine audit before the Native replay fixes](experiments/default-engine-audit.md) | Independent audit | Which defects did the first write after reconnect expose? |
| [Reconnecting mid-character and speeding up Native](experiments/native-replay-and-throughput.md) | Audit follow-up | What happens when the next byte arrives, and how much does repeated input matter? |
| [Reattachment and redraw](experiments/reattach-and-redraw.md) | Reconnect | What survives when a session reconnects mid-update? |
| [Scrolling and Unicode replay](experiments/scrolling-and-unicode-replay.md) | Scrolling | What limits throughput and loaded key latency? |
| [History search and resize](experiments/history-search-and-resize.md) | Long sessions | How do search results and wrapped rows survive resizing? |
| [Standalone ingestion](experiments/standalone-ingestion.md) | Standalone crate | Where does lipan-vt gain or lose against rio-vt? |
| [Fragmented reads and output recording](experiments/fragmented-reads-and-recording.md) | vt-boost | How much of a parser improvement reaches an attached Rozi client? |
| [Split reads and repeat commands](experiments/split-reads-and-repeats.md) | vt-boost-next | Which streams benefit from batching, and where does Rio still lead? |
| [Insert mode and line redraws](experiments/insert-and-redraw.md) | vt-boost-runs | When can moving text once per row speed up an attached client? |
| [Character shifts and backspaces](experiments/character-shifts.md) | vt-boost-ich | How much does batching cursor moves help when editing a command line? |
| [Rozi output and terminal row edits](experiments/output-pipeline.md) | vt-boost-pipeline | Why did the same Bash output run faster on a fresh line? |
| [Native correctness audit](experiments/native-correctness-audit.md) | Independent review | What changes on the first input after reconnecting? |
| [Replay, reflow and full captures](experiments/native-replay-repairs.md) | Audit follow-up | Does a reattached client match the original after the next command? |
| [Default engine decision](experiments/default-engine-qualification.md) | Qualification | Which checks still block the switch after the replay repairs? |
| [Unicode recovery and loaded input](experiments/continuation-and-latency.md) | Qualification follow-up | Does a character survive reconnect if its width changes, and can the latency test distinguish engines? |
| [Right-margin motion and input on lipan-pty](experiments/margin-and-pty-qualification.md) | Cross-platform qualification | Does Native agree with xterm after indexing, and does it meet the input target on the new PTY stack? |
| [Wrapping over occupied text](experiments/occupied-margin-and-input.md) | Compatibility and latency | Does a character survive a wide wrap, and how much does a smaller number of socket writes help? |
| [Unicode rows and paired input latency](experiments/unicode-rows-and-latency.md) | Throughput and latency | When should Native expand Unicode rows, and how reliably can we measure a 10% latency gap? |
| [Rapid typing under compilation](experiments/rapid-input-under-load.md) | Input latency | How much time goes to terminal processing, and does leaving CPU cores free help? |
| [Extended qualification](experiments/extended-qualification.md) | Default engine decision | Did Native meet the release criteria with rapid, paced and burst input in one run? |

Compare variants within a run. The host changed from an Intel Core Ultra 5 338H to a Ryzen 7
9700X at vt8. Paths under `vt*-results/` refer to external archives. See the
[benchmark guide](../perf.md#terminal-history-and-replay) for commands, workloads and memory metrics.

The [framework experiments](../design/framework-experiments.md) cover dependencies, host input,
image encoding, highlighting and browser presentation. Emulation has its own logs so the
history can move with the engine if it becomes a separate crate.

## Using the vt0–vt7 evidence (Codex)

The original benchmark bundles are external. The numbers in their filenames usually identify
the start of a campaign. For example, the #638 results are in `performance-632`. These are
historical measurements on Linux x86-64, Intel Core Ultra 5 338H and Rust 1.96.1 unless a
specific host is named. See each bundle's `REPRODUCE.md` for toolchains, patches and fixtures.
Some integration commits were local. Use the archived patches when available.

| Campaign | Bundle | How to identify the relevant run |
|---|---|---|
| vt0 | `performance-599`, `performance-604` | Pane rendering, then memory and contention. The latter's combined build was `cc70461`. Separate component timings overlap. |
| vt0–vt1 | `performance-608` | #607 baseline `934849f`. The prototype, the integrated verification at `f01d7cf` and the isolated grid have separate results. |
| vt2 | `performance-613` | Timed integration `0cb4812`, final verification `f8b93b6`. See the revision table for intermediate repairs. |
| vt3 | `performance-621` | Baseline `2b58b21`, combined `97af569`, standalone feature check `1a06fbb`. Check the filename against the build instructions. |
| vt4 | `performance-632` | Baseline `3cadfb89`, measured `cb9e4ae7`, test-only follow-up `7d3891bd`. |
| vt5 | `performance-645` | `feb9b220`. The application comparison also included a Rozi process-discovery change. Use `sweep/` for the isolated intervention. |
| vt6 | `performance-650` | `4e7ae5bc`. The staged PTY interventions used separate instrumented binaries. |
| vt7 | `performance-658` | `41a602ee`. Keep the initial and repeat recovery series separate from diagnostic profiles. |

For a paper, record the exact build, engine versions, feature flags, history limit, input
generator and read sizes. Name the unit of replication (process, session or paired rotation)
and the endpoint. A client frame, the first visible marker and complete verified scrollback
can finish at different times. Report the negative controls, exclusions and repeat series.
Where only medians survive, pairwise agreement and uncertainty remain unknown.
For a stacked change, record the measured commit, the reviewed branch tip and the actual
merge separately. The [side-branch replay probes](experiments/production-qualification.md#replay-the-reviewed-cases-on-the-integration-tree)
show how a later test can pass on one and fail on another.

<details>
<summary>SHA-256 of the historical compressed archives</summary>

These identify the copies used for this audit. They do not provide public download locations.
The seven bundles from `performance-608` onward also passed their internal `SHA256SUMS`
checks. The host-specific scripts and raw application records are outside this repository.

```text
31be122b37e51ccd7d752b892cc2f65819f0661461d3c4c7ce902f382becbead  performance-599.tar.gz
f892ce438bcf6481d5fe4d3d2ecec87289aa5c699be52a0513309ef38c61cb1b  performance-604.tar.gz
93db0a602c37133d1f53bf3eb5883113110aaa64c54457dd8f06d6f11a61009a  performance-608.tar.gz
069bdd67e0b5de0e05371d28f974cdd9a0c11559db1f05246e09fe4fb4f6cf2f  performance-613.tar.gz
08f0f6aeb52c354b2d8495ec5e52ce58dd6b3b7a161b67181709829ad928f406  performance-621.tar.gz
ae9cd5388af71bf0c55d6d693c86dd067d386a90e85a6f66b19bd567ad2fd855  performance-632.tar.gz
4f3f81ceccda2020a62ed49e9e251d8e0f63d3b5240b212c1878bbb0be757658  performance-645.tar.gz
7f5bef468772d8639187fd06cb620da0a348cf81fe5d8ab981d56f65599217e0  performance-650.tar.gz
bc32db31447d3b9ead34eb7d05497a9da9119870718486e99d5431aa82b205a6  performance-658.tar.gz
```

</details>

## Entry format

Give new logs a descriptive filename and title. Keep campaign IDs in the introduction and
the table above. Link the relevant findings from the topic sections. Group entries by area,
with one entry per experiment, idea, prototype, variant or measurement method.

```md
### <short name>
- Idea: what was tried and why.
- Where: branch or commit, files, script.
- Result: key numbers with the baseline, workload, number of rotations and pair agreement.
- Verdict: adopted (PR #) | rejected | deferred | inconclusive.
- Why: the reason for the verdict.
- Revisit if: the condition that would make it worth trying again, or "never: <reason>".
- Evidence: where the raw data or PR is.
```

End each log with a "Measurement pitfalls" section. Mark anything not backed by a recorded number as
"(unverified)". When you add to an existing campaign, append a section with your agent or author name
instead of editing other authors' entries.
