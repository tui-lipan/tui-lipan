# Diagnose and responsive sweeps

Find the first width where a control disappears, loses focus or becomes too
small. On Unix, run a trusted app from its Cargo project.

```sh
lipan diagnose --sweep 40..120:10x24 --json
lipan diagnose --sweep 60..70x24 --strict
lipan diagnose --viewport 64x24
```

Start with a wide step. If 60 columns fails and 70 passes, check each width
in between. Open the failing size in [the debugger](debugger.md) and inspect
the control by ID. See [diagnostic rules](diagnostic-rules.md) for what each
finding means, including cases like icon buttons and scrollable areas.

## Check a screen after interaction

From the framework checkout, try the Todo scenario.

```sh
cargo build -p lipan-cli
target/debug/lipan diagnose --example todo \
  --scenario crates/lipan-cli/scenarios/todo.yaml --sweep 40..120:10x24
```

The CLI builds once and starts a fresh process for each size. Each process
gets a private home, temporary directory and control socket. The app can
still access external services and files, so use test data.

- Each size replays the [scenario](automation.md#running-in-ci) up to the
  first failed action or expectation. Diagnostics inspect the final frame,
  including a failed step when the app can still answer. Later sizes still run.
- A recorded `resize` would override the requested width. Remove it from the
  scenario for diagnostics or replay it with `lipan verify`.
- Screenshot steps are skipped. Baselines stay untouched.
- A sweep tests startup at different sizes. To test resizing with existing
  state, resize in a single debugger session too.

## Choose sizes and build options

Use either `--viewport WxH` or `--sweep START..END[:STEP]xHEIGHT`.
Both endpoints are included even when the last step is shorter. The step
defaults to one column. Widths range from 1 to 1024, heights from 1 to 512,
and a sweep can include up to 64 sizes. Without either flag, the CLI uses
the scenario's sizes or falls back to `80x24`.

Pass Cargo options such as `--example`, `--bin`, `-p`, `--release` and
`--features` before `--` and app arguments after it. The CLI enables
`tui-lipan/ui-snapshot-json`. For a renamed dependency, pass
`--features alias/ui-snapshot-json`.

## Read a report

With `--json`, stdout carries a single versioned report. Build progress
goes to stderr. Check `ok` and any top-level `error` first.

- `summary.failing_viewports` lists the sizes to reproduce. `summary.by_code`
  groups findings by rule, then by severity. For example, read
  `summary.by_code.hidden_control.error.viewports` for widths with errors.
- Each entry in `runs` includes `viewport`, `ok`, `elapsed_ms`, `issues` and
  any run or step `error`. Read both the error and the findings.
- With `--features tui-lipan/devtools`, a finding can include a Rust `source`
  if the app reports one. The CLI inspects up to 16 distinct IDs per size
  and checks that the ID and bounds still match.

The command exits with 0 for success, 1 for any error and 130 on interruption.
Use `--strict` to fail on warnings too.
