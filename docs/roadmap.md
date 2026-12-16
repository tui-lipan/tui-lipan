# Roadmap to tui-lipan 1.0

Run `cargo run --example on_call` from the repository root. In the
[incident desk](examples.md#on-call-incident-desk), sort the queue by event
count and start editing the owner of an alert. While you type, another event
arrives and the queue changes order.

Your draft should stay with the same incident. A screen reader should tell
you which incident you are editing. If the interface stalls, you should be
able to find the update that caused the delay.

That is the standard we want for tui-lipan 1.0. These priorities can change
as we learn from applications. They carry no release dates. See
[GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases) for
shipped features and migration instructions.

## What 1.0 should mean

- **Predictable APIs.** Builders, `ui!` and `rsx!` express the same behavior.
  Selection, validation, styling and events follow familiar conventions
  across widgets. Existing applications have a documented migration path.
- **Reliable input.** Keyboard navigation, pointer actions and accessibility
  tools agree about which item has focus and which operation it will receive.
- **Consistent output.** A single view works in a terminal, on the web,
  in an embedded host and in a headless test. Rich content has a useful
  cell-based fallback.
- **Measurable performance.** Representative workloads have repeatable
  benchmarks. Developers can see what changed, how much work it caused
  and where time went.

## Now

Start with the cases most likely to cost a user work or show the wrong data.

- **Protect edits and selection.** Exercise filtering, sorting, resizing,
  focus changes and late validation results in the same session. Verify
  that an action always reaches the record the user saw.
- **Close accessibility gaps.** Check chart axis descriptions, date range
  labels, byte selections and terminal session state. Exercise keyboard-only
  workflows, high contrast and reduced motion with assistive technology.
- **Review the public API before stabilization.** Compare builder return
  types, callback payloads, controlled state, localization and theme
  overrides across related controls. Document intentional differences.
- **Make regressions reproducible.** Compare an updated view with a fresh
  mount and check that cells, hit regions and semantic bounds agree.
  Track missing evidence in the [widget coverage inventory](../tests/widget-coverage.md).

## Next

### A development loop for terminal apps

The [CLI playground](quick-start.md#try-the-cli) already pairs live examples
with Rust code. Expand it into a searchable explorer for every built-in widget.
Let developers change properties, preview a theme at several terminal sizes,
export it as TOML and copy a working Rust example.

A proposed `lipan dev` command would bring the explorer and inspector into a
running app. Select a cell to see the owning widget, layout constraints,
focus path and event handlers. Integrate the existing
[theme watcher](styling.md#theme-hot-reload-feature-theme-reload) and
prototype hot reload for code changes with an explicit way for apps to
preserve state. Let a developer save an input sequence in the inspector
and replay it as a regression test.

### Large tables and live streams

Extend [Table](widgets/data.md#table) with a data source that fetches only
the rows and columns the viewport needs. Keep navigation, accessibility and
edits tied to stable IDs as pages arrive out of order. Build rectangular
selection, spreadsheet copy and paste, multi-column sorting, filtering,
grouping, saved column layouts and reusable cell editors on that foundation.

For rolling logs, share unchanged entries between snapshots. For trees,
avoid revisiting unaffected branches. Add work counters and allocation
measurements so a small update stays small as the data set grows.

### Performance diagnostics

DevTools already identifies the [slowest component views](perf.md#view-timings-and-tracing).
Connect those timings to the event that caused each update and show the
time spent on layout and drawing. A developer investigating a slow keystroke
should be able to trace it through to the frame that appeared on screen.
Use [repeatable benchmarks](perf.md) to catch regressions in CI.

## Later

- **Editor workflows.** Explore multiple cursors, rectangular selections,
  folding, incremental highlighting for large files and optional language
  server support for diagnostics and completion.
- **Language bindings.** Extend the [Python and JavaScript/TypeScript bridge](../crates/lipan-bridge/README.md)
  beyond its current widget subset. Generate types and run shared interaction
  tests so the same example behaves consistently in each language.
- **Learning and sharing.** Make examples editable and shareable in a
  browser. Offer starter projects for dashboards, editors and agent interfaces
  with keyboard navigation and tests already in place.

## Exploring

These ideas need concrete use cases and prototypes before we commit to them.

- Should applications that outgrow the [OpenSSH example](hosting.md#openssh-forced-command)
  be able to host reconnectable sessions directly?
- Would React or Solid adapters make the language bridge easier to adopt?
- How should developers discover, evaluate and distribute community widgets?
- Which audio, video and game features belong in optional companion crates?
- Can a debugger replay earlier application states without repeating external
  effects or recording sensitive input?

## Completed milestones

These changes have landed on `main`. Check the release notes for availability
in a published crate.

| Milestone | What you can try |
| --- | --- |
| [Native terminal · #716](https://github.com/tui-lipan/tui-lipan/pull/716) | Run the embedded terminal with the [Native engine](widgets/terminal.md#native-engine) and review the [replay and throughput measurements](terminal/experiments/native-replay-and-throughput.md). |
| [Custom widgets and tools · #712](https://github.com/tui-lipan/tui-lipan/pull/712) | Draw a [custom control](widgets/custom.md), register plugin slots or connect an agent through [restricted MCP tools](automation.md#live-mcp). |
| [Rendering, keyboard access and editing · #713](https://github.com/tui-lipan/tui-lipan/pull/713) | Rearrange a [workspace by keyboard](../examples/keyboard_workspace.rs), navigate diagrams and edit binary data with bounded undo history. |
| [Tables, forms and identity · #714](https://github.com/tui-lipan/tui-lipan/pull/714) | Sort and resize an [editable table](../examples/table_grid.rs), validate a [localized form](../examples/booking_form.rs) or follow a rolling log. |

## How to help

Pick a scenario marked **Open** in the [coverage inventory](../tests/widget-coverage.md).
For example, filter a log while new entries arrive and verify that the
announced entry is the one activated. Add a focused assertion and link the
test from the inventory. An open entry means we need evidence for that case.

For a new feature, [open an issue](https://github.com/tui-lipan/tui-lipan/issues)
with the task you are trying to finish, a small example and the API you would
like to write. For a performance report, include the data size, viewport and
interaction that triggers the slowdown. The [contributing guide](../CONTRIBUTING.md)
explains how to run checks and prepare a pull request.
