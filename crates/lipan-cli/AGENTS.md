# lipan-cli

- In [scaffold](src/main.rs), let Cargo validate the package name and create
  the project. Write the template only after `cargo new` succeeds. Preserve
  existing destinations on failure.
- Keep the emitted Rust builder code in the [playground](src/playground.rs)
  ([catalog](src/playground/catalog.rs), [themes](src/playground/themes.rs)) in
  sync with the live preview. `copied_builder_code_compiles_and_matches_preview_cells`
  compiles the copied code and checks cell-for-cell parity with the preview stage.
  Keep overlay previews (`Modal`, `CommandPalette`) bounded with
  `OverlayScope::Local` without stealing focus, keep `Select` closed by default,
  and keep `FileTree` strictly in memory via `FileTreeEntrySource::provided` and
  `FileTreeChangeSource::provided` with an absolute virtual POSIX root.
  The [guide](src/guide.rs) embeds [widget docs](../../docs/widgets/)
  at compile time through the `widgets` symlink, which `cargo package` turns into
  files. [build.rs](build.rs) covers checkouts without symlinks. The guide splits topics at level-two headings. Keep matching
  synchronous so pressing Enter immediately after typing opens the right topic.
- `lipan widgets` and `lipan describe` ([widgets](src/widgets/mod.rs)) join
  [api.json](src/widgets/api.json) with those guides. Never edit that file by hand.
  Fix the Rust source or [the generator](../../scripts/generate-widget-api.py) and
  run it with `--write`. Keep the [JSON format](../../docs/design/developer-tools.md#json-format)
  compatible within its `version`.

Run `cargo test -p lipan-cli` for destination safety, playground interactions
and the [starter](src/starter.rs) against the workspace framework.

When changing the starter or its dependency, run `cargo build -p lipan-cli`.
Use the resulting binary to run `lipan new counter` in a temporary directory
outside the workspace, then `lipan check` inside `counter`. This checks the
[quick start](../../docs/quick-start.md#try-the-cli) against the published
dependency and keeps Cargo from editing this workspace.
