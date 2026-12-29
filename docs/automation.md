# Automation

tui-lipan automation drives the same mounted session as terminal, test, recording,
capture, and web frontends. A transport parses requests into typed operations. It
does not inspect or mutate the realized node tree itself.

## Verify and replay scenarios

Run a keyboard flow at two terminal sizes from the framework checkout.

```sh
cargo build -p lipan-cli
target/debug/lipan verify --example todo --scenario crates/lipan-cli/scenarios/todo.yaml
```

[The Todo scenario](../crates/lipan-cli/scenarios/todo.yaml) checks the width of
the draft field, types a task, tabs to Add, presses Enter and checks the
cleared draft. Try raising `min_width` to 40. At 80×24 the field has 24 cells.
The CLI [explains the failing step](#read-a-failure) and still runs the
120×40 case.

To reproduce a problem in your own app, start in its Cargo project. Use
synthetic data, quit normally and review the [recorded input](testing.md#record-native-input)
before sharing it. Recording runs the app with your **normal** home and working
directory. Use a disposable account or project if it can change real data.

```sh
lipan record --output repro.json
lipan replay --scenario repro.json
lipan verify --scenario repro.json --json
lipan verify --scenario repro.json --accessibility
```

Pass `--accessibility` to `lipan verify` or `lipan replay` to run the opt-in
[accessibility audit](#accessibility-auditing) after each viewport's steps pass.
Accessibility errors fail that viewport and attach `accessibility_issues` to
the `--json` run entry.

Replay and verify use the same headless runner on Unix. A recording alone
checks that the actions execute. Add an `expect` step to check the outcome.
For example, after typing in a search field, assert that the field has focus
and the results contain the new item.

```yaml
version: 1
viewports: [80x24, 120x40]
steps:
  - name: Search for milk
    act: 'focus:#search; type:milk'
  - expect: { id: search, focused: true, value: milk, min_width: 18 }
  - act: 'wait-for:text=Milk,#results,1000'
  - expect: { id: results, visible: true, text_contains: Milk }
```

- Supply one `viewport`, a list of up to 16 `viewports`, or neither for 80×24.
  Each run starts a fresh process. Sizes range from 1×1 to 1024×512.
  [Screenshots](#compare-screenshots) have an additional limit on cell count.
- Write 1–4096 steps in one YAML or JSON file up to 1 MiB.
  A [truncated recording](testing.md#record-native-input) fails before launch.
  YAML aliases are disabled. Each step takes an optional printable `name`
  and exactly one of `act`, `expect` or `screenshot`.
- An `act` contains one line of [actions](testing.md#action-scripts) up to
  60 KiB. Quote scripts containing YAML punctuation.
  Use `wait:MS` to advance framework timers and `wait-for` for background work.
- An `expect` needs one unique automation `id` without the leading `#`.
  By itself it checks existence. Add boolean `focused`, `enabled`, `visible`
  or `unclipped` checks, cell counts `min_width` or `min_height`, an exact
  public `value` or a `text_contains` substring. Geometry checks work on
  semantic bounds. Use minimum dimensions to catch controls that shrink below
  their usable size. Check pixel appearance and text truncation separately.
- All commands accept Cargo build options like `--bin editor` or `--example todo`
  and app arguments after `--`. The CLI enables `tui-lipan/ui-snapshot-json`.
  For a renamed dependency add `--features alias/ui-snapshot-json`.

### Read a failure

A failed run names the control the step pointed at, what surrounds it, what has
focus and a command that reproduces it at that size.

```text
  ✗ The draft fits  ·  step 1
    id "draft" (parent id none) · min_width expected at least 40, actual 24 · 24×3 visible of 24×3
    Target    #draft is text-box #draft 43,2 24x3 focused
              inside group 43,2 35x3 · group 43,2 35x20 · group 41,0 39x24
              beside button #add 68,3 10x1
    Reproduce echo continue | lipan debug --scenario todo.yaml --viewport 80x24 --example todo
```

Run the command in the same directory. It takes the steps up to the failure in
the [debugger](debugger.md) and exits with status 1. To stay there and look
around, leave out everything up to the `|`. After a crash the command also
prints the app's stderr, which is not redacted.

With `--json`, a failed run has the same facts in `failure`. Keys that do not
apply are absent or `null`. Ignore unknown ones.

| Key | Content |
| --- | --- |
| `version` | 1. It changes when a key goes away or changes its meaning |
| `kind` | `assertion`, `action`, `screenshot`, `startup`, `shutdown`, `exited` when the app ended early or `unresponsive` when it stopped answering |
| `code` | Why the app refused a request, such as `NO_MATCH`, `NOT_IN_VIEW` or `DEADLINE_EXCEEDED` |
| `error`, `viewport` | The message and the starting size |
| `step`, `name`, `operation` | The failed step and whether it is an `act`, `expect` or `screenshot` |
| `expect`, `visual` | The assertion, or the [screenshot result](#compare-screenshots) |
| `targets` | Up to four selectors of the step with `action`, `matches` and `nodes` |
| `focused`, `screen` | The focused control and the size at the time of the failure |
| `duplicate_ids` | Conflicting IDs when known after `DUPLICATE_AUTOMATION_ID` |
| `reproduce` | `command` and what it has `omitted` |

- A node has its `automation_id`, `role`, `bounds` and states, and
  `clipped_bounds` when something cuts it off. A single match adds its nearest
  `parents` and `neighbors`. A target that is missing lists similar `ids`.
  Keys ending in `_omitted` count what the limits left out.
- An `act` with several actions does not tell which one failed. The likely
  targets come first. The snapshot shows the app after the failure, so a control
  that appeared late can have a match.
- Add `--features tui-lipan/devtools` for `devtools`, with what covers or clips
  a target and, if the framework reports it, the `source` that built it.
- Names, values, typed or compared text, app arguments and Cargo options other
  than the choice of package, target, profile and features are left out.
  Automation IDs, step names and paths are not, so keep secrets out of those.
  `omitted` says what to add to the command.
- The debugger looks at the app between steps. If a failure does not show up
  there, check for timing differences. Try a `wait-for` before the step.

### Compare screenshots

Add a `screenshot` step where a color, border, cursor or clipped label matters.
The [Todo visual scenario](../crates/lipan-cli/scenarios/todo-visual.yaml) checks
the draft value before comparing the rendered screen at each size. Todo loads its
first tasks in the background, so the scenario waits for them. Without the wait,
a slow machine takes a different picture.

```yaml
version: 1
viewports: [80x24, 120x40]
steps:
  - act: 'wait-for:exists,text~2 todos,4000'
  - act: 'focus:#draft; type:buy milk'
  - expect: { id: draft, focused: true, value: 'buy milk' }
  - screenshot: draft
```

From the framework checkout, create the initial baselines with synthetic data,
review the PNGs and run the check again without the update flag.

```sh
case_file=crates/lipan-cli/scenarios/todo-visual.yaml
target/debug/lipan verify --example todo --scenario "$case_file" --update-baselines
target/debug/lipan verify --example todo --scenario "$case_file" --json
```

Commit `draft-80x24.png` and `draft-120x40.png` in `todo-visual.yaml.baselines/`
beside the scenario. To keep them elsewhere, pass `--baseline-dir DIR` to both
commands. Use a dedicated directory for each scenario. The filename combines
the screenshot ID and **starting** viewport even after a resize. Use unique
viewports and unique IDs of 1–64 lowercase ASCII letters, digits, hyphens or
underscores. The CLI enables `ui-snapshot-png` on the app and requests
`snapshot png-bitmap` for consistent glyphs across machines. The app needs
a framework version that supports this request.

At capture time, `snapshot png-bitmap` checks the current viewport, including
any earlier `resize` actions. Width times height must fit within 65,536 cells
(e.g. 256×256) to keep each uncompressed RGB image within 96 MiB. Larger
captures fail before rendering with `BITMAP_TOO_LARGE`. PNG replies and
baseline files are also limited to 16 MiB each.

Verify and replay fail on a missing baseline, a size change or any changed
RGB pixel. Open the reported actual PNG and, for same-size changes, the diff
PNG. Magenta marks changed pixels against a dimmed image. These files remain
in a private temporary directory for inspection. Remove them after review.
**Pixels can reveal secrets even when semantic snapshots redact them.**

Only `--update-baselines` accepts changes. The CLI ignores
`TUI_LIPAN_UPDATE_BASELINES`. It stages new or changed PNGs until every
viewport passes and exits cleanly, then saves them atomically per file.
A write failure can leave earlier files updated. Check the command's exit
status before committing. Keep this flag out of CI.

With `--json`, screenshot steps add a `visual` object with `id`, `baseline_path`
and `status`. Read `actual_path` for `missing`, `changed` or `size_changed`.
A `changed` result includes `diff_path`, `changed_pixels`, `total_pixels` and
`ratio` (0–1). A `size_changed` result gives `baseline_size` and `actual_size`
as pixel pairs in width, height order. Successful checks report `match`,
`created` or `updated`. A failed run can include `staged` captures that were
never published. For `error` read the step error.

### Running in CI

Use `--json` on verify or replay to get one object on stdout. Build progress
goes to stderr. Read `version` (1), `ok` and `runs`. Each run reports `viewport`,
`ok`, `elapsed_ms`, `error`, `steps` and, if it failed, a [`failure`](#read-a-failure).
Steps report a one-based `step`, `name`, `ok` and `error`. A failure stops that
viewport and sets a nonzero exit status.
A setup error before any runs has a top-level `error`. Keep names and IDs free
of secrets. Diagnostics can include them.

Use trusted apps and scenarios only. The runner starts each app in a private
temporary working directory with fresh HOME, XDG directories and a private
control socket. Use absolute paths to disposable fixtures. The app can still
reach the network and files outside that directory. The CLI refuses restricted
[MCP sessions](#live-mcp) and never attaches to an existing app. Startup has
a ten-second timeout. Each control request has a five-second deadline.

To check the whole flow locally on Linux, run
`./scripts/check-cli scenarios` in the framework checkout.


## Verify on save

Run one scenario on every successful build of a trusted Unix app. From the
framework checkout, try the two-viewport Todo scenario.

```sh
lipan dev --example todo --verify crates/lipan-cli/scenarios/todo.yaml
```

The interactive app owns the terminal. Each check starts a separate headless
process per viewport with fresh state. Typing in the real app and restoring
its draft during reload do not change the test inputs. A failure shows a
notification and the build log [explains it](#read-a-failure). Edit the scenario to
correct an assertion without restarting the app. Add `--events-jsonl FILE`
to follow [reload events](#inspect-a-development-reload), including state
restoration and verification, from a second pane.

For an agent, use `--json` to skip the interactive app and stream one JSON
object per line on stdout. There is no live draft to restore in this mode.
To watch a directory, put scenarios together at the top level.

```sh
lipan dev --verify scenarios/ --json
```

- The watcher checks regular `.json`, `.yaml` and `.yml` files in filename
  order, skipping hidden files and subdirectories. An empty directory fails
  verification. A malformed scenario reports an error alongside the others.
- Scenario and baseline edits rerun the suite against the accepted build.
  Adding the first screenshot can trigger a build to enable `ui-snapshot-png`.
  [Compare screenshots](#compare-screenshots) explains how to approve a
  baseline separately. Live checks never update baselines. Copy any needed
  images before the next report or the end of the session.
- A build failure keeps the watch open. In headless mode, read the short
  diagnostic in `build_failed.error`. Build results include `duration_ms`.
  An unsuccessful replacement or a fallback to the old interactive app
  cannot produce a passing verification of the failed edit.
- After `verify_started`, wait for `verify_finished`. Read `ok`, `duration_ms`
  and `scenarios`. Each scenario includes `path`, `ok`, `runs` in the
  [verification report format](#running-in-ci), and `error` on setup failure.
  A newer save can yield `verify_superseded` instead. Discard that run and
  follow the next one. Scenario edits can produce several runs for one build
  attempt.
- Stop with Ctrl+C in headless mode or quit the interactive app normally.
  For a single pass with an exit status, use `lipan verify`.

Keep the stream private. Test names, paths, IDs and diagnostics can identify
project data. Use disposable fixtures even in headless mode. The code runs
with the permissions of your account.

Run `./scripts/check-cli live-verify` on Linux in the framework checkout to
exercise compile recovery, overlapping edits and interactive state preservation.


## Inspect a development reload

To work alongside a human in a fullscreen native TUI on Unix, launch your own app
with a private control socket and a separate build log. Use a disposable
project and isolate the child app's data first. Startup code runs again
on each successful reload.

```sh
out=$(mktemp -d)
TUI_LIPAN_CONTROL="$out/app.sock" lipan dev --events-jsonl "$out/events.jsonl" 2>"$out/build.log"
```

Choose a **new file** for each session. The CLI refuses to overwrite an existing
file. The interactive event file includes local file paths,
so keep it private. Checkpoints, typed text, arguments, compiler diagnostics and
raw component keys stay out of this stream.

Read complete newline-delimited JSON objects in order. Each has an `event`,
an integer `attempt` starting at 1 for the initial build, monotonic `elapsed_ms`
since the session began, and a `pid` for the current app or `null`. Each new
build increments the attempt number. A retry of the previous executable
belongs to the failed attempt.

| Event | What a client can do |
| --- | --- |
| `build_started` | Match your edit against `paths`, an array of absolute changed paths, empty on the initial build. |
| `superseded` | Follow the next attempt. This build cannot replace the app. |
| `build_failed` | Read the separate log. A non-null PID identifies the app still serving input. |
| `build_succeeded` | Wait for the process handoff before inspecting the new UI. |
| `checkpoint_requested`, `checkpoint_saved` | The old app is saving state or has exited with a completed checkpoint. |
| `checkpoint_failed` | The old app remains active. Check its notification. |
| `starting` | The process has spawned. Its listener may still be starting. |
| `startup_failed` | Wait for recovery or session termination. |
| `ready`, `recovered` | Inspect the new process. A recovered process runs the previous working build. |
| `app_failed`, `stopped` | The running app exited with an error or the session ended. |

For a matching `ready` or `recovered`, the native app has drawn its first frame
and started its configured control listener. Check the optional
[`restore` summary](components.md#development-reload), reconnect to the socket
and send `hello` again. Follow [live MCP](#live-mcp) on restricted endpoints.
Resolve targets by automation ID. Process-local IDs, pending requests and
generation numbers do not survive replacement.

Ignore unknown fields and events. A temporary end of file while the CLI is
running means to wait for another complete line. Bound the wait and monitor
the CLI process too. If the stream stops without a terminal event, check
the process and stderr before retrying. A write failure disables event
output and the CLI warns on exit. The app can continue running.

## Runtime boundary

`RuntimeCore<C>` owns the component instance, component state, scoped message
queue, commands, nested components, and reconciliation data.

`SessionEngine<C>` owns lifecycle, viewport, semantic projection, duplicate-ID
validation, and committed generations around that core. The operation executor
in the same module owns selector resolution, semantic-action validation, input
ordering, clock policy, and fixed-point draining.

`AppRunner`, `TestBackend`, and `AutomationSession` implement the executor's
host interface. They retain their renderer and platform-specific interaction
state. Terminal setup, raw mode, native input readers, PTY presentation caches,
and inline transcript presentation stay outside the engine.

## Large tables

`AutomationSession::new` keeps the standard table projection, including
offscreen rows after the visible window. Use
`AutomationSession::with_windowed_tables(app, component, props, options)`
for visible and active items only. Scroll the table with
`AutomationStep::scroll` and discover newly visible rows in the next snapshot.
An offscreen selected row or cursor cell can remain discoverable with
`in_view == false`.

Tables with [rows on demand](widgets/data.md#rows-on-demand) always use this
window. A row that is still loading has `busy == true`, no actions and the
cells of its placeholder.

In either projection, `SemanticNode::table` exposes logical row and column
counts, zero-based indices, application IDs when supplied and the sort
direction on a sorted header. Application IDs are scoped to this table and are
separate from automation IDs.

### Items that move

A `SemanticNodeId` belongs to an item, not to its place. When filtering, sorting
or inserting moves a row or tab, it keeps its ID, and another item in the same place
has another ID. A screen reader can then tell that the selected item changed, and
an action for an item that is gone does nothing.

Set `id` on `ListItem`, `TreeNode`, `TableRow`, `Tab`, `DraggableTab` or `Choice` for this.
SearchPalette, CommandPalette, ComboBox filtering, FileTree, LogView, DatePicker and
context menus identify their items themselves. Items without an ID go by their position,
and tree nodes by their path. So do items that share an ID, so keep IDs unique. A new
label never makes a row another item.

`Radio` and `DatePicker` keep one `focus_key` for the active option or day. Its semantic ID
is that of the option or day, so the focused ID changes when an arrow key selects another.

Semantic IDs reveal nothing about an item, not even its application ID. They differ in each
process, so do not store them. Use automation IDs in scripts.

## Identity

`AutomationId` and `Key` have different jobs.

```rust
Button::new("Save").automation_id("save")
```

An automation ID:

- is optional, but is the only refactor-stable automation identity;
- must be unique across the complete realized semantic tree, including overlays;
- is supplied by the app author and is never random;
- remains stable across renders and independent runs when the app supplies the
  same value.

Duplicate automation IDs fail the commit in every build. `Key` remains a
sibling-scoped reconciliation identity and a focus-restoration mechanism. It is
not an automation ID.

The script spelling `#save` refers to `AutomationId("save")`. Scripts that used
`#name` for a reconciliation key must add `.automation_id("name")`. This is a
breaking change.

## Semantic tree

Diagram widgets expose the Image role and a text value with named relationships.
On focusable diagrams the value follows the cursor, and the description retains
the full relationship summary. Sequence messages include the sender, recipient and
full label. Focused diagrams default to polite live updates. Explicit semantic
names, roles and live settings take precedence. `.sensitive_value(true)` redacts
the value and suppresses the generated description. To navigate, focus the
diagram's automation ID, then send [diagram keys](widgets/diagrams.md#keyboard-navigation).

Charts, sparklines and heatmaps are images whose value is a short text summary,
built only when a snapshot is taken. A chart lists its axes, visible window,
thresholds and each series' latest value, range and missing samples. It spells
out eight series and counts the rest. A sparkline reports the samples it was
given and a heatmap locates its extremes. Set `semantic_name` to say what the
data is. A QR code is an image named “QR code”. Its payload stays out of the
tree because it can be a credential, so name it if the user should hear it.

A `TextArea` exposes its full source, including [folded lines](text-editing.md#folding-and-multiple-cursors).
Each logical line's `bounds` covers its visible rows. Hidden and offscreen lines
have no bounds. Caret and selection positions follow the primary cursor.

Diff panes are named “Original” and “Modified”, or “Changes” when unified, and
described by the source lines they add and remove. Each `SemanticText` line also
carries the gutter text painted beside it as `marker`, such as `12 +`.

A focusable splitter exposes a separator with increment and decrement actions.
Its focused value announces the active handle and adjacent pane sizes. During
keyboard pickup the source reports “Picked up” and the selected target reports
“Insert before” or “Insert after” as a polite live update. Each takes the first
name in its content for the duration of the drag and skips sensitive content. Set
`semantic_name` to choose another. Drag payloads stay private. Actionable toast alerts expose Click for
the lifetime of the action.

Sliders, progress bars, number inputs and linked scrollbars report a
`SemanticRange`. Its `value` is `None` while the control is empty, and `min` or `max` is `None` without that limit.
A [number input](widgets/input.md#numberinput) is a `SpinButton`, `@spin-button` in
scripts. Its `value` and `text` follow the draft, while `range.value` is the committed
number. `Increment` and `Decrement` act like Up and Down: they stop at a limit and
replace a draft that is not a number. They are offered while the control can be
focused and edited. A sensitive or masked control has no range, and a masked
number input stays a `TextBox`.

A [field](widgets/input.md#field) names its control and passes on its error as
`invalid` with a description. Both reach a single control inside a wrapper, such as
a memo, theme provider or component. The `Group` around the label, control and
error then has no name, so a reader says the label once. The group keeps the
label when the control has another name or holds several controls. Date and time
pickers are groups whose value is the current date, range or time. Radio options,
like list rows, keep the option label as the name and its details as the
description.

The visible error is a `Text` node with polite live updates, so a screen reader
says it when it appears or changes and stays silent when it clears. For an `Input`
with an `error` that node is a child of the text box. There is no such text when
the control, anything inside it or anything around it is marked sensitive. The
error of a masked control is announced.

A host gets the same message twice: as the live text and as the description of
the control. `live` does not depend on focus. If the screen reader itself speaks
a changed description of what has focus, the host should drop one of the two.

A [tooltip](widgets/overlays.md#tooltip) describes the control it covers, open or
closed, after any validation error. Rich content contributes its text and image
alt text, up to about 2,000 bytes. Set `semantic_name` on the content to supply
a shorter description. There is none when the content, the control or anything
around it is marked sensitive. A button, link or clickable area that opens a
[popover](widgets/overlays.md#popover) or menu reports `expanded`. Lists, tables
and text fields do not, because the popup is not what they open. Palette rows are named
by their full label, with the details as the description. The selected row of the
`Results` list is the active result while the query keeps focus.

For a [custom leaf](widgets/custom.md) set a semantic name and role explicitly.
The semantic tree includes supplied state and derives focus and click actions
from the enabled control. Mark private values with `sensitive_value(true)`.

Each committed generation has one hierarchical `SemanticTree`. It starts with a
synthetic root. Application content appears first, followed by overlay roots in
their effective stacking order. A realized widget appears exactly once, even
when an overlay portal is reachable from more than one internal traversal.

`Context::announce(message, live)` sets the app's current announcement, for
status that no widget on screen shows. It is the root's last child: a `Status`
node, or an `Alert` when `live` is `Assertive`, named by the message, with that
politeness and no bounds. The next call replaces it, and `SemanticLive::Off`
removes it.

An overlay portal moves its content out of the place the app declared it and
leaves an empty placeholder behind. The role, accessible name, and automation ID
the widget author put on that declaration belong to the content, so the
projection carries them onto the hoisted root and omits the placeholder: a
`Modal` is one `Dialog` node with the dialog's own bounds and actions, not an
invisible `Dialog` beside a `Group` that holds the real thing. A declaration on
the content itself always wins over the one on the portal.

A tab strip exposes a `TabList` with `Tab` children for documents. Tabs in a
`VStack` or `Frame` border are `Tab` nodes in a plain `Group`, so `@tab-list`
finds only the widget. One that does not fit stays listed without `Click`. A draggable
action exposes a `Button` with no selection state. Disabled items carry no
actions even when selected. The strip owns keyboard focus. Accordion headers
report their effective expansion, and a closing body's retained paint is
excluded from the semantic tree. So is a control that is playing its exit
animation. Its automation ID is free for a successor at once. Collection `ItemId` values remain separate
from automation IDs.

An `Image` uses nonblank alt text as its accessible name unless the app sets
`semantic_name` explicitly. The source path or bytes are never used as a name.
A [document preview](widgets/display.md#image-links-and-previews) keeps its
clickable label in the document text.

A `ManagedTerminal` describes a process that is not running: “Starting”, “Exited
with code 3” or “Stopped by an error”.

Each semantic node reports:

- an optional automation ID;
- a stable `SemanticRole`;
- accessible name, a description such as a validation error, and a safe value;
- the numeric range of a slider or progress bar;
- the text lines, caret and selection of an input, document or terminal;
- table size and position;
- focused, enabled, read-only, invalid, busy, modal, selected, expanded and
  checked state, hierarchy level and live politeness when applicable;
- layout bounds and effective bounds after ancestor and viewport clipping;
- `in_view`, which means the clipped bounds have positive area;
- `covered`, which means a click at the centre would go to something else. That is
  a layer drawn over the node, such as a dialog or toast, or an open popover or
  menu that takes the next click elsewhere, often to close. A node is not covered
  if the click lands on the control that opened the popover, because that closes it.
  The popover and what wraps it are such nodes too. If its trigger holds several
  controls, none of them counts as the one that opened it. `covered` is only worked
  out for nodes that are enabled, in view and list an action;
- `actionable`, which means the node is enabled, in view, not covered and lists
  at least one semantic action;
- supported semantic actions and child nodes.

For MultiSelect rows, `checked` reports membership and `selected` identifies
the keyboard cursor. A disabled option has `enabled = false` even if it remains
checked or selected.

`Select` and `ComboBox` are `ComboBox` nodes that report `expanded` and the
committed `value`. Their name is the placeholder, a field label or your
`semantic_name`, never the choice, so `@combo-box=Town` keeps matching after a
pick. The open popup's `List` has the same name unless `list_title` sets one. A
`Select` is a single node that takes focus and clicks. A `ComboBox` has a TextBox
child of the same name with the query, and the selected ListItem in its popup is
the active suggestion.

Internal `NodeId` values are absent from public snapshots and wire protocols.
`exists` means a matching node is present in the semantic tree. It is a query
condition, not a stored visibility flag.

Values carry sensitivity metadata. Masked values and values explicitly marked
sensitive are always redacted in semantic snapshots and the Markdown or JSON
derived from them, including those formats returned over the control protocol.
Marking a container covers the values, ranges and text content of the widgets
inside it, including open overlays, but not their names, such as the words of a
`Text`. The tree keeps error messages and mask characters for screen readers.
[Snapshots](#snapshot-formats) withhold more.

[Native input recordings](testing.md#record-native-input) retain ordinary
keystrokes. Mark private fields or their containers with `.sensitive_value(true)`
before recording, and only use test data.

Pixel artifacts are different: PNGs, recordings, and visual baselines capture
what the user can see. They can contain sensitive text when the rendered widget
does not mask it, so treat those artifacts as sensitive data.

`SemanticRole::HexArea` (script role `hex-area`) exposes the byte count,
current offset and selected byte count when applicable. It keeps the binary
payload out of the semantic value. The control reports read-only when editing
is disabled or neither output callback is set. Use focus and key events to
edit, and configure `on_scroll` to expose scrolling. With `on_cursor_change`,
a semantic click moves the cursor when the centre of the clipped bounds lands
on a hex digit or an ASCII byte. Gutters and spaces between bytes are inactive.

## Accessibility auditing

Call `SemanticTree::audit_accessibility()` (or `audit_accessibility_with(&options)`)
on any committed `SemanticTree` — including `TestBackend::semantics()`,
`TestBackend::audit_accessibility()`, `AutomationSession::snapshot().semantics`,
and `HostedApp::semantics()` — to run opt-in accessibility and semantic
consistency checks.

The returned `AccessibilityAuditReport` orders `AccessibilitySeverity::Error`
findings before `Warning` findings in deterministic tree order. Each
`AccessibilityFinding` carries:

- `code` (`AccessibilityFindingCode`) and `severity` (`AccessibilitySeverity`);
- `node` (`AccessibilityNodeRef`) with stable `SemanticNodeId`, optional
  `AutomationId`, `SemanticRole`, `bounds`, and `clipped_bounds`;
- `related` node references when multiple nodes participate (such as duplicate
  automation IDs, competing focus targets, or an active modal);
- a redaction-safe `message`.

Reports omit node values, text lines, descriptions, numeric ranges, and
accessible names so private application data never enters audit output. Use
`SemanticTree::node(finding.node.id)` when inspecting a reported node in
process.

In the CLI, pass `--accessibility` to `lipan diagnose` or `lipan verify` to run
the same rules over captured `tui-lipan.semantic/2` snapshots. See
[Diagnostic rules](diagnostic-rules.md#accessibility-audit-rules) for the exact
rule codes and exclusions.

## Selectors

Selectors are explicit variants. They do not fall through to another strategy.

```rust
use tui_lipan::{Selector, SemanticRole};

Selector::id("save")
Selector::role(SemanticRole::Button).name("Save")
Selector::text_contains("Connection failed")
Selector::point(42, 17)
```

ID selectors carry the app-author stability guarantee. Role, accessible-name,
and text selectors are intended for discovery and readable tests. Point
selectors are explicitly tied to layout and viewport size.

An action using a selector requires exactly one match. No match returns
`NoMatch` and more than one returns `AmbiguousMatch`. Discovery APIs may
return all matches.

To reproduce a physical gesture, use exact cell targets in action scripts.
For example, `drag:cell:2,3>cell:19,3` dispatches through normal pointer
hit-testing even over empty space. Coordinates must be inside the viewport.
A plain `2,3` still selects a semantic node.

## Operation sequencing

`AutomationStep` is a typed, non-exhaustive operation:

```rust
use tui_lipan::{AutomationStep, Selector};

AutomationStep::click(Selector::id("save"))
AutomationStep::resize(120, 40)
AutomationStep::advance(Duration::from_millis(250))
AutomationStep::wait_for(condition, timeout)
AutomationStep::checkpoint("editor")
```

One UI thread performs every operation. A sequence stops at the first error and
does not roll back successful earlier steps. Composite input preserves terminal
event order. A click sends move, button down, and button up in that order.
A click using a selector targets the centre of the node's clipped bounds. If
something covers that point, the click fails with `NOT_ACTIONABLE` instead of
pressing what is on top or closing a popup. Each operation follows the routing of
its own event, so a covered node can still accept another one. A list under a
`wheel_passthrough` region scrolls, and a control behind an open popover can be
hovered. A drag fails under a `click_through` region that takes drags, although a
click passes through it. No action stands for a right or middle click, so these work
on any enabled node where something in or around it takes them. A right click on a
copyable toast copies it.

While a toast that takes clicks is drawn over a control's centre, a click on the
control fails, because it would go to the toast. The control accepts clicks
again once the toast is gone.

A container, drag handle or document lists `Click` only where a click at its
centre does something: it lands on a control, a scrollbar, a border tab or a
clickable label, runs a callback, moves focus, or reaches an `on_click` around it.
Clicking any other one fails with `NOT_ACTIONABLE`. Earlier versions reported
success although nothing happened.

`focus:` works like Tab. It reaches a control that is scrolled away, covered or
has no area. It fails behind an overlay that captures focus.

A node with no click behavior of its own, such as a `DragSource`, `DropTarget`, `PanView`, or
single-child `Frame`, still supports `Click` when its only child accepts clicks
and pointer hit-testing routes that exact point into the child, because a real
click there reaches the child. Overlays, per-cell hit areas such as
`MouseRegion::hit_test`, ancestors that take the click with
`MouseRegion::capture_click`, and scrollable scrollbars that take the press
are respected: if the centre falls outside the child's
accepted area, the wrapper is not clickable, and automation does not search
for another point. Containers with several children do not inherit `Click`. One with
a role of its own, such as `Toolbar`, lists it only if its centre lies on its first
control. `focus:` on such a group moves to that control.

After each operation, the engine drains ready framework effects, command
messages, component messages, and timers due at the current logical time to a
fixed point. It then commits one coherent generation containing viewport,
semantic tree, interaction state, and rendered frame. Results include the
zero-based step index and resulting generation.

Text scripts compile into these operations. Socket and MCP transports
use versioned wire request and response types. They never serialize Rust public
API types as their protocol.

Text selectors use `#id`, `@role`, `@role=Accessible name`, or
`text~substring`. Persistent scripts also accept `resize:120x40`, `drain`,
`checkpoint:name`, and `wait-for:PREDICATE,SELECTOR,MILLISECONDS`. Every
condition below has a script spelling; the ones carrying a value write it into
the predicate, as `value=ready`, `text=Connected`, `count=3`, or
`selected=false`. `docs/testing.md` has the full table.

## Clocks and idle

Clock mode is fixed when a session starts:

```rust
use tui_lipan::ClockMode;

ClockMode::Realtime
ClockMode::Controlled
```

Each session has its own clock. Realtime sessions follow elapsed wall time.
Controlled sessions move only through `advance`; sleeping or waiting for an
external command never advances logical application time. Framework timestamps,
animation ticks, overlay expiry, and framework timers use the session clock.
Wall-clock operation deadlines remain separate.

Controlled timers are not eligible for the global realtime timer worker. An
explicit advance runs timers that became due in submission order and continues
draining immediate message and timer chains to a bounded fixed point.

`drain_ready()` processes work runnable at the current logical time.
`wait_for_idle(timeout, quiet_window)` waits for bounded realtime quiescence of
tracked session work. `IdleReport` includes queued messages, due and future
timers, dirty state, and tracked commands.

The runtime tracks commands it creates and messages sent through their
`CommandLink`s. It cannot prove that arbitrary application threads holding an
ordinary `Link` will never send again. Idle reports state this boundary instead
of treating an empty queue as proof of permanent idleness.

## Wait conditions

The stable condition set is deliberately small:

- exists or missing;
- in view;
- focused;
- enabled or disabled;
- selected;
- value equals;
- text contains;
- count.

A controlled wait does not advance logical time. It may spend wall time waiting
for an external command while the logical clock remains frozen.

Timeout errors include the requested condition, elapsed wall and logical time,
last match set, activity or idle report, the last semantic snapshot, and an
optional diagnostic checkpoint.

## Checkpoints

A checkpoint commits evidence for a generation. It does not mean "write a PNG".
Session options configure a closed set of sinks:

- semantic JSON;
- Markdown;
- PNG;
- recording marker or frame;
- baseline comparison.

Semantic JSON and Markdown follow the rules [below](#snapshot-formats).
Pixel-based sinks do not perform redaction; they faithfully capture the rendered
frame.

The engine encodes an artifact in memory before writing it. File sinks write a
same-directory temporary file and atomically rename it into place. A checkpoint
with several files is individually atomic per file, not transactionally atomic
as a group.

Requesting a format absent from the current build returns `UnsupportedFormat`
before creating a file. The runtime never writes Markdown under a `.png` or
`.json` name.

`resize` preserves the mounted application and changes its current layout.
Fresh-state viewport matrices require a component or session factory and replay
the scenario independently for each viewport.

### Snapshot formats

Checkpoints and the control channel's `snapshot` command write the semantic tree
in the same two formats. JSON has the schema `tui-lipan.semantic/2`. Every node
has every key, with `null` for what does not apply:

| Key | Content |
|---|---|
| `automation_id`, `role`, `name`, `description` | Text. Roles and other enums are in `snake_case` |
| `value` | `text` and `sensitivity`: `public`, `sensitive` or `masked` |
| `range` | `value`, `min`, `max` and `step`. A number that is not finite is `null` |
| `text` | `line_count`, `first_line`, `lines`, `caret`, `selection_anchor`, `read_only` and `multiline`. A line has `text`, `marker`, `soft_wrapped` and `bounds`, a position has `line` and `character` |
| `table` | `row_count`, `column_count`, `row`, `column`, `row_id`, `column_id` and `sort` |
| `live` | `off`, `polite` or `assertive` |
| `focused`, `enabled`, `read_only`, `invalid`, `busy`, `modal` | Boolean |
| `selected`, `expanded`, `checked`, `level` | `checked` is `true`, `false` or `mixed` as a string |
| `bounds`, `clipped_bounds`, `in_view`, `covered`, `actionable`, `actions`, `overlay_order` | Layout and interaction |
| `truncated` | Which of `name`, `description`, `value` and `text` were cut |
| `children` | Child nodes |

Markdown has one list item per node with the same facts as `key=value`. It skips
states at their default. Text lines follow as `text[12]="…" marker="12 +"`, without
blank ones, unless the value already shows them all. Line, character, row and
column numbers count from zero in both formats.

A name, description or value keeps its first 16 KiB. The text of one node keeps up
to 200 lines and 16 KiB, starting at the first visible line. Room left at the end
goes to the lines above. `first_line` and `line_count` place the lines in the
whole document. The limits apply per node, not to the number of nodes.

A sensitive control, and everything inside a sensitive container, is written
without its value, range, text, description or table IDs. An error that describes
a group with a sensitive control inside is left out too. A masked control keeps
only its description, such as “Wrong password”, because mask characters give away
the length of the secret. `invalid` and the other states stay. Text of documents
and terminals is written unless it is marked, so use `sensitive_value(true)` on a
pane that can show secrets.

New keys can appear without a new schema number, so ignore unknown ones. The number
changes when an existing key goes away or changes its meaning. Version 2 added the
keys above that version 1 lacked, and the limits, which can cut `name` and `value`.

## Lifecycle

Initialization and unmount belong to the session. The root and nested components
unmount exactly once on normal exit, errors, dropped headless sessions, and
transport shutdown. Shutdown rejects late messages and cancels or detaches
tracked pending work without allowing it to mutate the closed session.

## Control protocol

Unix sockets are one transport for the automation request model. The protocol is
versioned and bounded. Negotiation exchanges protocol version and capabilities.
Each request has an ID and deadline; another request can cancel it by ID.
Replies carry structured errors and capture bytes rather than arbitrary
server-side output paths.

Implementations enforce request and response size limits before execution.
Malformed requests, unsupported capabilities, expired deadlines, and
cancellation fail without mutating the session.

TCP is out of scope until tui-lipan has an authentication and threat model. A
Windows named-pipe transport may later carry the same wire request types.

For trusted development, use a private socket to run a persistent off-screen server.

```sh
out=$(mktemp -d)
TUI_LIPAN_AUTOMATION_HEADLESS=1 \
TUI_LIPAN_CONTROL="$out/my-app.sock" \
cargo run --example todo
```

`TUI_LIPAN_AUTOMATION_VIEWPORT=120x40` changes the initial viewport.
`TUI_LIPAN_AUTOMATION_ARTIFACTS=path` changes where `checkpoint:` writes
semantic Markdown. `snapshot markdown` and `snapshot json` return the semantic
tree. Use `snapshot png` for the rendered frame or `snapshot png-bitmap` for
the same frame with the built-in bitmap font.

With the `devtools` and `ui-snapshot-json` features, two commands answer what the
DevTools [Inspect tab](perf.md#inspect-a-widget-and-its-input) shows. They return
JSON and leave the panel closed. `hello` reports them as `inspect` and `trace`.

- `inspect #save` or `inspect 12,4` describes a widget by automation ID, or the
  one that gets a click on a cell: `path`, `bounds`, the `visible` part, who it is
  `clipped_by`, its `overlay` and the `focus` path. `covered_by` names what a
  click in the middle of the widget reaches instead of it.
  `layout` gives the requested size, slot and resolved limits. `owner` names
  the component. When metrics have been recorded, `view_profile` reports its
  recent calls, time spent in `view()` and latest memo miss. Inspecting a
  widget does not start recording.
  For a widget with an app-authored automation ID, an optional `source`
  gives the workspace-relative `file`, one-based `line` and `column` of
  the assignment, plus the owning `component` when known.
  See [interactive inspection](debugger.md).
- `trace click:#save` runs an action script and follows its last input: `target`,
  `handler` and timed `steps`, in microseconds. It waits for the commands that
  input started, delayed ones included, and answers with `"finished":false` when
  the request's time runs out first. Other background work does not hold it up.
  Off-screen layout is timed, painting is not.

Inspection can include names, keys, geometry and workspace-relative source
locations. It omits values and typed input.

## Live MCP

On Unix, the optional `mcp` feature lets an MCP client inspect and operate
a running app through a local stdio process. There is no network listener.
The app decides what the client may see and do. The feature adds no listener
on its own. You need both `App::mcp(policy)` and `TUI_LIPAN_CONTROL`.

### Try the counter

From the framework checkout, build both binaries and start `examples/mcp.rs` in a terminal.

```sh
cargo build --features mcp --bin tui-lipan-mcp --example mcp
out=$(mktemp -d)
printf '%s\n' "$PWD/target/debug/tui-lipan-mcp" "$out/counter.sock"
TUI_LIPAN_CONTROL="$out/counter.sock" target/debug/examples/mcp
```

Use the two printed paths as the command and its single argument in your MCP
client's stdio server configuration. For example, replace both paths here.

```json
{
  "mcpServers": {
    "counter": {
      "command": "/absolute/path/to/target/debug/tui-lipan-mcp",
      "args": ["/private/directory/counter.sock"]
    }
  }
}
```

For a quick check without an MCP client, open a second terminal and run
the first printed path with the second as its argument. Send these lines on
stdin. Each request has one response. The initialized notification has none.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"demo","version":"1"}}}
{"jsonrpc":"2.0","method":"notifications/initialized"}
{"jsonrpc":"2.0","id":2,"method":"tools/list"}
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"lipan_inspect","arguments":{}}}
{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"lipan_act","arguments":{"action":"click","name":"Add one"}}}
{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"lipan_act","arguments":{"action":"click","id":"reset"}}}
```

The counter changes to 1 and reports Agent. Reset returns a tool error asking
for approval. In the app, Tab to **Approve one reset** and press Enter. Retry
the reset with a fresh request ID. The grant lasts for one reset and any other
counter or note change clears it. The approval button is local only. Ctrl+Q
closes the app. Closing stdin stops only the bridge.

For an off-screen run, set `TUI_LIPAN_AUTOMATION_HEADLESS=1` on the app as
well. Local keyboard approval is unavailable there. Stop that child process
when finished. Always use a new private directory for a new session.

### Opt in from an app

Enable the `mcp` Cargo feature on the app's tui-lipan dependency. Build the
bridge from the same framework version. From the framework checkout,
`cargo install --path . --no-default-features --features mcp --bin tui-lipan-mcp`
installs just the server. Import the policy types from the crate root.
Give each control a stable `.automation_id(...)`. A button labeled Save can
use `Button::new("Save").on_click(callback).automation_id("save")`.

```rust
use tui_lipan::{App, McpDecision, McpPolicy, SemanticAction};

let policy = McpPolicy::new()
    .expose("status")
    .allow("save", SemanticAction::Click)
    .allow("note", SemanticAction::SetValue)
    .approve_with(|request| match request.id.as_ref() {
        "note" if request.text.is_some_and(|s| s.len() > 256) => McpDecision::Deny,
        _ => McpDecision::Allow,
    });

App::new().mcp(policy).mount(component).run()?;
```

`lipan_inspect` takes no arguments. Its text result is JSON with the current
generation and a flat list of controls. Each grant exposes only its own ID.
Unlisted IDs, unnamed internal children, announcements and other UI stay
private. Use `.expose` for read-only access. The caller sees the accessible
name, role, public value, state and available actions. A name that a control takes
from its content during a keyboard drag is left out. A masked control or
one marked `.sensitive_value(true)` reports only its ID and `redacted: true`.
It accepts no actions and its semantic descendants are omitted. A modal keeps
these protections when it moves into an overlay. A `semantic_hidden()` modal
and its contents stay out of the inspection result. Use public
IDs and labels. Keep secrets out of other exposed text, including status
messages. Omitting a control from the policy preserves local accessibility.

`lipan_act` takes one exact accessible `name` or one literal `id` without
a leading `#`. Ambiguous names fail. The app resolves the target again for
each request and checks that it is enabled, in view, reachable and supports
the action. The policy grants are cumulative.

| Tool action | Grant | Effect |
|---|---|---|
| `click` | `SemanticAction::Click` | Activate a Button's click callback |
| `toggle` | `SemanticAction::Toggle` | Send a Checkbox toggle |
| `set_text` | `SemanticAction::SetValue` | Replace an editable Input or TextArea value with the required `text` argument |
| `focus` | `SemanticAction::Focus` | Move keyboard focus to one of these controls |

Only `focus` moves focus. Text is literal, with line feeds and tabs allowed
only for TextArea. An action goes directly to the approved control, so a toast over
it or an open popup that only a click would close does not stop it. A wrapper
cannot delegate its grant to a child. Inspect again to see the result of the
app's update. A successful dispatch does not guarantee a business operation
succeeded.

### Authorization and origin

An empty policy exposes nothing. An explicit action grant permits that action
unless `approve_with` restricts it. The callback runs on the UI thread after
validation. It can check the resolved ID, role, name, action and exact proposed
text against live app state. `Deny` and `RequireApproval` both leave the action
unexecuted. For human review, return `RequireApproval` immediately and let a
local control grant permission. On retry, match the target, action, payload
and relevant app state, then consume the grant. Keep approval controls out
of the allowlist. Never wait for input inside the policy callback.

Read `ctx.is_agent_action()` in `update` and store it for display or auditing.
Synchronous `Link` messages inherit the origin through nested updates.
Unrelated queued work and subsequent keyboard input keep their own origin.
Copy the flag into messages sent by asynchronous commands when needed.

### Transport boundary

The server uses the MCP [stdio transport](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports)
and [tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools).
It handles one request at a time. The bridge negotiates `hello` on the
existing control socket and requires `"mcp":1`. Its only app requests are
`mcp inspect` and `mcp act <JSON>`, with a five-second deadline. Stdio lines
and socket requests are limited to 64 KiB, socket replies to 16 MiB. Check the
app before retrying an action after a timeout or connection failure. The bridge
never retries an action automatically. After a disconnect, the next request
opens a new connection and checks that the socket still runs in restricted mode.

The runner enforces the policy for every connection, including direct socket
clients. Scripts, key injection, highlights, snapshots, checkpoints and quit
are unavailable. Developer control without `App::mcp` retains full access and
the bridge refuses to use it. The app creates the socket as 0600 and missing
directories as 0700. It refuses a directory that another user owns or can enter.
Anyone able to connect can use the granted actions. The app requires an unused
path. Restrict access to the terminal, app environment and developer tooling
separately. Treat inspected text as data from the app.

## Errors

Automation errors distinguish at least:

- invalid selector or script;
- no match;
- ambiguous match;
- duplicate automation ID;
- target not actionable, covered or not in view;
- wait timeout;
- unsupported operation or artifact format;
- protocol limit, deadline, or cancellation;
- closed session;
- component/runtime and I/O failures.

Errors name the failed operation and preserve its index. They do not imply that
earlier operations were undone.
