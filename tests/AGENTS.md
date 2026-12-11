# Tests

## Choose coverage

- Name a production defect worth fixing. Inspect the path and existing assertions first.
  Strengthen the smallest test that observes it. Report existing coverage if sufficient.
- Assert observable behavior independently of the implementation. Use `TestBackend` for
  interactions across input, layout or rendering. Use snapshots for combined output.
  Control time and wait for events in async tests.
- Consider public contracts, lifecycle and command ordering, focus, accessibility, input
  routing, layout, host protocols, platform differences and documented resource limits.
  Reproduce narrow widths, Unicode boundaries or event ordering when they cause the defect.
- Skip trivial forwarding, compiler guarantees, mock behavior and incidental wording.
  Where practical, confirm a regression fails for the intended reason before the fix.
  Before removing a case, identify the surviving assertion or explain why the risk is gone.
  Look up the original regression if its purpose is unclear.

## Integration suites

Put a case under `tests/suites/<suite>/` and register its module in `tests/<suite>_suite.rs`.
Use a standalone binary only for isolation of process-wide environment, real terminal state,
nested Cargo locking or asynchronous global state.

| Suite | Run one case |
| --- | --- |
| Widget behavior | `cargo test --test widget_behavior_suite <module>::<test>` |
| Rendering | `cargo test --test snapshot_suite <module>::<test>` |
| API contracts | `cargo test --test contracts_suite <module>::<test>` |

For visual baseline failures, inspect the named diff and follow
[Visual baselines](../CONTRIBUTING.md#visual-baselines). Commit intended PNG changes
with the implementation. For capture APIs see [Testing](../docs/testing.md).

## Keep tests fast

Aim well below one second of added wall time per integration case. If slower, time
the suite and module filter and explain the cost in the PR. Avoid sleeps and subprocesses.

For downstream compile-fail contracts follow `assert_probe_crate_fails_to_compile`
in [inline_api_contract.rs](inline_api_contract.rs).

- Reuse a stable `CARGO_TARGET_DIR` under `target/`. A fresh directory rebuilds the
  entire dependency graph. Cap `CARGO_BUILD_JOBS` because nested Cargo runs can
  otherwise each claim every core.
- Rewrite generated fixture files only when their contents change to preserve Cargo's cache.
- Check the cache with a negative control. Deliberately break an assertion, verify the
  expected failure, then restore it.
