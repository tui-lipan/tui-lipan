# lipan-cli

- In [scaffold](src/main.rs), let Cargo validate the package name and create
  the project. Write the [starter](src/starter.rs) and any [agent files](templates/)
  only after `cargo new` succeeds. Preserve existing destinations on failure.
- Keep the emitted Rust builder code in the [playground](src/playground.rs)
  ([catalog](src/playground/catalog/mod.rs), [themes](src/playground/themes.rs)) in
  sync with the live preview. Add a preview for every renderable widget in the
  [index](../../docs/widgets/index.md). Keep terminal previews offline and
  process-free. Use static content for `Terminal` and `.auto_start(false)` for
  `ManagedTerminal`. `copied_builder_code_compiles_and_matches_preview_cells`
  compiles the copied code and checks cell-for-cell parity with the preview stage.
  Keep overlay previews (`Modal`, `CommandPalette`, `Popover`, `Tooltip`,
  `ContextMenu`) bounded with `OverlayScope::Local` without stealing focus, keep
  `Select` and `ComboBox` closed by default, keep `Spinner` and date/time pickers
  deterministic (fixed frame and sample values), and keep `FileTree` strictly in
  memory via `FileTreeEntrySource::provided` and `FileTreeChangeSource::provided`
  with an absolute virtual POSIX root.
  The [guide](src/guide.rs) embeds [widget docs](../../docs/widgets/)
  at compile time through the `widgets` symlink, which `cargo package` turns into
  files. [build.rs](build.rs) covers checkouts without symlinks. The guide splits topics at level-two headings. Keep matching
  synchronous so pressing Enter immediately after typing opens the right topic.
  Optional `--registry PATH` catalogs in the playground ([registry_view](src/playground/registry_view.rs))
  stay strictly data-only and non-executing.
- `lipan widgets` and `lipan describe` ([widgets](src/widgets/mod.rs)) join
  [api.json](src/widgets/api.json) with those guides. Never edit that file by hand.
  Fix the Rust source or [the generator](../../scripts/generate-widget-api.py) and
  run it with `--write`. Keep the [JSON format](../../docs/design/developer-tools.md#json-format)
  compatible within its `version`.
- `lipan lsp` ([server](src/lsp/mod.rs)) must work on unfinished code, offline and without
  running Cargo or scanning directories. Its [scanner](src/lsp/scan.rs) follows the entry rules in
  [rsx_ast.rs](../tui-lipan-macro/src/rsx_ast.rs), and its [catalog](src/lsp/catalog.rs) consumes
  the `rsx` metadata generated into [api.json](src/widgets/api.json) from
  [rsx_expand.rs](../tui-lipan-macro/src/rsx_expand.rs) and [ui_children.rs](../../src/core/ui_children.rs)
  alongside any explicit `--registry PATH` catalogs. Keep [diagnostics](src/lsp/diagnostics.rs)
  conservative and [definitions](src/lsp/definition.rs) free of bogus URIs. Only protocol messages
  may go to stdout.

Run `cargo test -p lipan-cli` for destination safety, playground interactions
and the [starter](src/starter.rs) against the workspace framework.

When changing the starter, its dependency or the agent guides, run
`./scripts/check-cli agent-workflow` on Linux. It creates an app with `lipan new --agent`
outside the workspace and follows [the starter checks](../../docs/agent-checks.md) against
this checkout. Before a release, also run `lipan new counter` and `lipan check` in a
temporary directory to check the [quick start](../../docs/quick-start.md#try-the-cli)
against the published dependency.
