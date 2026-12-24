# tui-lipan

Rust TUI framework with a declarative `Element` tree. Design the builder API first.
Keep `ui!` and `rsx!` as syntax sugar and support mounting component instances for DI.
Keep UI state single-threaded (`Rc`/`RefCell`). Background work sends messages through
`Command` and `CommandLink`. Keep render internals out of public APIs.

Building an app with this library? Start with [agent workflows](docs/agents.md)
and the [starter check](docs/agent-checks.md). The commands below are for
this framework checkout.

## Protect the workspace

- Headless apps can still write real user data. Isolate stateful captures in a child
  process as described in the visual skill. Use a private socket for control sessions.
  If `hello` reports `"mcp":1`, use the [restricted MCP tools](docs/automation.md#live-mcp)
  and respect local approval. The visual skill's developer commands are unavailable.
- CI has no TTY. Paint offscreen with a native `Buffer` and `Frame` without terminal queries.
  See `render_inline_element_commit_buffer` in `src/app/runner/render_service/inline.rs`.
- `scripts/bump_version.py` creates a commit and tag with `--commit`. Use `--dry-run` for previews.

## Check the affected surfaces

- Give apps one vocabulary across terminal, web, hosted rendering and text capture.
  Every host renders the same content at its best fidelity. Define a cell fallback
  for richer effects so apps never have to branch on host capabilities.
- Preserve keyboard focus, mouse hit and hover regions, scrollbar zones and accessibility.
  Check the native runner and `TestBackend` when changing shared event routing.
- For public changes check affected feature combinations and follow the API guide
  below for exports, compatibility, tests and documentation.
- Keep `crossterm` integration in `src/backend/` or `src/app/`.
  Use `Arc<str>` for shared labels, `Callback<T>` for events and typed messages.
  Prefer `thiserror` and the crate's `Result<T>` over panics in library code.

## Commands

Before building or running examples, run `./scripts/format-rust-with-macros <changed.rs> ...`
on changed Rust files. It formats macro bodies too. With no arguments it formats the whole repo.

After changes run `cargo build`, `cargo lint`, `cargo fmt`, `cargo test` and
`./scripts/check-format`. The last command mirrors CI's Format job, including generated
files, export parity and agent routes. For full workspace CI see `.github/workflows/ci.yml`.
For rendering, layout, input or pacing changes also run the
[performance gate](docs/perf.md#regression-gate), `python3 scripts/perf_gate.py check`.
If `NO_COLOR` is set, use `env -u NO_COLOR cargo test` for ANSI output assertions.
Run one test with `cargo test --lib <filter>` or `cargo test --test contracts_suite <filter>`.

## Find the relevant guidance

Use the local `tui-lipan-rag` MCP server first for framework code, examples and docs.
Before editing builders call `tui_lipan_lookup_widget` and `tui_lipan_lookup_widget_defaults`.
Use `tui_lipan_lookup_example` for runnable patterns, `tui_lipan_lookup_feature` for flags,
`tui_lipan_search` for broader questions and `tui_lipan_read` for context. If unavailable,
check the matching local source and docs.

| When working on | Read |
| --- | --- |
| Project priorities and proposed designs | [Roadmap](ROADMAP.md) |
| API, behavior, feature flags or compatibility | [API and documentation](.agents/instructions/api.md) |
| Adding, changing or removing tests, including inline unit tests | [Test policy](tests/AGENTS.md) |
| Runtime or host boundaries | [Design](docs/DESIGN.md), [hosting](docs/hosting.md) |
| Errors and panic policy | [Error handling](docs/error-handling.md) |
| Dependencies, advisories or MSRV | [Dependency policy](.agents/instructions/dependencies.md) |
| Commits, PRs or releases | [Contributing](CONTRIBUTING.md) and [PR template](.github/PULL_REQUEST_TEMPLATE.md) |

Use Conventional Commits and DCO sign-off (`git commit -s`). GitHub Releases is the
changelog. Keep the PR's `## Summary` for release notes.

## Choose a workflow

| When | Use skill |
| --- | --- |
| Building apps, examples, components, focus or commands | [`tui-lipan-app-builder`](.agents/skills/tui-lipan-app-builder/SKILL.md) |
| Sketching, inspecting rendered UI, recording or driving a session | [`tui-lipan-visual`](.agents/skills/tui-lipan-visual/SKILL.md) |
| Diagnosing clipping, stale sizes, measurement caches or split wrapping | [`tui-lipan-layout-debug`](.agents/skills/tui-lipan-layout-debug/SKILL.md) |
| Adding or changing framework widgets, themes or input handlers | [`tui-lipan-widget`](.agents/skills/tui-lipan-widget/SKILL.md) |

Without native skills, read `.agents/skills/<name>/SKILL.md`. Edit skills there.
Before editing a file, read every `AGENTS.md` between the root and that file.
These are project defaults. If one conflicts with the task, flag it and clarify as needed.

## Finish

Check whether your change makes any `AGENTS.md`, instruction in `.agents/instructions/`,
project skill or skill reference inaccurate. Update affected guidance in the same commit.
Remove obsolete rules and link to one canonical source for each rule.

Report which surfaces applied, actual check results, coverage of the relevant defect
and anything left unverified. Include concrete migration steps for breaking changes.
