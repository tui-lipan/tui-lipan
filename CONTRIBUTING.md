# Contributing to tui-lipan

Thanks for considering a contribution! This document covers what you need to
know to land a PR.

## Quick checklist

Before opening a PR:

- [ ] `./scripts/check-format` passes (everything the CI Format job checks: Rust and
      macro-body formatting, generated files, and repository rules)
- [ ] `cargo clippy --workspace --all-targets --all-features -- -D warnings` passes
- [ ] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps` passes
      (catches broken intra-doc links, which the other lints do not)
- [ ] `cargo test --workspace --all-features` passes
- [ ] `./scripts/check-cli` passes if you changed `lipan-cli`, its starter or the agent guides
      (see [Agent workflow](#agent-workflow))
- [ ] The PR summary calls out user-visible and breaking changes with migration steps
- [ ] Docs in `docs/` are updated if the behavior or API surface changed
- [ ] If you added a new widget, all checklist steps in
      [`docs/widget-authoring.md`](docs/widget-authoring.md) are completed
- [ ] If `tests/visual_baseline.rs` failed, the rendering change was intended and
      the re-recorded images in `tests/ui-baselines/` are committed
      (see [Visual baselines](#visual-baselines))

Opening the PR fills in [`.github/PULL_REQUEST_TEMPLATE.md`](.github/PULL_REQUEST_TEMPLATE.md)
automatically - keep its checklist.

### Documentation-only pull requests

For prose and docs site changes, CI runs `./scripts/check-format --docs-only`
and skips the Rust jobs. The docs site build, DCO and PR description checks
keep their usual triggers. [Path selection](scripts/ci_scope.py) keeps full
CI for Markdown used by Rust or by the [agent workflow](#agent-workflow), including widget
guides and crate READMEs.
Mixed changes, pushes to `main` and manual CI runs also get the full suite.

## Agent workflow

Coding agents follow [the agent guide](docs/agents.md) and
[the starter checks](docs/agent-checks.md) literally, so CI does too. On Linux, run
the same job locally with

```bash
./scripts/check-cli
```

It builds `lipan` and takes a few minutes the first time. `./scripts/check-cli debug`
runs only `scripts/check-debug.py`. The scripts use private directories and share
[cli_smoke.py](scripts/cli_smoke.py). The full run is only checked on Linux. Some
process checks read `/proc`, so do not expect it to pass on macOS.

`check-agent-workflow.py` creates an app with `lipan new --agent` and runs the
`sh` blocks of both pages word for word. It rejects blocks in other shells or
without a language. When you add a block or change what a command prints, update
what the script expects in the same commit.

## Visual baselines

`tests/visual_baseline.rs` renders core widget chrome - frame borders and
headers, focus chrome, input placeholders and masking, list selection - and
compares it against committed reference images in `tests/ui-baselines/`. It
exists so a refactor that quietly moves a border or drops a focus highlight fails
in CI instead of shipping.

A failure is not automatically a bug. Read the `*.diff.png` path named in the
failure message: unchanged pixels are dimmed, changed pixels are magenta, so what
moved is obvious. Then decide.

- **The change was intended** (you restyled a widget): re-record and commit the
  updated images in the same PR.

  ```bash
  TUI_LIPAN_UPDATE_BASELINES=1 cargo test --all-features --test visual_baseline
  ```

- **The change was not intended**: you found a rendering regression. Fix it
  rather than updating the baseline.

Diff images are gitignored; only the baselines themselves are committed.
Comparison always uses the crate's built-in bitmap font rather than a system
font, so results are identical on CI and on every contributor's machine - a
baseline never fails because of which fonts you have installed.

## Pull request titles

PRs are **squash-merged**, so the PR title becomes the commit subject on `main`.
Give it a Conventional Commit title - same format as commits (see below):
`<type>(<optional scope>): <imperative summary>`, `<= 72` chars, no trailing
period. For example: `fix(scroll_view): clip last row on odd content height`.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org/): a `<type>`
(`feat`, `fix`, `docs`, `refactor`, `test`, `style`, `perf`, `chore`, `ci`,
`release`) with an optional scope, an imperative summary, `<= 72` chars, and no
trailing period. Explain breaking changes and their migration steps in the PR
summary and relevant documentation.

## Toolchain

- **MSRV:** Rust 1.96 (`edition = "2024"`)
- Stable toolchain is expected for all CI jobs except the `MSRV` and
  `MSRV (Windows)` jobs, which run `cargo check --workspace --all-targets
  --all-features` on the pinned MSRV on Linux and Windows, plus the web job's
  wasm `--lib` checks

The MSRV is a deliberate floor, not an accident of the dependency graph: the
crate uses language features and std APIs stabilized up to 1.96, such as
`cfg_select!`, `std::assert_matches!`, `str::floor_char_boundary`/
`ceil_char_boundary`, and the infallible atomic `update`. Raise it only when a
newer API is worth the cost to downstream users, not for minor convenience.
When bumping it, change `rust-version` in both `Cargo.toml` and
`crates/tui-lipan-macro/Cargo.toml`, the toolchain pinned by both MSRV jobs in
`.github/workflows/ci.yml`, the README MSRV badge, and this section in the
same PR, and run CI-strength clippy on the new toolchain so newly MSRV-gated
lints surface.

## Local development

```bash
# Format
cargo fmt --all
./scripts/format-rust-with-macros src/ examples/ tests/ benches/ crates/tui-lipan-macro/

