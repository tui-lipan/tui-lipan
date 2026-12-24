# Semantic UI diff

`lipan diff` compares two `tui-lipan.semantic/2` semantic snapshot files offline
on any platform, without starting an app or opening a terminal. It reports added
and removed controls alongside changes in focus, values, text, layout,
visibility and action state.

```sh
lipan diff before.json after.json
lipan diff before.json after.json --json
lipan diff before.json after.json --check
```

## Capture two real snapshots

`lipan diff` validates that both files match the
[`tui-lipan.semantic/2`](automation.md#snapshot-formats) schema. Choose whichever
capture path fits your workflow:

### 1. From `lipan debug` (Unix)

Inside [`lipan debug`](debugger.md), use `snapshot NEW.json` before and after
an action or scenario step. Each `snapshot` command writes a new private
`tui-lipan.semantic/2` file.

```sh
out=$(mktemp -d)
printf '%s\n' \
  "snapshot $out/before.json" \
  'act focus:#draft; type:buy milk; click:#add' \
  "snapshot $out/after.json" |
  lipan debug --example todo
lipan diff "$out/before.json" "$out/after.json"
```

### 2. From the live control socket (Unix)

Run the app off-screen in a private directory with `ui-snapshot-json` enabled
and send `snapshot json` over [`TUI_LIPAN_CONTROL`](automation.md#control-protocol).

```sh
out=$(mktemp -d)
cargo build --example todo --features ui-snapshot-json
HOME="$out" TUI_LIPAN_AUTOMATION_HEADLESS=1 TUI_LIPAN_CONTROL="$out/app.sock" \
  target/debug/examples/todo &
pid=$!
python3 - "$out/app.sock" "$out/before.json" "$out/after.json" <<'PY'
import socket, sys, time

sock_path, before_path, after_path = sys.argv[1:4]
for _ in range(100):
    try:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.connect(sock_path)
        break
    except OSError:
        time.sleep(0.05)

f = s.makefile("rwb", buffering=0)
def req(rid, cmd):
    f.write(f"tui-lipan/1 {rid} 5000 {cmd}\n".encode())
    header = f.readline().decode().split()
    payload = f.read(int(header[4]))
    assert header[2] == "ok", (header, payload)
    return payload

open(before_path, "wb").write(req("1", "snapshot json"))
req("2", "act focus:#draft; type:buy milk; click:#add")
open(after_path, "wb").write(req("3", "snapshot json"))
req("4", "quit")
PY
wait "$pid"
lipan diff "$out/before.json" "$out/after.json"
```

### 3. From `AutomationSession` in Rust tests (all platforms)

Configure `CheckpointSink::Json` with `--features ui-snapshot-json` to write
`before.json` and `after.json` directly from a headless Rust session on Linux,
macOS or Windows.

```rust
use std::path::PathBuf;
use tui_lipan::{AutomationOptions, AutomationSession, CheckpointSink};

let dir = PathBuf::from("target/snapshots");
let mut app = AutomationSession::new(
    my_component,
    AutomationOptions::default()
        .viewport(80, 24)
        .checkpoint_sink(CheckpointSink::Json { directory: dir.clone() }),
)?;
app.checkpoint("before")?;
app.run_script("focus:#draft; type:buy milk; click:#add")?;
app.checkpoint("after")?;
// Compare target/snapshots/before.json and target/snapshots/after.json with `lipan diff`.
```

> **Note about `TUI_LIPAN_SNAPSHOT=*.json`:** Setting `TUI_LIPAN_SNAPSHOT` to a
> `.json` path writes a flat `UiSnapshot` (`viewport`, `grid`, `widgets`) rather
> than a `tui-lipan.semantic/2` tree. `lipan diff` rejects `UiSnapshot` files
> and other non-semantic JSON so two unrelated files never appear equal.

## Options and exit status

| Option | Effect |
| --- | --- |
| `--json` | Write one versioned JSON object (`version: 1`) to stdout, including on errors. |
| `--check` | Exit with status `1` if any semantic change (including anonymous layout shifts) is detected. |
| `--` | Stop parsing flags so file paths starting with `-` can be passed positionally. |

| Exit status | Meaning |
| --- | --- |
| `0` | Comparison succeeded (and matched when `--check` is set). |
| `1` | Valid comparison found semantic changes with `--check`. |
| `2` | Invalid arguments, unreadable or oversized file, malformed JSON, or invalid semantic snapshot. |

## Identity and reported changes

- **Unique automation IDs:** Controls with an
  [`automation_id`](automation.md#identity) pair by ID across moves, sibling
  reorders, reparenting into a modal or panel, renames and role changes.
  Duplicate automation IDs within one snapshot are rejected at validation time.
- **Anonymous controls and rows:** Table rows with `table.row_id` pair by row ID
  within the same table. Other anonymous rows and collection items (`row`,
  `list_item`, `tree_item`, `option`, `menu_item`, `tab`, `cell`) pair only by
  exact label under the same parent; differing rows are reported conservatively
  as removed and added rather than aliased. Unnamed controls are never paired
  across unrelated parents.
- **Reported fields:** Viewport resize, additions, removals, `role`, `name`,
  `description`, `live`, `focused`, `enabled`, `read_only`, `invalid`, `busy`,
  `modal`, `selected`, `expanded`, `checked`, `level`, `in_view`, `bounds`,
  `clipped_bounds` (when clipping changes), `actionable`, `actions`,
  `overlay_order`, `value` and `value_sensitivity`, `text` lines, `caret`,
  `selection_anchor`, `range.value` (as `number`) and `table`.
- **Anonymous layout shifts:** If a control without an `automation_id` only
  changes `bounds` without changing `in_view` or clipping state, it is counted
  in `moved` rather than flooding the diff list. Changes on controls with an
  `automation_id`, and any visibility or clipping change, are always listed.
- **Generations:** Differing `generation` numbers alone do not count as a UI
  change.

## JSON output (`version: 1`)

With `--json`, `lipan diff` writes one JSON object to stdout. Ignore unknown
keys for forward compatibility.

```json
{
  "version": 1,
  "ok": true,
  "schema": "tui-lipan.semantic/2",
  "before": "before.json",
  "after": "after.json",
  "changed": true,
  "summary": {
    "total": 2,
    "added": 1,
    "removed": 0,
    "changed": 1,
    "resized": 0,
    "moved": 0,
    "omitted": 0,
    "redacted": 0
  },
  "changes": [
    {
      "change": "changed",
      "id": "draft",
      "role": "text_box",
      "name": "Add a task...",
      "fields": {
        "value": { "before": "buy milk", "after": "" },
        "caret": { "before": { "line": 0, "character": 8 }, "after": { "line": 0, "character": 0 } }
      }
    },
    {
      "change": "added",
      "id": null,
      "role": "button",
      "name": "buy milk",
      "value": null
    }
  ],
  "changes_omitted": 0,
  "moved": 0
}
```

On invalid arguments or invalid input files, `--json` writes:

```json
{
  "version": 1,
  "ok": false,
  "error": "before.json: missing \"schema\": \"tui-lipan.semantic/2\"; pass two real semantic snapshot files"
}
```

## Redaction and safety limits

- Values, text lines, caret/selection positions, numeric ranges and table IDs on
  `sensitive` or `masked` controls—and on any descendant inside a `sensitive`
  container—are redacted as `"(redacted)"` with `"redacted": true`, even if an
  input file contains unredacted text. Descriptions on sensitive controls or
  invalid containers around them are redacted too.
- Snapshot files are capped at 16 MiB, semantic trees at 128 levels and 100,000
  nodes, emitted diffs at 200 changes (excess counted in `changes_omitted` and
  `summary.total`), and string excerpts at 512 characters around the differing
  region.
- Human output replaces control characters other than newlines with U+FFFD so
  untrusted snapshot text cannot emit terminal escape sequences.
