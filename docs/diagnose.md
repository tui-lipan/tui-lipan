# Diagnose and responsive sweeps

`lipan diagnose` runs your app headlessly on Unix across one viewport or a width
sweep, optionally replaying a scenario first, and reports semantic layout and UI
issues.

## Quick start

From the framework checkout, diagnose the Todo example at the default 80×24
viewport or across a responsive width sweep:

```sh
cargo build -p lipan-cli
target/debug/lipan diagnose --example todo
target/debug/lipan diagnose --example todo --sweep 40..120:10x24
```

Replay a scenario before diagnosing each viewport so you inspect a screen after
user interaction:

```sh
target/debug/lipan diagnose --example todo \
  --scenario crates/lipan-cli/scenarios/todo.yaml \
  --sweep 40..120:10x24
```

For CI or coding agents, request JSON and optionally fail on warnings too:

```sh
target/debug/lipan diagnose --example todo --sweep 40..120:10x24 --strict --json
```

Pass application arguments after `--`, and Cargo build flags (`--bin`,
`--example`, `-p`, `--release`, `--features`) before `--`:

```sh
lipan diagnose --bin my-app --sweep 60..120:10x30 -- --read-only
```

## Options

| Option | Effect |
| --- | --- |
| `--viewport WxH` | Diagnose a single terminal size (`1x1` through `1024x512`). Cannot be combined with `--sweep`. |
| `--sweep A..B[:STEP]xH` | Sweep widths `A` through `B` inclusive at height `H`. Step defaults to `1`; capped at 64 viewports. |
| `--scenario PATH` | Replay a YAML or JSON scenario before diagnosing each viewport. |
| `--strict` | Treat warning-severity issues as failures. By default only errors and runtime/step failures fail the command. |
| `--json` | Emit one JSON report on stdout, including on argument, scenario, build or cancellation errors. |
| `-- app args` | Forward everything after `--` unchanged to the app executable. |

`lipan diagnose` automatically enables `tui-lipan/ui-snapshot-json`. For a
renamed dependency, pass `--features alias/ui-snapshot-json`.

## Sweep syntax and viewport precedence

A sweep specification has the form `START..END[:STEP]xHEIGHT`:

- `START` and `END` are widths between `1` and `1024`, with `START <= END`.
- `STEP` is optional and defaults to `1`. Both `START` and `END` are always
  included even when `END - START` is not a multiple of `STEP` (for example,
  `40..115:10x24` runs `40x24, 50x24, …, 110x24, 115x24`).
- `HEIGHT` is between `1` and `512`.
- One sweep may produce at most 64 viewports so a single command cannot spawn
  hundreds of headless processes. Increase `:STEP` for wider ranges.

Viewport selection follows this precedence:

1. `--sweep` or `--viewport` (explicit CLI dimensions always win)
2. `viewport` / `viewports` in `--scenario`
3. `80x24`

A scenario file never overrides an explicit `--viewport` or `--sweep`.

## Scenarios and baselines

When `--scenario PATH` is provided, each viewport starts a fresh app instance,
replays the scenario's `act` and `expect` steps in order, and then runs
diagnostics on the resulting semantic snapshot.

- If a scenario step fails at a narrow viewport (for example, a click target is
  out of view or an `expect` check fails), `lipan diagnose` still analyzes the
  failing frame while the app is running so both the step error and the layout
  issues are reported, then continues through the remaining viewports.
- `screenshot` steps are skipped during diagnosis. `lipan diagnose` never reads,
  compares or updates screenshot baselines, and rejects `--update-baselines` and
  `--baseline-dir`.

## Exit codes

| Code | Meaning |
| --- | --- |
| `0` | Every viewport completed without run errors or error-severity issues (and without warnings when `--strict` is set). |
| `1` | Any viewport failed, or argument parsing, scenario loading or `cargo build` failed. |
| `130` | Interrupted by `SIGINT`, `SIGHUP` or `SIGTERM`. |

## JSON output

With `--json`, build progress goes to stderr and stdout receives a single JSON
object, even when argument parsing, scenario loading, building or cancellation
fails.

```json
{
  "version": 1,
  "ok": false,
  "strict": false,
  "error": null,
  "runs": [
    {
      "viewport": "40x24",
      "ok": false,
      "elapsed_ms": 41,
      "issues": [
        {
          "code": "clipped_control",
          "severity": "error",
          "id": "submit",
          "role": "button",
          "message": "button #submit is clipped horizontally",
          "bounds": { "x": 34, "y": 10, "w": 12, "h": 1 },
          "clipped_bounds": { "x": 34, "y": 10, "w": 6, "h": 1 }
        }
      ],
      "error": null
    }
  ],
  "summary": {
    "failing_viewports": ["40x24"],
    "passing_viewports": [],
    "errors": 1,
    "warnings": 0,
    "by_code": {
      "clipped_control": {
        "severity": "error",
        "count": 1,
        "viewports": ["40x24"]
      }
    }
  }
}
```

- `runs` contains one entry per executed viewport in order, with `viewport`,
  `ok`, `elapsed_ms`, `issues` and `error`.
- Each entry in `issues` has `code`, `severity` (`"error"` or `"warning"`),
  `id` (automation ID or `null`), `role`, `message`, `bounds` and
  `clipped_bounds`. When an issue includes `source` (`file` and optional
  `line`), human output prints it alongside the control. Ignore unknown keys
  for forward compatibility.
- `summary` aggregates `failing_viewports`, `passing_viewports`, `errors`,
  `warnings` and `by_code` (severity, occurrence count and exact viewports per
  code).

## Safety and isolation

Only diagnose apps and scenarios you trust. `lipan diagnose` compiles the target
once and spawns a fresh headless process per viewport inside a private `0700`
temporary directory with an isolated `HOME`, `XDG_*` directories, `TMPDIR` and
control socket. It refuses restricted MCP sessions and kills the child process
and deletes temporary directories on exit or signal.