# Everything the CI Format job checks
./scripts/check-format

# Lint
cargo clippy --workspace --all-targets --all-features -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps

# Test
cargo test --workspace --all-features

# Run an example
cargo run --example showcase
cargo run --example image --features image
cargo run --example markdown_hub --features markdown
```

To run `./scripts/check-format` before every push and sign off commits automatically, enable the
tracked hooks once per clone:

```bash
git config core.hooksPath .githooks
```

For faster iteration on examples without paying full release-build costs:

```bash
cargo run --profile dev-fast --example scroll_view_opencode_repro \
    --features "markdown diff-view syntax-syntect"
```

### Widget guide examples

Run `python3 scripts/check-widget-snippets.py` for the six guides listed in
`GUIDES`, or pass a guide path to check a single file. Each Rust block gets
`use tui_lipan::prelude::*;` in an isolated function. Import any other types
explicitly. A plain `rust` fence uses default features. Add the required
features to its opening line, for example `rust features=markdown,image`.

If a fragment depends on surrounding application state, put
`// Fragment. See examples/showcase.rs.` on the first line of the block,
substituting the relevant example name. CI type-checks that example with its
Cargo features. The fragment itself is excluded. Prefer complete snippets
whenever the example can stand alone. Use a `text` fence for event diagrams
or field listings.

## Planning compatible releases

Keep `main` ready for a patch release. Prefer a new builder or an opt-in
behavior when existing calls can keep working. If an incompatible change is
necessary, explain the user problem, why an additive API falls short and how
an application migrates. Keep those changes on branches until maintainers
can review and ship them together in the next minor series. Leave unrelated
fixes free to ship as patches in the meantime.

Before merging that batch, try the migration against a consuming app and
record which call sites or behaviors changed. Review the combined migration
steps and coordinate releases of crates that expose framework types. If a
correctness fix needs an immediate break, document why it cannot wait.

## Release notes

[GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases) is the
canonical changelog. The repository intentionally has no `CHANGELOG.md` and
does not use per-PR note fragments.

The `/changelog` command is the source of truth for release-note structure.
Rosie writes the prose from each PR Summary. Keep titles and summaries useful:

- Keep PR titles specific and use a Conventional Commit type that matches the
  primary user-visible effect.
- Put the user-visible effect in the Summary: what broke or changed, and what
  happens now. Name APIs, defaults, feature flags, MSRV changes, and migration
  steps there so the notes can repeat them.
