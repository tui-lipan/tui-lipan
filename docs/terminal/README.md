# Terminal emulation experiments

These experiments compare the Native, Alacritty and Ghostty engines behind the `Terminal`
widget. Rozi is the client and server we used to test live sessions. Start with a topic
below or [read the five logs in order](#experiment-logs).

For a decision about making Native the default, use the [release criteria](../native-terminal-readiness.md).
“Adopted” in a log means the idea was implemented in the cited revision. Check the linked
pull request for merge status.

## Parsing and ingestion

Why did an editor run slowly when a colorful build log was fast? In the original recordings,
96–98% of Neovim's bytes went through the parser one byte at a time.
[Byte counters](experiments/parser-and-session-transport.md#per-path-byte-counters) exposed
where batching stopped. Compare the fixes for [escapes split across reads](experiments/parser-and-session-transport.md#read-boundary-stash-for-sequences-cut-by-a-read)
and [frequent color changes](experiments/parser-and-session-transport.md#inline-vte-exact-sgr-parser).

## Unicode and grapheme clustering

Start with [how the grid groups characters into visible symbols](experiments/native-engine-foundations.md#grapheme-clustering-and-dec-mode-2027).
For emoji, see how [sharing short sequences](experiments/unicode-and-scrollback.md#shared-measured-short-grapheme-suffixes)
reduced repeated work. For text with combining marks, see [what still runs after a row fails bulk encoding](experiments/unicode-and-scrollback.md#a-rejected-row-ends-one-kind-of-batching).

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
For wide characters, [separating glyph width from styling](experiments/production-qualification.md#wide-glyphs-independent-of-style-runs)
reduced memory for 50,000 distinct rows from 113.70 to 15.13 MiB.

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

For periodic stalls, see the [controlled process discovery experiment](experiments/production-qualification.md#isolating-host-latency-codex).
For bursts of keys, compare the [reader pause experiment](experiments/production-qualification.md#burst-attribution-and-the-pty-reader-pause)
and [adaptive pseudo-terminal (PTY) batching](experiments/production-qualification.md#adaptive-pty-batching-for-split-echoes).
The [Unix PTY benchmark](../perf.md#unix-pty-reads) stops at the reader callback, before the
screen updates.

## Memory management

Measure memory while the pane is active, after it goes idle and
[after the first full export](experiments/external-engines.md#compare-the-same-history-before-and-after-a-reader-touches-it).
If memory grows with each capture, compare the [allocator experiments](experiments/unicode-and-scrollback.md#allocator-policy-for-repeated-captures)
with [streaming Rozi captures](experiments/parser-and-session-transport.md#control-captures-and-memory-growth).
Keep the history fixed to distinguish client allocations from server eviction.

## Correctness and compatibility

The [36,330 byte splits](experiments/unicode-and-scrollback.md#reproducing-the-byte-cuts-codex)
check that Native produces the same result whether it receives a trace whole or in two parts.
Agreement with the other engines is a separate question. See [cross-platform reconnection with images](experiments/production-qualification.md#live-reconnect-with-images-across-platforms),
[Native-only builds](experiments/native-engine-foundations.md#testing-the-downstream-build-codex)
and [independent checks of the integrated build](experiments/parser-and-session-transport.md#independent-qualification).

## Rejected approaches and open opportunities

| Idea | What the evidence says | When to revisit |
|---|---|---|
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

Compare variants within a run. The host changed from an Intel Core Ultra 5 338H to a Ryzen 7
9700X at vt8. Paths under `vt*-results/` refer to external archives. See the
[benchmark guide](../perf.md#terminal-history-and-replay) for commands, workloads and memory metrics.

The [framework experiments](../design/framework-experiments.md) cover dependencies, host input,
image encoding, highlighting and browser presentation. Emulation has its own logs so the
history can move with the engine if it becomes a separate crate.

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
