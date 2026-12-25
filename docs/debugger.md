# Interactive debugger

`lipan debug` runs your app headlessly on Unix and takes one command at a time.
Step through a scenario or send actions, look at focus, layout and values,
see what each step changed, and save the steps for
[replay and verify](automation.md#verify-and-replay-scenarios).

## Find a failing step

From the framework checkout, load the Todo scenario.

```sh
cargo build -p lipan-cli
target/debug/lipan debug --example todo --scenario crates/lipan-cli/scenarios/todo.yaml
```

The app starts and waits. `step` runs the next step of the file and `continue`
runs until one fails. Here the last assertion was edited to expect `milk`.

```text
lipan> continue
  …
  ✓ 6  Submit from the keyboard  ·  act key:Enter  ·  file step 6
      ~ text-box #draft "Add a task..."  caret 0:8 → 0:0 · value "buy milk" → ""
      + button "buy milk"
  ✗ 7  Check the cleared draft  ·  expect {"id":"draft","value":"milk"}  ·  file step 7
      id "draft" (parent id none) · value differs · 24×3 visible of 24×3
      #draft is text-box #draft "Add a task..." = ""  43,2 24x3
      Focus is on button #add "Add"  68,3 10x1  focused
```

The app stays open after a failure. Look around, try another action, or run
`continue` again to go past the failed step. A target that does not exist
gets a list of the automation IDs on screen.

Without a scenario, start in your own project with `lipan debug` and explore.

```text
lipan> tree
lipan> act focus:#draft; type:tea
lipan> expect { id: draft, value: tea }
lipan> save tea.json
```

## Commands

| Command | Effect |
| --- | --- |
| `scenario` | List the steps of the loaded file and mark the next one. Typed and compared text is hidden. |
| `step [COUNT]`, `continue` | Run steps of the file. Both stop at a failure. |
| `act SCRIPT` | Send [actions](testing.md#action-scripts), exactly as an `act` step would. |
| `trace SCRIPT` | Act, wait for the work it started and time how the app handled the last input. |
| `expect ASSERTION` | Check a control, with the fields of an [`expect` step](automation.md#verify-and-replay-scenarios). |
| `tree [SELECTOR]` | Show the controls with their place, value and state. |
| `inspect [SELECTOR]` | Show one control in full, by default the focused one. |
| `history [STEP]` | Show the steps so far and what changed. |
| `drop STEP` | Leave a step out of the saved file. The app keeps its effects. |
| `save NEW.json` | Write the steps to a new scenario file. |
| `snapshot NEW.json` | Save the current [semantic tree](automation.md#snapshot-formats) for comparison with [`lipan diff`](semantic-diff.md). |
| `png NEW.png` | Write the screen to a new image. |
| `log` | Show the end of the app's stderr, such as a panic message. |
| `restart` | Start a fresh app at the first step, with no history. |
| `help`, `quit` | List the commands, or stop the app. Ctrl+D also quits. |

A selector is `#id`, `@role`, `@role=Name`, `text~words` or `focused`.

- Rectangles read `x,y WIDTHxHEIGHT`. `clipped to` gives the visible part.
- `~` marks a changed control, `+` a new one and `-` one that is gone. Changes
  that the app made on its own since the previous step are listed separately.
- `trace` needs `--features tui-lipan/devtools`. With it, `inspect` on a
  control with an ID also names what covers or clips it, and
  [where the code is](#find-the-code-of-a-control).
- `png` needs `--features tui-lipan/ui-snapshot-png`.
- `--viewport 120x40` sets the size. Otherwise the first size in the scenario
  applies, or 80×24. `lipan debug --help` lists the other options.
- When the app exits or crashes, `history`, `save` and `log` keep working.
  `restart` runs the built executable again. After editing the code, start
  `lipan debug` again. Do not build the same target with other features
  meanwhile, because Cargo replaces the executable.

## Find the code of a control

Build the app with DevTools and `inspect` a control that has an automation ID.

```text
$ lipan debug --example todo --features tui-lipan/devtools
lipan> inspect #draft
  …
    source  examples/todo.rs:185:33 in TodoApp
```

The place is the `.automation_id(…)` call, or the `automation_id:` property in
`rsx!`. The component is the one whose `view` made that call, even if another
component shows the control. For an ID set inside a helper function, the place
is in the helper. Put `#[track_caller]` on the helper to get its caller instead.

Cargo normally reports workspace files relative to the workspace root. Absolute
paths and paths into the framework are omitted. Compiler path remapping can
change which files appear. An ID set outside a component’s `view` (for example
in a deferred row callback) can have a source without a component name.
Controls without an ID have no source.

## Save a reproduction

`save` keeps every step in order, including failed ones, and lists those that
failed. Replay stops at the first of them. That is what you want for the
assertion that shows the bug. Drop mistyped steps before saving.

```sh
lipan replay --scenario tea.json
```

- The file is new and readable only by you. `save` never replaces a file.
- Replay does not wait between steps as you did. Add
  `act wait-for:text=Milk,#results,1000` where the app works in the background.
  This matters most for a `trace`, which waits by itself and is saved as `act`.
  `save` lists those steps.
- Screenshot steps look for baselines beside the new file. Pass the original
  directory with `--baseline-dir`.

## Drive it from a program

With `--json`, write one command per line and read one JSON object per line.

```sh
printf '%s\n' continue 'inspect #draft' |
  lipan debug --example todo --scenario crates/lipan-cli/scenarios/todo.yaml --json
```

Each object has the `command` and `ok`, and an `error` if the command failed.
The first has the command `start` and the format `version` (1). The last is
`quit`. Build progress goes to stderr. Ignore unknown keys.

| Command | Keys |
| --- | --- |
| `start`, `restart` | `viewport`, `scenario_steps`, and whether `devtools` and `png` are available |
| `step`, `continue`, `act`, `trace`, `expect` | `steps`, those that just ran. For the file also `next` and `scenario_steps` |
| `history` | `history`, the same steps with `dropped` |
| `tree` | `viewport` and `nodes` in the [snapshot format](automation.md#snapshot-formats) |
| `inspect` | `node`, its `parents` and `devtools`, with an optional `source` of `file`, `line`, `column` and an optional `component` |
| `save` | `path`, `saved_steps` and the step numbers in the file that are `failing`, `redacted`, `traced` or `screenshots` |

A step has its number in `step`, its number in the file in `scenario_step`, and
`ok`, `error`, `changes` and `background`. A changed control lists `fields`
with `before` and `after`. Text over 512 characters is shortened around the
change and a step lists up to 200 changes, with the rest counted in
`changes_omitted`. A failed step adds `targets` and `focused`.

A failed command does not end the session. When stdin is not a terminal, the
exit status is 1 if any command failed, so a script can rely on it.

## Safety

Only debug apps and scenarios you trust. As with
[verify](automation.md#running-in-ci), the app starts in a private temporary
directory with a fresh HOME, but it can still reach the network and other
files. The debugger controls only the app it started. It has no option to
attach to a socket and refuses a restricted [MCP session](automation.md#live-mcp).
The debugger removes its child process and temporary files on normal exit.
Use `save`, `snapshot` or `png` to keep a scenario, semantic tree or image.
Copy the images of a failed screenshot step before you quit.

- Values of masked and [sensitive](automation.md#semantic-tree) controls are
  redacted before they leave the app. There is no access to other app state.
- Text that may have reached such a control or a terminal is left out of
  replies, history and saved files. The saved step reads `{"redacted":true}`
  and must be replaced before replay.
- A `type:` action after a click or Tab in the same script is hidden. To
  record public text, use `focus:#draft; type:tea` or type in a separate step.
- Use synthetic input. The debugger cannot identify controls hidden from the
  semantic tree. Individual keystrokes may be recorded. Names and IDs are
  visible, so keep private data out of them.
- `log` and `png` are not redacted. They hold whatever the app prints or draws.

To check the whole flow, run `./scripts/check-cli debug` in the framework
checkout on Linux. It reads `/proc`, so it does not work on macOS.
