# AGENTS.md (tui-lipan)

**tui-lipan**: Opinionated, modern, high-DX TUI framework in Rust with React/Elm-like architecture.

## Mission

- Build a **component-based** TUI framework with declarative UI (`Element` tree)
- Provide **builder API first**, with `rsx!` supported as syntax sugar
- Offer **lazygit/lazydocker-style chrome** (frames/panels with titles) out of the box

## Breaking Changes Policy

The crate is approaching stability and is published under semver `0.x.y`
(minor bump = breaking allowed, patch bump = backward-compatible only).

- Breaking changes are still acceptable when a clearly better design emerges,
  but each one **must** be called out in the PR summary with a concrete
  migration step and documented in the relevant API guide
- Delete deprecated code rather than keeping shims, but document the replacement
- Rename freely if better names exist; update docs and examples in the same change
- Update examples/tests/docs to match new APIs in the same PR

## Release-note policy

GitHub Releases is the canonical changelog. Do not recreate `CHANGELOG.md` or add
per-PR note fragments. The `/changelog` command defines release-note structure.
Rosie writes the prose from each PR Summary in the tagged range, so keep PR
titles, summaries, migration steps, and user documentation concrete.
See [`CONTRIBUTING.md`](CONTRIBUTING.md) for details.

## Hard Constraints

1. **No `ratatui` types in public API** - internal renderer only
2. **Single-threaded UI/runtime state (`Rc`/`RefCell`)** - use `Command`/`CommandLink` message passing for background work
3. **Component DI supported** - `App::mount(component)` accepts instances, not just types
4. **Mouse + focus from day 1** - preserve precise hit-testing, hover-testing, and scrollbar-zone routing
5. **Flexbox-inspired layout** - containers and fill widgets (inputs, editors, lists, tables, trees, bars) default to `Flex(1)` on their main axes; content-sized widgets (`Text`, `Button`, `Checkbox`, `Badge`, `Spinner`, …) default to `Auto` (see `docs/widget-defaults.md`)
6. **One vocabulary, rendered at each host's best fidelity** - apps describe intent in tui-lipan terms (cells, styles, effects, surfaces), and every host renders all of it as well as it can. A host-only enhancement (a GPU-composited effect, a soft shadow, pixel motion) needs a defined cell fallback. Never add host-only content, a reason for apps to ask which host they run on, or output that text capture cannot represent

## Commands

### Build & Run
- `cargo build` - Compile project
- `cargo run --example <name>` - Run example (e.g., `todo`, `lazygit`, `showcase`)
- `cargo check` - Fast compile check
- `cargo fetch` - Download dependencies

When you edit Rust files that contain `ui!` or `rsx!` - especially examples in `examples/` - run the repo helper first so macro blocks are formatted too:

```bash
./scripts/format-rust-with-macros examples/<name>.rs
```

### Testing
- `cargo test` - Run all tests
- `cargo test --workspace` - Run workspace tests
- `cargo test --examples` - Compile and test examples
- `cargo test --no-run` - Compile tests without running
- `cargo test <test_name>` - Run specific test by name
- `cargo test --package tui-lipan --lib <module>::tests::<test_name> --exact` - Run single test
- `cargo test --test widget_behavior_suite <module>::<test_name>` - Run one widget integration test
- `cargo test --test snapshot_suite <module>::<test_name>` - Run one snapshot integration test
- `cargo test --test contracts_suite <module>::<test_name>` - Run one contract integration test

Integration cases live under `tests/suites/{widget_behavior,snapshot,contracts}/` and are declared
by the matching top-level `*_suite.rs`. Add a case to an existing suite unless it requires
process-global environment, real-terminal state, nested Cargo locking, or asynchronous global
state; those constraints justify a standalone test binary.

#### Decide what to test

Before adding a test, name a realistic production defect we would fix promptly. Inspect the
production path and existing assertions. Cover each meaningful gap with the smallest effective
test or assertion. When existing tests cover the risk, say what covers it in Verification.

- Use the lowest layer that can observe the failure. Drive production widgets and runtime paths
  with `TestBackend` when the contract spans input, layout, or rendering. Use the existing
  compile-fail probes for public API constraints the compiler must enforce for downstream code.
- Assert observable results with expectations independent of the implementation. Prefer a focused
  assertion for a specific layout, focus, or rendering contract. Use a snapshot or visual baseline
  when the defect depends on the combined output. Control time and wait for events in async tests.
