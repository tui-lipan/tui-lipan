# Working on the counter

`src/main.rs` contains the component and its keyboard test. Pressing Enter
on **Add one** should change the count from 0 to 1. Keep the automation IDs
`add` and `count` stable when changing labels or layout. Use `.key(...)`
separately for focus and reconciliation.

- Run `cargo test` on any platform. The test uses `TestBackend` without a terminal.
- On Unix, run `lipan verify --scenario scenarios/add.yaml --json`.
  Check the exit status and both viewports. On failure, read the first
  failed step in each run. Keep the scenario in sync with the app.
- Use `cargo run` to try the app. Press `q` to quit.

For a diagnostic frame from a POSIX shell, run

```sh
out=$(mktemp -d)
TUI_LIPAN_SNAPSHOT="$out/ui.md" TUI_LIPAN_SNAPSHOT_DIAGNOSTIC=1 cargo run --quiet
cat "$out/ui.md"
```

Check `cargo tree -p tui-lipan --depth 0` and `lipan dev --help` before using
reload. If the dependency provides `dev-reload` and the CLI supports
`--verify`, use `lipan dev --verify scenarios/ --json` on Unix to check saves.
Wait for `verify_finished` on the latest edit.

Headless runs still execute app code. If you add persistent data or network
access, use disposable fixtures and isolate the child process's data paths.
Review captures and logs for secrets before sharing.
