# Performance checks

The [regression gate](perf.md#regression-gate) covers whole interactions. These checks cover work that
must not grow with document or collection size.

## Editor

The Web examples job measures two native editor actions with the Linux test
profile and `syntax-syntect`. It reuses the native build from the preceding
syntax tests. The job summary lists median bytes requested and elapsed
microseconds per action. Run the same check locally from the repository root.

```sh
./scripts/check-editor-work             # Measure the working tree
./scripts/check-editor-work origin/main # Compare with a local Git revision
```

The benchmark mounts a `TextArea` in an 80 × 24 `TestBackend`. One case changes
a comment in the middle of 512 lines of Rust. Each revision has unique text,
so a whole-document cache cannot mask repeated tokenization. The other moves
the caret between hard line ends in a wrapped document with 1,024 paragraphs.
Each destination leaves space for a caret on the last visual row.

Each case mounts once, dispatches one warm-up update, then measures nine
updates. Measurements include component dispatch, view construction, layout
and reconciliation. The harness prepares each revision outside the measured
window and checks the final text with an offscreen capture after sampling.

On pull requests the script runs the candidate's benchmark against both
the merge commit and its base parent. It copies the candidate lockfile to
the temporary base checkout. Cargo resolves any dependencies that differ.
A separate build directory under `target/editor-base` keeps the two builds
isolated. Keep the fixture compatible with both revisions when changing
APIs. A build or capture failure fails the check. Pushes and manual runs
report the current values without a comparison.

The check fails if either median exceeds **three times** the base's requested
bytes. This targets large regressions such as re-highlighting a file on every
edit or rebuilding every wrapped row on each move. Small changes can accumulate
across PRs. The benchmark counts Rust allocation requests including the full
new size of reallocations. It excludes direct native allocations and does
not measure retained memory. Timing is diagnostic only. Use release builds
and the Criterion benchmarks in `benches/text_area_reconcile.rs` to investigate
latency.

## Large collections

The same job checks that an update to a large collection costs no more than one
to a small collection. Run it locally:

```sh
cargo test --bench collection_work --no-default-features -- --nocapture
```

Each case mounts 2,000 and 32,000 rows in the same viewport, then appends a log
line, edits a tree branch, moves a table selection or scrolls a table that loads
on demand. The check fails if the larger collection requests more than twice the
bytes per update. It needs no base revision. Timing is diagnostic only.