- Skip compiler-enforced details, trivial forwarding, incidental copy or styling, mock behavior,
  implausible inputs, and cases that add no distinct coverage. A narrow viewport, Unicode boundary,
  or unusual event order can justify a case when it breaks a supported interaction.
- For a new or strengthened regression test, confirm that it fails for the intended reason without
  the fix when practical, then passes with the fix.
- Preserve public API and compile-time contracts, component lifecycle and command ordering,
  keyboard and mouse routing, focus and accessibility, layout and rendering correctness, terminal
  and host protocol behavior, platform differences, and documented resource and performance limits.
  Before removing a case, identify the surviving assertion or explain why the defect no longer
  warrants a test. Check the original regression when the purpose is unclear.

#### Cost rules for new tests

The suite is ~3000 tests that execute in about 2 seconds total. Anything that makes a test run
noticeably slower is a bug in the test, not a fact of life. Before adding a test that shells out,
builds, or sleeps:

- **Never give a nested build a fresh `CARGO_TARGET_DIR`.** A throwaway target dir rebuilds
  `tui-lipan` and its whole dependency graph from scratch on every run: over a minute of CPU and
  several hundred MB of writes, every time. Reuse a stable cached dir under `target/` instead.
  `target/` is gitignored and swept by `cargo clean`, so nothing needs its own cleanup.
- **Cap nested builds with `CARGO_BUILD_JOBS`.** A spawned `cargo` does not inherit the parent's
  jobserver, so it claims every core on top of the test harness. Two such tests in parallel can
  swap-thrash the machine.
- **Write generated fixture files only when their contents change.** Cargo judges freshness by
  mtime, so rewriting an identical file defeats the cache above.
- **Prefer no subprocess at all.** Compile-fail coverage is the one case that needs one. See
  `assert_probe_crate_fails_to_compile` in `tests/inline_api_contract.rs` for the pattern to copy.
- **Sanity-check a cached test with a negative control**: break the assertion on purpose once and
  confirm it fails, so caching cannot silently turn the test vacuous.

Rough budget: a new integration test should add well under a second of wall time. If yours adds
more, time its suite and module filter and say why in the PR.

#### Optional local tools

- `cargo llvm-cov --workspace --all-features --html` writes a coverage report to
  `target/llvm-cov/html/`. Add `--summary-only` for a per-file table in the terminal.
- `cargo nextest` is not worth it here. Measured locally, it ran the suite slightly slower than
  `cargo test` (about 2.4 s against 2.1 s), because starting a process per test costs more than
  this suite's tests take. It also skips doctests, which `cargo test` runs.

### Linting & Formatting
- `cargo fmt` - Format code
- `cargo fmt --all -- --check` - Check formatting
- `cargo ui-fmt <file.rs>` - Format `ui!` blocks in Rust files
- `cargo rsx-fmt <file.rs>` - Format `rsx!` blocks in Rust files
- `./scripts/format-rust-with-macros <file.rs>` - Format `ui!` + `rsx!` blocks, then run `rustfmt`
- `cargo clippy` - Clippy (default features only; same as any bare subcommand)
- `cargo lint` or `cargo dev-clippy` - Full strict lint, same as CI (`--all-targets --all-features`, `-D warnings`)
- `cargo doc --open` - Generate docs

### CI Pipeline
```bash
cargo fetch
./scripts/check-format   # Every Format job check: formatting, generated files, repository rules
cargo check --workspace --all-targets --all-features
cargo clippy --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps
cargo test --workspace --all-features
cargo test --examples --all-features
cargo deny --all-features check licenses sources advisories bans
```

If `scripts/generate-node-kind-delegate-arms.py` fails, regenerate the checked-in
delegate block with `python3 scripts/generate-node-kind-delegate-arms.py --write`
and rerun the check.

### Visual baselines

`tests/visual_baseline.rs` compares rendered widget chrome against committed
reference images in `tests/ui-baselines/`. It fails when frame borders, focus
chrome, input placeholders/masking, or list selection change pixels.

When it fails, read the `*.diff.png` it names (unchanged pixels dimmed, changed
pixels magenta) and decide whether the change was intended. If it was, re-record
and **commit the updated images in the same PR**:

```bash
TUI_LIPAN_UPDATE_BASELINES=1 cargo test --all-features --test visual_baseline
```

Diff images are gitignored; only the baselines themselves are committed.
Comparison always uses the built-in bitmap font, never a system font, so results
are identical on CI and on any contributor's machine.

