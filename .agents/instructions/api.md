# Public changes

In `0.x.y`, keep patch releases compatible. Reserve breaking changes for a minor
release when the new design is clearly better. Release additions and fixes as patches,
because every crate that exposes tui-lipan types must release again for a new minor.
Remove deprecated code and document
its replacement. Update consumers, tests, examples and the relevant guide together.

Mark breaks with `!` after the commit or PR type and optional scope. Put a
`### Breaking changes` section with concrete migration steps in the PR Summary
or in the commit body when there is no PR. See [Release notes](../../CONTRIBUTING.md#release-notes).

## Exports and docs

For new app-facing types and helpers check the defining module, `src/widgets/mod.rs`
for widget types, `src/lib.rs` and `src/prelude.rs`. Verify `use tui_lipan::NewType;`.
The prelude includes widget entry points and common companions. See
[widget authoring](../../docs/widget-authoring.md) for export and event construction rules.

| Change | Update |
| --- | --- |
| Widget or prop | Typed props in `docs/widgets/<category>.md`, `docs/widgets/index.md` and stale uses in `docs/patterns.md` |
| Widget builder, default, callback, companion type or example | Regenerate the CLI data with `python3 scripts/generate-widget-api.py --write` |
| Feature set | Both tables in `docs/quick-start.md` and `README.md` (`scripts/check-feature-tables.py`) |
| Events, callback payloads or enums | `docs/events.md`, `docs/enums.md` |
| Component lifecycle, context or commands | `docs/components.md` |
| Text editing or clipboard | `docs/text-editing.md`, `docs/clipboard.md` |
| Focus, key bubbling, shortcuts or chords | `docs/focus.md`, `docs/keybindings.md` |
| Styles, colors, theme or lengths | `docs/styling.md` |
| Macros or constructor keys | `docs/macros.md`, `tests/suites/contracts/rsx_constructors.rs` and `crates/lipan-cli/src/lsp/` |
| Inline mode or external programs | `docs/inline-mode.md`, `docs/external-programs.md` |
| Hosts, web or runtime design | `docs/hosting.md`, `docs/web-backend.md`, `docs/DESIGN.md` |
| Snapshots, control channel or automation | `docs/testing.md`, `docs/automation.md` |
| Patterns or performance | `docs/patterns.md`, `docs/perf.md` |
