# In-process view reload

The [prototype](../../examples/in_process_hot_reload/main.rs) reads layout,
theme, labels and control order from a JSON file. Saving that file changes a
running Rust component. The component keeps its draft, text selection, selected
task and keyboard focus in memory.

Use [`lipan dev`](../quick-start.md#reload-a-running-app) for edits to Rust
logic, types, callbacks or the set of available widgets. It compiles those
changes and restores compatible state in a new process. This experiment
explores how quickly a predefined set of view properties can change while
the original process stays alive.

## Try it

Run from the framework checkout. Make a private copy of the
[starter file](../../examples/assets/in_process_hot_reload.json) so the
experiment leaves your checkout clean.

```sh
out=$(mktemp -d)
cp examples/assets/in_process_hot_reload.json "$out/view.json"
echo "$out/view.json"
cargo run --example in_process_hot_reload --features file-tree-watch -- --spec "$out/view.json"
```

1. Focus the draft, type a few characters and select some text.
2. In your editor, set `layout.swap_panels` to `true` and change
   `theme.preset` to `dracula`. Save. Check the process ID, the highlighted
   task and your selection. Type again to check that focus stayed in the draft.
3. Try an invalid color such as `#éa`. The app shows an error and keeps the
   last valid view interactive. Fix the color to clear the error.
4. Press Esc to quit. Omit `--features file-tree-watch` to try polling.
   Without `--spec` the example watches the starter file in the checkout.

![The live task queue with a draft, selection, process ID and reload timings](/in-process-hot-reload.png)

## What changes during a save

- A [watcher](../../examples/in_process_hot_reload/watcher.rs) monitors the
  parent directory so it sees editors replace the entire file. It checks the
  content immediately after subscribing to catch edits during startup.
  The notification backend waits for a 15 ms quiet period by default.
  The fallback polls at an interval of at least 15 ms.
- The [parser](../../examples/in_process_hot_reload/spec.rs) checks the schema
  version, fields, control order, colors and numeric bounds. The watcher
  retries missing, empty or incomplete files for 150 ms to tolerate partial
  writes. It sends a validated view or a diagnostic through `CommandLink`.
  The watcher reports an unchanged failure once. Restoring the previous
  valid file clears the error even if its contents match the last good view.
- The [component](../../examples/in_process_hot_reload/app.rs) applies the new
  view on the UI thread. Stable widget keys preserve focus. The selected
  `ItemId` and the draft's `TextInput` stay in component state. The
  [behavior tests](../../tests/suites/widget_behavior/in_process_hot_reload.rs)
  cover structural edits, invalid saves, recovery and startup races.

## Measure save to paint

```sh
cargo run --example in_process_hot_reload --features file-tree-watch -- --measure 30 --debounce-ms 0
cargo run --example in_process_hot_reload --features file-tree-watch -- --measure 30 --debounce-ms 15
```

The benchmark uses a private temporary file and an offscreen `TestBackend`.
It starts timing immediately before the atomic write and stops after
`capture_frame()` paints the cell buffer. It checks the new title and preserved
state on each iteration. Terminal output and emulator presentation are outside
this measurement.

A Linux x86-64 run used 30 saves at 120×30 with filesystem notifications
and an unoptimized dev build with debug information disabled.

| Quiet period | Median | p95 |
| --- | ---: | ---: |
| 0 ms | 1.71 ms | 1.81 ms |
| 15 ms | 16.81 ms | 17.12 ms |

The quiet period accounted for most of the delay in this example. The
in-memory path through parsing, dispatch, layout and paint took about 1.4 ms
at the median. Compare these numbers only with runs that measure the same
stages. The [native reload benchmark](../perf.md) also includes compilation,
process handoff and terminal output.

## Recommendation

Keep the general development workflow on `lipan dev`. A small, typed view
description is useful for tuning an existing screen when the cost of
maintaining a schema is justified. This example keeps all executable code in
one binary. It adds no runtime API or dynamic loader. Swapping compiled Rust
would require separate solutions for callbacks into unloaded code, live type
identity and state migration.