### CI environment notes

- CI runners have **no tty**. Library and test code paths must never query the
  host terminal. In particular, ratatui's `Terminal::resize` on a
  `Viewport::Fixed` terminal calls `backend.size()`, which asks the real tty
  even when the backend writes to an in-memory buffer - it fails with EAGAIN
  on CI. For in-memory scratch terminals, recreate the terminal with a new
  `Viewport::Fixed` instead of resizing (`Terminal::with_options` never
  touches the backend for fixed viewports). See `new_inline_commit_scratch`
  in `src/app/runner/render_service/inline.rs` and the guardrail test in
  `src/runtime.rs`.
- A test passing locally but failing only in CI usually means it depends on a
  real terminal, the filesystem layout, or wall-clock timing. Fix the
  dependency, don't loosen the assertion.

### Dependencies & advisories

- New dependencies must carry licenses on the `deny.toml` allowlist and pass
  `cargo deny --all-features check licenses sources advisories bans` (the
  exact CI invocation; `cargo install cargo-deny --locked` to run locally).
- The advisories check can start failing **without any code change** when a
  new RUSTSEC advisory is published. Resolution order: upgrade if a patched
  version exists; otherwise add an ignore entry to `deny.toml` **with a
  written reason** explaining why the vulnerable path is not reachable with
  untrusted input through tui-lipan's API (see the existing entries for the
  expected format). Remove ignores that no longer match any crate.

## Development Workflow

## Local tui-lipan RAG MCP

When working on tui-lipan code, examples, docs, widgets, feature flags, or
public APIs, use the `tui-lipan-rag` MCP server before relying on memory or
generic search:

- Use `tui_lipan_lookup_widget` and `tui_lipan_lookup_widget_defaults` before
  writing or changing widget builder code.
- Use `tui_lipan_lookup_example` for runnable example patterns and required
  feature flags.
- Use `tui_lipan_search` for broader framework questions across docs,
  examples, root guides, Cargo metadata, and generated references.
- Use `tui_lipan_read` after search/lookup when you need the full surrounding
  source section.

**After implementing features or making changes, ALWAYS run:**
```bash
./scripts/format-rust-with-macros <changed-rust-files>
cargo build          # Ensure everything compiles
cargo lint           # Full clippy (same as CI)
cargo fmt            # Format code
cargo test           # Run tests to verify nothing broke
./scripts/check-format  # Generated files and repository rules, same as CI
```

Use the helper script for changed Rust files before building or running examples so `ui!` and `rsx!` bodies are formatted in addition to normal Rust code.

This catches compilation errors, lint issues, and formatting problems before committing.

## Code Style

### Naming
- **Types/Traits**: `PascalCase` (e.g., `Component`, `ButtonVariant`)
- **Functions/Variables**: `snake_case` (e.g., `create_state`, `on_click`)
- **Enums**: `PascalCase` variants (e.g., `KeyCode::Char('c')`)
- **Properties**: Use `type Properties = ()` when no props are needed; use a typed props struct when they are

### Types
- **Strings**: Use `Arc<str>` for immutable shared strings (labels, titles)
- **Callbacks**: Use `Callback<T>` for events
- **Strong Typing**: Avoid `Any`, use enums for state/messages
- **Option**: Use `Option<T>` for optional properties with semantic meaning

### Imports
```rust
// Group: std first, then external, then crate
use std::sync::Arc;

use crate::callback::Callback;
use crate::style::{Style, Color};

// Examples/tests can use prelude
use crate::prelude::*;
```

### Error Handling
- Use `thiserror` for custom errors
- Use crate-wide `Result<T>` alias (`src/lib.rs`)
- Avoid `unwrap()`/`expect()` in library code

### Formatting
- Standard `rustfmt` (Edition 2024)
- Trailing commas in multi-line structs/enums
- Keep lines within 100 characters

## Component Pattern

```rust
impl Component for MyComponent {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _props: &Self::Properties) -> Self::State { 
        State::default() 
    }
    
    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update { 
        match msg {
            Msg::Increment => ctx.state.count += 1,
        }
        Update::render() // use Update::render_with_command(...) when update starts async work
    }
    
    fn view(&self, ctx: &Context<Self>) -> Element { 
        ui! {
            Button::new("Click")
                .on_click(ctx.link().callback(|_| Msg::Increment))
        }
    }
}
```

## Where to Work

