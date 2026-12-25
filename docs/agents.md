# Building tui-lipan apps with coding agents

> Choose one user action and the result that proves it worked. For example,
> pressing Enter on **Add one** should change the count from 0 to 1.

## Start in the app

For a new Rust project, use [Quick Start](quick-start.md) or scaffold a counter
with the CLI. Run these commands in a directory you own.

```sh
cargo install lipan-cli
lipan new --agent counter
cd counter
lipan check
```

The agent starter includes project instructions, automation IDs and a
two-size scenario. Run `cargo test` or, on Unix,
`lipan verify --scenario scenarios/add.yaml --json`.
[Check the starter app](agent-checks.md) walks through every check, including
how to read a failure. It also covers a plain `lipan new` project and older
CLIs without `--agent`.

For existing apps, check `cargo tree -p tui-lipan --depth 0`, enabled
features and `lipan --help`. Match the nearest screen and the version in
your app. A new CLI can support more than the pinned library.

**Protect user data.** Even headless runs execute app code. Use disposable
fixtures and private child-process data paths. Review recordings, images
and logs for secrets before sharing.

## Choose a workflow

| Goal | Start here |
| --- | --- |
| Pick a control | Run [`lipan playground`](quick-start.md#try-the-cli). Use `f` to search, `s` for sizes, `c` to copy Rust and `g` for docs. For [offline lookup](design/developer-tools.md#look-up-widgets-without-a-terminal), run `lipan widgets --json` and `lipan describe TextArea --json`. |
| Prototype a screen | Render a [Sketch](testing.md#design-sketches). Reuse its view helper in the [component](components.md). |
| Check behavior on any platform | Use [TestBackend](testing.md) with `send_key`, `focused_key`, `advance` and `capture_frame`. |
| Find layout problems | On Unix, [sweep the widths](diagnose.md) with `lipan diagnose --sweep 40..120:10x24 --json`. Recheck around a failing width with a smaller step. |
| Inspect layout | Read bounds and focus in a [diagnostic snapshot](agent-checks.md#inspect-without-a-terminal). Check PNGs for clipping and contrast. |
| Prevent regressions | Check [one action at two sizes](agent-checks.md#check-the-counter-on-unix). Add a [screenshot](agent-checks.md#check-appearance) when appearance matters. |
| Step through a failure | Use [`lipan debug`](debugger.md) on Unix to inspect focus, layout and visible state between actions. |
| Compare UI states | In `lipan debug`, run `snapshot before.json`, act, then `snapshot after.json`. Read the [semantic changes](semantic-diff.md) with `lipan diff before.json after.json --json`. |
| Reproduce a bug | [Record input](testing.md#record-native-input) with `lipan record --output repro.json`. Quit normally, add an assertion and run `lipan replay --scenario repro.json` on Unix. For a demo, export a [terminal recording](testing.md#terminal-recordings). |
| Explore a running app on Unix | Use a [private socket](automation.md#control-protocol) for an app you control. If `hello` reports `"mcp":1`, use only [live MCP](automation.md#live-mcp) and respect local approval. |

## Choose how to iterate

- **Tune a live view** — With [in-process reload](design/in-process-hot-reload.md),
  edit the data your component reads for layout, labels or theme. Keep state
  in Rust and use `lipan dev` for code edits.
- **With a person** — Run [`lipan dev`](quick-start.md#reload-a-running-app)
  if the dependency provides `dev-reload`. Keep drafts with [reload hooks](components.md#development-reload).
  Follow [`--events-jsonl FILE`](automation.md#inspect-a-development-reload)
  from another pane. A recovered app runs the previous build.
- **Unattended on Unix** — With `dev-reload` and `--verify` in `lipan dev --help`,
  run `lipan dev --verify scenarios/ --json`. Read one JSON object per line.
  Check `build_failed`, ignore superseded runs and wait for `verify_finished`
  with `ok: true` for the latest edit. Omit `--json` for an interactive app
  with separate verification sessions.
- **One pass or CI** — On Unix, `lipan verify --scenario scenarios/add.yaml --json`
  returns a report and exit status. Use `TestBackend` if scenarios are unavailable.

## Diagnose a failure

- **Failed check** — Read the [failure report](automation.md#read-a-failure)
  for the first failed step in each viewport. Reproduce at the failing
  size with `lipan debug --scenario PATH --viewport WxH` on Unix.
- **Missing control** — Check state, startup messages and [semantic IDs](automation.md#identity).
  Trace the parent layout if bounds are empty.
- **Stale frame** — Check the [update](perf.md#choose-the-smallest-update)
  returned by the message handler. [Wait for a result](automation.md#wait-conditions)
  when work runs in the background.
- **Find the code** — With `lipan debug --features tui-lipan/devtools`,
  run `inspect #add`. If available, `devtools.source` points to the Rust
  call that assigned the ID. Check that location before searching by label.
- **Slow interaction** — [Trace input to paint](perf.md#inspect-a-widget-and-its-input).
  For large [FileTree](widgets/data.md#filetree) views, reuse unchanged listings.
- **Large binary** — Check [release flags](quick-start.md#smaller-binaries).
  Compare builds with the same toolchain using the [size probe](design/binary-size.md).

## Load only the guidance you need

Read or copy the relevant skill directory with its references.
Use [app builder](../.agents/skills/tui-lipan-app-builder/SKILL.md) for state and input,
[visual](../.agents/skills/tui-lipan-visual/SKILL.md) for captures and control,
[layout debug](../.agents/skills/tui-lipan-layout-debug/SKILL.md) for sizing
and [widget](../.agents/skills/tui-lipan-widget/SKILL.md) for framework changes.

If the local `tui-lipan-rag` documentation server is available, look up the
widget and its defaults before setting props. Use [the repo's tool list](../AGENTS.md#find-the-relevant-guidance)
for features, examples and source lookup. For older CLIs, check the
[widget reference](widgets/index.md), [defaults](widget-defaults.md) and
[examples](examples.md). The live MCP server controls an app
and has a separate permission model.