- Give a concrete replacement or migration step for every breaking change, under
  a `### Breaking changes` heading in the Summary. A `!` title requires it.
- Update app-author documentation and examples in the same PR.

Internal refactors, tests, formatting, CI, and documentation-only commits are
excluded from release notes.

Release preparation reads squash commits. Editing a merged PR leaves that input
unchanged. If measurements arrive later, include a `### Performance for #123`
subsection under `## Summary` in a documentation-only or CI-only follow-up PR.
Replace `123` with the original PR number. Give the baseline, workload, platform
and measured result. The latest such subsection in the same release range
supplements the original change without adding a separate release entry.

The `PR description` check enforces the title and Summary while the PR can still
be edited, since squash merging copies both into history. At release time, the
notes must link every user-facing PR and list every breaking one under
Compatibility, or the release stops before anything publishes.

## Adding a new widget

Start with a composite widget whenever the UI can be expressed using existing
primitives. New primitive widgets are framework-maintainer work and should meet
the acceptance criteria in [`docs/widget-authoring.md`](docs/widget-authoring.md):
they need custom measurement, node state, rendering, hit testing, or scrollbar
regions; fit the curated built-in set; and cannot be cleanly expressed as a
composite.

The full primitive checklist (which files to touch, in which order) lives in
[`docs/widget-authoring.md`](docs/widget-authoring.md). Skipping any step will
cause a non-obvious panic or render glitch - every match arm in the dispatch
chain is exhaustive.