- Public API: `src/lib.rs`, `src/prelude.rs`
- Helper crates live under `crates/`: `tui-lipan-macro` (`ui!`/`rsx!` and the formatters),
  `ghostty-vt-sys` (libghostty-vt FFI) and `ghostty-vt-src` (vendored source, generated by
  `scripts/package-ghostty-src.sh`, excluded from the workspace)
- New public app-author types (widgets, events, callback payloads, enums, helper
  constructors) must be considered for all export surfaces: defining module,
  `src/widgets/mod.rs`, crate root `src/lib.rs`, and curated `src/prelude.rs`
  when commonly used in app code. Verify direct imports like
  `use tui_lipan::NewType;` before finishing.
- Keep `ratatui`/`crossterm` isolated to `src/backend/` and `src/app/`
- Widgets: usually `src/widgets/<name>/`; small composites can live in `src/widgets/<name>.rs`
- Widget variant registry: `src/widget_manifest.rs` drives generated tag, dimensions, and layout-hash dispatch; add manual enum/render/reconcile wiring too
- Input/event behavior: keep dispatch thin; prefer `src/app/input/handlers/`, `src/app/input/mouse/`, `src/app/runner/mouse_clicks.rs`, and `src/app/runner/drag.rs`

## Documentation

The docs are split into focused files. **Update the right file.**

### Doc map

| Change type | File(s) to update |
|-------------|------------------|
| New widget or widget prop change | `docs/widgets/<category>.md` + `docs/widgets/index.md` |
| New feature flag | `docs/quick-start.md` (feature table) + `README.md` (features table) |
| New callback or event type | `docs/events.md` |
| New enum variant or type change | `docs/enums.md` |
| TextEditor / TextInput changes | `docs/text-editing.md` |
| `clipboard` feature behaviour | `docs/clipboard.md` |
| Component lifecycle / Context API | `docs/components.md` |
| Focus / key bubbling | `docs/focus.md` |
| Keybindings / keymap / chords (`tui_lipan::input`) | `docs/keybindings.md` |
| Style / Color / Theme / Length | `docs/styling.md` |
| `ui!` / `rsx!` macros / constructor keys | `docs/macros.md` |
| Inline viewport mode | `docs/inline-mode.md` |
| New pattern or anti-pattern | `docs/patterns.md` |
| Application performance guidance | `docs/perf.md` |
| Host API (`tui_lipan::host`) | `docs/hosting.md` |
| Runtime architecture or module-level design | `docs/DESIGN.md` |
| Snapshot / visual testing / control channel | `docs/testing.md` |
| Adding a new widget (contributor) | `docs/widget-authoring.md` (checklist + wiring guide) |

### File overview

```
docs/tutorial.md          End-to-end tutorial: build a complete multi-panel app
docs/quick-start.md       Import map, feature flags, minimal example, App config
docs/macros.md            ui! and rsx! macro reference
docs/components.md        Component lifecycle, update(), commands, async
docs/testing.md           Snapshot / visual testing, recordings, control channel, baselines
docs/text-editing.md      TextEditor, TextInput, undo/redo, widget integration
docs/events.md            Event/callback types for all widgets (payload structs)
docs/enums.md             Enum & type reference (all variants with defaults)
docs/perf.md              App performance, update scope, DevTools, tracing, benchmarks
docs/styling.md           Style, Color, Length, Padding, themes, contrast
docs/web-backend.md       Browser/WASM backend
docs/hosting.md           Hosting an app outside a terminal (tui_lipan::host)
docs/focus.md             Focus traversal, programmatic focus, key bubbling
docs/keybindings.md       keymap.conf, chord API, TextArea newline keys
docs/clipboard.md         Clipboard config, image clipboard
docs/inline-mode.md       Inline viewport mode
docs/external-programs.md terminal_handoff, UI-thread Command::on_ui_thread, request_full_repaint
docs/error-handling.md    Error handling policy (panics vs Error variants)
docs/DESIGN.md            Architecture and runtime internals
docs/patterns.md          Common patterns + anti-patterns
docs/examples.md          Complete example catalog
docs/widget-authoring.md  Contributor guide: how to add a new widget end-to-end
docs/widgets/index.md     Widget category listing
docs/widgets/layout.md    VStack, HStack, ZStack, Frame, Grid, ScrollView, …
docs/widgets/display.md   Text, AsciiCanvas, BigText, Image, Sparkline, Chart
docs/widgets/input.md     Button, Input, TextArea, Checkbox, Radio, Slider, …
docs/widgets/data.md      List, Table, Tree, FileTree, LogView
docs/widgets/feedback.md  ProgressBar, Spinner, StatusBar, Badge, Breadcrumb
docs/widgets/overlays.md  Modal, Toast, Popover, Tooltip, Accordion, SearchPalette
docs/widgets/tabs.md      Tabs, DraggableTabBar
docs/widgets/terminal.md  ManagedTerminal, Terminal, TerminalPty, TerminalScreen
```

