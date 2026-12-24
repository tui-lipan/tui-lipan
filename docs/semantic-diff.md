# Semantic UI diffs

Use `lipan diff` to see which controls changed after an action or a code edit.
It compares two saved [semantic trees](automation.md#snapshot-formats)
offline on any platform. Only input files in `tui-lipan.semantic/2` work here.
The flat grid from `TUI_LIPAN_SNAPSHOT` and the debugger's JSON replies use
different formats.

## Capture a change

From the framework checkout on Unix, add a task to Todo and see what changed.

```sh
cargo build -p lipan-cli
out=$(mktemp -d)
printf '%s\n' \
  "snapshot $out/before.json" \
  'act focus:#draft; type:buy milk; click:#add' \
  "snapshot $out/after.json" |
  target/debug/lipan debug --example todo
target/debug/lipan diff "$out/before.json" "$out/after.json"
```

In an interactive [debugger](debugger.md), run `snapshot NEW.json` before
and after a step. Each file is private and the command refuses to overwrite
an existing path. For a live control socket use [`snapshot json`](automation.md#control-protocol).
In a Rust test use `CheckpointSink::Json` with `ui-snapshot-json` enabled.

## Compare in CI

```sh
lipan diff before.json after.json --json --check
```

Read `ok` and any `error` first. In a valid version 1 comparison, `changed` tells
you whether the UI differs. Read `summary` for counts and `changes` for the
first 200 entries. `changes_omitted` counts the rest. `moved` counts anonymous
controls whose bounds alone changed. These shifts still count for `--check`.

| Exit | Meaning |
| --- | --- |
| 0 | Comparison succeeded. With `--check`, the snapshots matched. |
| 1 | `--check` found changes. |
| 2 | Invalid arguments, unreadable file or invalid snapshot. |

## How controls match

An [automation ID](automation.md#identity) follows a control across moves,
renames and changes of parent or role. Duplicate IDs in a snapshot are rejected.
Within a table, a stable row ID can pair rows across a reorder. Without IDs,
matching depends on the parent, role and labels. A renamed list item may appear
as a removal and an addition.

Look for changes to focus, text, values, actions, selection, clipping and
geometry. A different generation number alone has no effect. Use [screenshot
checks](automation.md#compare-screenshots) for purely visual changes like color.

## Sharing results

Keep the original files private. Public text, names, IDs and paths can contain
user data. The comparison hides sensitive and masked values and associated
text, marking redacted changes with `redacted: true`. Each input is limited to
16 MiB and 100,000 nodes. Long text excerpts are shortened.
