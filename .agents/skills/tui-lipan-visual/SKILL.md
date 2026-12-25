---
name: tui-lipan-visual
description: >-
  Design, inspect and drive tui-lipan interfaces. Use when sketching a screen,
  reviewing chrome, spacing, focus, contrast or viewport behavior, diagnosing a
  blank capture, checking screenshots on save, recording a demo or exploring a
  running app through the control channel.
---

# See and drive a tui-lipan UI

| Goal | Start with |
| --- | --- |
| Inspect a running example or reproduce a known sequence | Environment snapshot below |
| Design a screen before wiring state | A kept `Sketch` |
| Find where a screen breaks on Unix | [Run diagnostics across widths](../../../docs/diagnose.md) |
| Check behavior or prevent visual drift | `TestBackend` assertions or a PNG baseline |
| Compare two interaction states | [Semantic diff](../../../docs/semantic-diff.md) of two debugger snapshots |
| Demonstrate a flow | A recording |
| Reproduce input or check UI state at several sizes | [Record and verify scenarios](../../../docs/automation.md#verify-and-replay-scenarios) |
| Recheck scenarios as you edit | [Verify on save](../../../docs/automation.md#verify-on-save) |
| Step through input or inspect a failing scenario on Unix | [Interactive debugger](../../../docs/debugger.md) |
| Choose each action in an existing session | A persistent control session |

Use an existing entry point or keep the sketch or test. Avoid throwaway capture
harnesses. See the [snapshot API](references/snapshot-api.md) for flags, scripts,
export methods, baseline options and the control protocol.

## Protect state and artifacts

Headless runs still execute application code. For an app that writes user data,
build first, then run its binary with private config, cache, state and runtime
directories in the child environment. Check where the app stores its data.
PNG files and recordings can contain visible secrets even when semantic fields
are redacted. Keep captures private and review before sharing.

## Capture an existing app

In the framework checkout, `cargo snap` enables both PNG and JSON. For downstream
apps run their usual binary with the corresponding tui-lipan features enabled.

```bash
out=$(mktemp -d)
TUI_LIPAN_SNAPSHOT="$out/todo.png" TUI_LIPAN_SNAPSHOT_SETTLE_MS=200 \
  TUI_LIPAN_SNAPSHOT_VIEWPORTS=80x24,120x30,160x40 cargo snap todo
```

Open the printed PNG paths. Inspect focus, selection, clipping, spacing, panel
proportions and overlays at narrow, realistic and roomy sizes. Exercise empty,
typical, long, mixed-width Unicode, loading and error states where applicable.

For a missing widget or unexpected interaction, capture diagnostic Markdown
with the same viewport and state. For example, exercise the Todo input and button.

```bash
out=$(mktemp -d)
TUI_LIPAN_SNAPSHOT="$out/tree.md" TUI_LIPAN_SNAPSHOT_DIAGNOSTIC=1 \
  TUI_LIPAN_SNAPSHOT_SETTLE_MS=200 \
  TUI_LIPAN_SNAPSHOT_SCRIPT="focus:#draft; type:buy milk; click:#add; wait:200" \
  cargo snap todo
```

Read `focus_key` before sending Tab. Target `.automation_id("draft")` with
`#draft`. Reconciliation keys are separate. Coordinates can silently miss after
resize. For an unkeyed child, check its own hovered flag.

| Diagnostic result | Next step |
| --- | --- |
| Widget absent | Check state, conditional rendering and startup messages |
| Zero area or bad rect | Check lengths, flexible siblings, padding and clipping, then use `tui-lipan-layout-debug` |
| Correct rect but empty | Check content arrival, opacity and reveal timers |
| Wrong format or encoding error | Check the binary's `ui-snapshot-png` or `ui-snapshot-json` feature |

For timers and animation use `wait:` or `TUI_LIPAN_SNAPSHOT_ADVANCE_MS`.
For a subprocess, thread or socket use `TUI_LIPAN_SNAPSHOT_SETTLE_MS` before
the script or `sleep:` between actions. Extra frames alone cannot guarantee either.
Use the runner capture for specific spinner, blink or image phases. The test
backend and sketches advance a smaller set of animations.

## Sketch and verify

- Follow `examples/sketches/login.rs`. Register the module and its `SKETCHES` row
  in `examples/sketches/main.rs`. Run `cargo snap sketches -- login` with the
  chosen name. Inspect both fixed and fit-to-content passes for flex drift.
- Promote a stateful screen with `tui-lipan-app-builder`. Keep the sketch calling
  `Sketch::component` so it continues to exercise the shipped view.
- For behavior, assert focus, selection, actions or geometry with `TestBackend`.
  For a combined pixel contract, use `.baseline(dir).assert_baseline()` in a
  test with `ui-snapshot-png`. Inspect the diff, fix nondeterminism and commit
  intended baselines. See `tests/visual_baseline.rs` in the framework checkout.

## Verify an interaction

Start with the [counter check](../../../docs/agent-checks.md) for a runnable
example. Assert the visible outcome with `expect` before adding a screenshot.
When supported, use `lipan verify --scenario PATH --json` and inspect the
failed viewport, step and any [failure context](../../../docs/automation.md#read-a-failure).
For a screenshot mismatch open `visual.actual_path` and any `visual.diff_path`.
Only use `--update-baselines` for reviewed changes, then check without it.
In a live watcher, copy needed artifacts before the next report or exit.

## Record a flow

```bash
out=$(mktemp -d)
TUI_LIPAN_RECORD="$out/demo.cast" TUI_LIPAN_RECORD_KEYS=tab,enter cargo snap todo
```

The asciinema cast uses synthetic time. For a visual review capture a PNG at
the relevant step. See `docs/testing.md` for GIF and MP4 conversion.

## Explore interactively

On Unix, use a short private socket path. The following example starts a
headless session you own. Build the example first so the client can connect promptly.

```bash
out=$(mktemp -d)
sock="$out/todo.sock"
TUI_LIPAN_AUTOMATION_HEADLESS=1 TUI_LIPAN_CONTROL="$sock" cargo snap todo &
pid=$!
python3 examples/control/client.py "$sock" hello keys
python3 examples/control/client.py "$sock" "act focus:#draft; type:milk; click:#add" keys
python3 examples/control/client.py "$sock" quit
wait "$pid"
```

Inspect `keys` after actions to discover newly rendered targets. Use `wait-for:`
for observable conditions. See `docs/automation.md` for selectors and checkpoints.
In an operator's session explain actions first, clear highlights, close dialogs
you opened and get authorization before quitting their app.

For a native development session with `lipan dev`, follow
[Inspect a development reload](../../../docs/automation.md#inspect-a-development-reload).
Use `--events-jsonl` with a new private file. Wait for the matching `ready` or
`recovered` event before reconnecting and rediscovering available actions.
A recovered process is running the last working build.