### Rules

- **Adding a widget?** Add it to `docs/widgets/<category>.md` with a typed props table, then add a row to `docs/widgets/index.md`.
- **Removing or renaming a prop?** Find and update the props table in the relevant `docs/widgets/*.md`. Check `docs/patterns.md` for code examples that use the old name.
- **Changing the feature flag set?** Update `docs/quick-start.md` (feature table) and `README.md` (features table).
- **Adding a new pattern?** Add it to `docs/patterns.md`.

## Commit Practices

Use conventional commits:
- `feat:`, `fix:`, `docs:`, `refactor:`, `test:`, `style:`, `perf:`, `chore:`
- Imperative mood: "feat: Add button widget" not "Added"
- Keep under 72 characters, no period at end

Breaking changes:
- Mark every breaking change with `!` after the type or scope:
  `fix(syntect)!: color tokens by their role`.
- Add a `### Breaking changes` section saying what breaks and how to migrate. It goes
  in the PR Summary, or in the commit body when there is no PR. A `!` title without
  it fails the `PR description` check, and release notes list the section under
  Compatibility.

Sign-off and identity:
- Every commit needs a DCO sign-off: `git commit -s` (see
  [`CONTRIBUTING.md`](CONTRIBUTING.md) for what the sign-off means and how to
  fix a missed one).
- Your commit email is public forever - in every clone, mirror, and archive of
  this repository. Use an address you are comfortable exposing; GitHub's
  `<user>@users.noreply.github.com` address works fine and still credits your
  profile. Whatever you pick, use the same identity for authorship and the
  `Signed-off-by` line.
- AI-assisted contributions are welcome - this framework is substantially
  built with agent assistance. You remain the author of record: review what
  you submit, and remember your sign-off attests that you have the right to
  contribute it under MPL-2.0. Extra attribution trailers beyond
  `Signed-off-by` are unnecessary.

## Pull Requests

PRs are **squash-merged**, so the **PR title becomes the squashed commit
subject** on `main`. The title must therefore be a valid Conventional Commit,
following the same rules as [Commit Practices](#commit-practices):

- `<type>(<optional scope>): <imperative summary>`, `<= 72` chars, no trailing period
- Types: `feat`, `fix`, `docs`, `refactor`, `test`, `style`, `perf`, `chore`,
  `ci`, `release`
- Examples: `fix(scroll_view): clip last row on odd content height`,
  `feat(modal): add max_height + reserve_max_height`

Other expectations:
- One logical change per PR - keep unrelated refactors out.
- The PR body follows [`.github/PULL_REQUEST_TEMPLATE.md`](.github/PULL_REQUEST_TEMPLATE.md);
  work through its checklist (which mirrors `CONTRIBUTING.md`) before requesting review.
- Keep the `## Summary` heading: release notes are written from it, and the `PR description`
  check fails without it on `feat`, `fix`, `perf`, and `!` titles.
- Follow the breaking change rules in [Commit Practices](#commit-practices).
- Individual commits inside the PR should also be conventional, but the **title**
  is what ships to history - get that one right.

## Releases (maintainers)

Releases are tag-driven. `python3 scripts/bump_version.py X.Y.Z --commit` bumps
both crate versions, the root macro dependency, and (on a series bump) the
install snippets, then creates the signed-off `release: vX.Y.Z` commit and tag;
push them with `git push origin main vX.Y.Z`. `.github/workflows/release.yml` verifies the versions
and test suite while the `/changelog` command has Rosie write notes from each
PR Summary since the previous published release. Generated notes
are validated, including that they link every user-facing PR and list every breaking
one under Compatibility, and must succeed before either crate can publish through
crates.io Trusted Publishing. The same frozen notes become the GitHub Release body.
After a successful release, `.github/workflows/website.yml` moves the `website`
branch (which Cloudflare Pages deploys as docs.tui-lipan.dev) to the new tag. Run
it by hand with `commits` to publish `docs/`/`README.md`-only fixes early.
