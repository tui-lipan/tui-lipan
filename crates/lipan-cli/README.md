# lipan-cli

Start, check and explore [tui-lipan](https://github.com/tui-lipan/tui-lipan) apps
from the terminal. The package installs a command named `lipan`.

```sh
cargo install lipan-cli
lipan new my-counter
cd my-counter
lipan run
```

| Command | Effect |
| --- | --- |
| `lipan new --agent <directory>` | Create the counter with an AGENTS.md guide, automation IDs and a two-size verification scenario. |
| `lipan new <directory>` | Create a counter app that depends on the current tui-lipan series. An existing directory is left alone. |
| `lipan dev [options] [-- app args]` | Rebuild a trusted native app on save. Successful builds restore opted-in component state, keyed focus and scrolling. Compiler errors leave the current app running. |
| `lipan playground [--registry PATH]...` | Search all renderable widgets, edit properties, try themes and terminal sizes, and copy Rust builder code with any required Cargo feature named in a comment. Press `f` to search widgets, `t` for themes, `c` to copy, `g` for the active widget's docs, `/` to search the bundled widget reference offline, or `R` to browse read-only `--registry` widget docs, examples and compatibility. |
| `lipan widgets [--registry PATH] [--json]` | List and filter widgets from the bundled catalog and optional offline registries without opening a terminal UI. |
| `lipan describe TextArea [--registry PATH] [--json]` | Look up one widget, its builder options, callbacks, compatibility and examples offline. |
| `lipan lsp [--registry PATH]...` | Serve `rsx!` completion, hover, go-to-definition and conservative diagnostics in your editor, optionally with offline `--registry` catalogs. [Set it up](https://docs.tui-lipan.dev/lsp) next to rust-analyzer. |
| `lipan doctor` | Report the Rust tools, terminal streams and color settings. |
| `lipan check`, `lipan run` | Invoke Cargo in the current directory. Use them only in projects you trust. |
| `lipan diagnose [--sweep 40..120:10x24] [--json]` | Check a trusted app for layout, focus and automation problems on Unix. |
| `lipan record --output NEW.json` | Save ordinary input in a native fullscreen app. Use synthetic data. |
| `lipan verify --scenario PATH [--json]` | Check actions, focus, values, geometry and PNG screenshots across terminal sizes on Unix. Inspect the first failure in each viewport. |
| `lipan debug [--json]` | [Step through input](https://docs.tui-lipan.dev/debugger) and inspect focus, layout and history in a private Unix session. |
| `lipan diff BEFORE.json AFTER.json [--json]` | Compare semantic snapshots offline. Add `--check` to fail on changes. |
| `lipan replay --scenario PATH [--json]` | Run a recorded scenario through the same verifier. |

See [Verify and replay scenarios](https://docs.tui-lipan.dev/automation#verify-and-replay-scenarios)
for a keyboard test across terminal sizes and the JSON report format.

`lipan dev` shows live Cargo activity and elapsed time during startup. Quit
the app to see the reload count and session duration. Use `lipan dev 2>dev.log`
for a plain log with diagnostics, process IDs and reload times.

Add `--watch PATH` to reload on theme or sibling-crate edits, `--explain-restore`
for a state summary, or `--events-jsonl FILE` to follow build and readiness
events in a new file. If a replacement fails before it becomes ready, the
CLI retries the last working executable and checkpoint once.

On Unix, [verify on save](https://docs.tui-lipan.dev/automation#verify-on-save)
with `lipan dev --verify scenarios/`. Add `--json` to watch headlessly.

`lipan-cli` needs Rust 1.96 or newer and shares its version with tui-lipan. The
[quick start](https://docs.tui-lipan.dev/quick-start) continues from the
generated app.
