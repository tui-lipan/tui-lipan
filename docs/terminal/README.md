# Terminal emulation notes

This directory holds engineering notes for the terminal emulation layer (the `Terminal` widget's engines:
Native, Ghostty and Alacritty) and its hosts such as Rozi. It is kept apart from the framework docs because
terminal emulation is planned to move to its own repository and crate.

## Experiment logs

Each performance or correctness campaign appends one log under [`experiments/`](experiments/). A log
records everything that was tried, including rejected ideas, so later work does not repeat them.

| Log | Scope |
|---|---|
| [vt0](experiments/vt0.md) | Alacritty and Ghostty adapters, compact scrollback, lifecycle bench, the decision to own the emulator |
| [vt1–vt3](experiments/vt1-vt3.md) | Native prototype, grapheme clustering, bulk ingest, reflow, replay fixes, bounds, Native-only builds |
| [vt4–vt7](experiments/vt4-vt7.md) | Qualification rounds: wide-glyph history, Unicode batching, burst attribution, PTY batching |
| [vt8–vt10](experiments/vt8-vt10.md) | Clustered rows, glyph dictionaries, styled replay templates, packed graphemes, capture memory |
| [vt11](experiments/vt11.md) | Native ingestion (run parser, inline SGR, styled history), binary history snapshots, Rozi reattach, captures |

## Reading the results

“Adopted” means the experiment was implemented in the cited revision. Check the PR for merge status.
For the decision to make Native the default, see the
[release criteria](https://github.com/tui-lipan/tui-lipan/blob/58d2d98580770725e4a0039a8c3fb49afe5687f4/docs/native-terminal-readiness.md).

| Question | Where to start |
|---|---|
| Why build Native when Ghostty already saved memory at idle? | [Active history and full exports](experiments/vt0.md#when-to-prototype-an-engine-codex) |
| Could a real client drop both reference engines? | [Feature combinations in #631 and #633](experiments/vt1-vt3.md#testing-the-downstream-build-codex) |
| Did the emulator cause input stalls? | [Controlled process discovery](experiments/vt4-vt7.md#isolating-host-latency-codex) |
| What exactly did the 36,330 splits test? | [Corpus identity and reproduction](experiments/vt8-vt10.md#reproducing-the-byte-cuts-codex) |
| Which early hypotheses survived source review? | [Bracket scans, Unicode batches and the replay spool](experiments/vt8-vt10.md#follow-up-on-design-notes-codex) |
| When can a reattached user type, and when is history complete? | [First frame, first echo and complete history](experiments/vt11.md#reading-the-reattach-results-codex) |

Compare variants within a run. The early campaigns ran on an Intel Core Ultra 5 338H and vt8–vt11
on a Ryzen 7 9700X. The same revision can have different baselines across those machines. Paths
under `vt*-results/` refer to external archives. PR links and revision IDs identify the work when
those archives are unavailable.

The [framework experiments](../design/framework-experiments.md) cover dependency selection, host
input, image encoding, highlighting and browser presentation.

## Entry format

Group entries by area. One entry per experiment, idea, prototype, variant or measurement method:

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
