<!--
PR titles land in main's history: PRs are squash-merged, so the title becomes
the squashed commit subject. Make the title a valid Conventional Commit:

  <type>(<optional scope>): <imperative summary>   (<= 72 chars, no trailing period)

  types: feat, fix, docs, refactor, test, style, perf, chore, ci, release
  examples:
    fix(scroll_view): clip last row on odd content height
    feat(modal): add max_height + reserve_max_height

Release notes are written from the Summary, and the PR description check fails without one on
feat, fix, perf, and `!` titles. Put breaking changes under `### Breaking changes` in the Summary,
with concrete migration steps. A `!` title requires that section.
For a break, explain why an additive change falls short and name the planned
migration batch or the reason this cannot wait. See Planning compatible releases
in CONTRIBUTING.md.
-->

## Summary

<!-- What does this change and why? One or two sentences is fine. -->

## Checklist

Mirrors `CONTRIBUTING.md` (single source of truth). Run before requesting review:

- [ ] `./scripts/check-format` passes (everything the CI Format job checks)
- [ ] `cargo clippy --workspace --all-targets --all-features -- -D warnings` passes
- [ ] `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --all-features --no-deps` passes
- [ ] `cargo test --workspace --all-features` passes
- [ ] User-visible and breaking changes are explained, with migration steps where needed
- [ ] Docs in `docs/` updated if behavior or public API changed
- [ ] New widget? All steps in `docs/widget-authoring.md` are complete
- [ ] Every commit is signed off (`git commit -s`, DCO)

## Notes for reviewers

<!-- Screenshots/GIFs for UI changes, tricky areas, follow-ups. Optional. -->