New public event structs follow the construction rule in
[`docs/widget-authoring.md`](docs/widget-authoring.md#event-struct-construction): framework-produced
callback payloads are `#[non_exhaustive]`; app-built inputs such as `KeyEvent` stay constructible.

After implementation:

1. Add a runnable example in `examples/<widget_name>.rs`.
2. Add a per-widget doc page or section in `docs/widgets/`.
3. If the widget is feature-gated, register the example in `Cargo.toml`
   under `[[example]]` with `required-features`.

## Releasing (maintainers)

At each release, remove shipped items from [ROADMAP.md](ROADMAP.md).
Keep migration steps and completed work in [GitHub Releases](https://github.com/tui-lipan/tui-lipan/releases).

[lipan-render](https://github.com/tui-lipan/lipan-render) and
[lipan-vt](https://github.com/tui-lipan/lipan-vt) release independently.
Pin the exact published version in Cargo.toml. Use a local Cargo patch in
a scratch workspace when testing a candidate before publication.

The release workflow publishes the macro, the framework and the companions
`lipan-media`, `lipan-game`, `lipan-bridge` and `lipan-cli`. Companions expose
framework types, so all six share one version. The Python and Node clients of
`lipan-bridge` carry it too, but the workflow publishes only the crate. See its
[release procedure](crates/lipan-bridge/README.md#release-procedure) for the rest.

Trusted Publishing cannot create a crate. Before the first release with a new
companion, publish it by hand with `cargo publish -p <crate>` and an API token,
then add this repository's `release.yml` workflow and `release` environment as
its trusted publisher on crates.io. `--check-published` fails until the name exists.

Release additions and fixes as a patch (`0.62.0` → `0.62.1`). Start a new series
(`0.63.0`) only for a [planned breaking change](#planning-compatible-releases). Cargo treats each `0.x` series as incompatible, so
tui-lipan-desktop and every other crate that exposes tui-lipan types must release
again for each one. `bump_version.py` enforces this. It looks for breaking PRs since the
last release and compares the public API with
[cargo-semver-checks](https://github.com/obi1kenobi/cargo-semver-checks), which you
install once with `cargo install cargo-semver-checks --locked`. That tool does not
see changed behavior, macros or the CLI, so mark those breaks in the PR title.
Pass `--allow-minor` for a break that no PR was marked for. The release workflow checks again
that a patch breaks nothing before it publishes.

1. Keep `OPENAI_API_KEY` configured in the protected `release`
   environment. Rosie uses `openai/gpt-6-luna`; OpenCode receives no
   GitHub or crates.io publication token.
2. From a clean, up-to-date `main`, run
   `python3 scripts/bump_version.py X.Y.Z --commit`. It bumps the framework,
   macro and companion crate versions, the root `tui-lipan-macro` dependency
   and each companion's `tui-lipan` requirement, rewrites the documented install
   snippets when the release series changes, runs `cargo check --workspace`,
   and creates the signed-off `release: vX.Y.Z` commit and `vX.Y.Z` tag. It
   stops first if a path dependency or companion name is not on crates.io;
   `--check-published` runs that check alone, and the release workflow repeats
   it before publishing. Use `--dry-run` to preview, or omit `--commit` to
   review the diff before committing by hand.
3. Run `python3 -m unittest scripts.test_release_notes scripts.test_bump_version`
   with the normal formatting, lint, documentation, and test checks.
4. Push the commit and tag: `git push origin main vX.Y.Z`.
5. `.github/workflows/release.yml` resolves the previous published Release and
   the new tag to exact commits, proves ancestry, and gives Rosie every
   candidate commit subject, summary, and changed path. Rosie writes `Added`,
   `Changed`, `Fixed`, `Compatibility`, and `Security` sections from those
   summaries.
6. The workflow validates and freezes the generated Markdown as an artifact.
   Note generation is a hard gate: a missing key, model failure, permission
   failure, or invalid output stops publication.
7. After verification and note generation succeed, Trusted Publishing
   publishes `tui-lipan-macro`, `tui-lipan` and then the companions, waiting
   for each to reach the crates.io index. Rerun a failed job to continue where
   it stopped. The workflow creates the GitHub Release from the same frozen notes.
8. Once the release workflow succeeds, `.github/workflows/website.yml` moves
   the `website` branch to the new tag, and Cloudflare Pages redeploys
   docs.tui-lipan.dev from it. The docs site therefore describes the latest
   release, not `main`. To publish documentation fixes before the next
   release, run the Website workflow by hand with `commits` set to the
   documentation commits from `main` (or a range such as `vX.Y.Z..<commit>`);
   each must touch only `docs/` or `README.md`.

## Filing issues

Bug reports - please include:
- `tui-lipan` version + enabled features
- Terminal emulator and OS
- Minimal reproducer (a small `#[example]` is ideal)

Feature requests - please include:
- The use case (what app you're building, what's blocked)
- A sketch of the API you'd want, even rough

## License and the DCO

tui-lipan is licensed under **MPL-2.0** (see [LICENSE](LICENSE)). Commercial
support and services are also available - see [COMMERCIAL.md](COMMERCIAL.md).

Contributions follow **inbound = outbound**: unless you state otherwise, any
contribution you intentionally submit for inclusion is licensed under the same
**MPL-2.0** as the project, with no additional terms. You retain the copyright
in your contributions - tui-lipan does **not** ask you to assign copyright or
sign a CLA.

Instead, we use the [Developer Certificate of Origin](https://developercertificate.org/)
(DCO): a lightweight, one-line attestation that you wrote the change (or
otherwise have the right to submit it) and agree to license it under MPL-2.0.
Sign off each commit by adding a `Signed-off-by` trailer:

```bash
git commit -s -m "fix(scroll_view): clip last row on odd content height"
```

This appends a line like:

```
Signed-off-by: Your Name <you@example.com>
```

The name and email must be real and match your Git identity. If you forget,
`git commit --amend -s` (or `git rebase --signoff` for a series) adds it.

> **Why DCO over a CLA?** A CLA would let the project relicense your code under
> proprietary terms later. We deliberately don't want that power: keeping
> everything under MPL-2.0 (inbound = outbound) is a promise that the framework
> stays open and cannot be quietly closed. The DCO gives us a clean provenance
> record without taking any extra rights from you.
