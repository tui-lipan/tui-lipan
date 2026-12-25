# Check the starter app

Start in the counter created by [the agent guide](agents.md#start-in-the-app).
These examples use a POSIX shell and the starter's synthetic data. For an app
that writes real data, build first and [isolate its runtime environment](../.agents/skills/tui-lipan-visual/SKILL.md#protect-state-and-artifacts)
before capturing anything.

## Inspect without a terminal

In the counter project, capture one frame without changing its code.

```sh
out=$(mktemp -d)
TUI_LIPAN_SNAPSHOT="$out/ui.md" TUI_LIPAN_SNAPSHOT_DIAGNOSTIC=1 cargo run --quiet
cat "$out/ui.md"
```

Look for `Count 0` and `Add one`. For [other formats](testing.md#headless-snapshots-from-the-environment),
use a `.png` or `.json` path and enable `tui-lipan/ui-snapshot-png` or
`tui-lipan/ui-snapshot-json` respectively. Use `TUI_LIPAN_SNAPSHOT_VIEWPORTS=80x24,120x40`
to compare widths. In an app repo use your own Cargo command.
`cargo snap` is a framework checkout alias.

## Check the counter on Unix

Check that `lipan --help` lists `verify`. With `lipan new --agent`, the IDs
and scenario are ready. Skip to [Run the check](#run-the-check).

For a plain starter, check the [automation IDs](automation.md#identity) in
`view`. Older starters may need `.automation_id("count")` on the count text
and `.automation_id("add")` on the button after `.on_click(...)`.
Keep `.key(...)` for reconciliation and focus.

Create `scenarios/` in the app and save this as `scenarios/add.yaml`.

```yaml
version: 1
viewports: [80x24, 120x40]
steps:
  - expect: { id: count, text_contains: "Count 0" }
  - act: 'focus:#add; key:Enter'
  - expect: { id: count, text_contains: "Count 1" }
```

## Run the check

```sh
lipan verify --scenario scenarios/add.yaml --json
```

A passing check exits zero and reports `ok: true` for both viewports.
For async results, use [wait conditions](automation.md#wait-conditions).

## Read a failed check

In `scenarios/add.yaml`, change the expected result to `Count 2` and run the
check again. It exits with 1. Each entry in `runs` with `ok: false` has a
[`failure`](automation.md#read-a-failure) that names the `viewport`, the first
failed `step` and the control it checked.

Run the command in `failure.reproduce.command` from the same directory. It
replays the steps at that size, stops at the same one and shows what `count`
says instead. Restore `Count 1` and wait for the check to pass.

## Step through the scenario

On Unix, use the [debugger](debugger.md) to check which control has focus
after pressing Enter. Pipe commands to get one JSON object per line.

```sh
printf '%s\n' 'step 2' 'inspect' 'inspect #count' 'continue' 'history' |
  lipan debug --scenario scenarios/add.yaml --json
```

Look for focus on `add` and `Count 1` on `count`. When a step fails, inspect
the tree and history before restarting. Omit the pipe and `--json` to try
commands interactively.

## Compare before and after

Save the UI before and after an action and list what the action changed.

```sh
out=$(mktemp -d)
printf '%s\n' "snapshot $out/before.json" 'act focus:#add; key:Enter' "snapshot $out/after.json" |
  lipan debug --json
lipan diff "$out/before.json" "$out/after.json" --json
```

The last line is the [comparison](semantic-diff.md). Look for `count` going
from `Count 0` to `Count 1` and focus moving to `add`. Any other change is a
side effect to explain.

## Sweep the widths

```sh
lipan diagnose --sweep 40..120:10x24 --json
```

Expect `ok: true` and an empty `summary.failing_viewports`. Otherwise read the
[findings](diagnose.md#read-a-report) for the first width that fails.

## Check appearance

If `lipan verify --help` lists `--update-baselines` and
the app supports `snapshot png-bitmap`, append `- screenshot: after-add` to
the steps and run the check again. A missing baseline fails the check.
Inspect the reported actual image and any diff. Accept intentional
changes with `lipan verify --scenario scenarios/add.yaml --update-baselines`.
Run again without that flag. Keep baseline updates out of CI.

## Recheck on save

If the dependency supports `dev-reload` and `lipan dev --help` lists
`--verify`, run `lipan dev --verify scenarios/ --json` from this project.
Wait for a passing report. In `scenarios/add.yaml`, change the expected result to
`Count 2` and save. Look for `verify_finished` with `ok: false`. Restore
`Count 1` and wait for a passing report. A scenario edit reuses the accepted
build. Stop the watcher with Ctrl+C.

Use [the workflow guide](agents.md#choose-how-to-iterate) to switch to
interactive development or a single CI check.
