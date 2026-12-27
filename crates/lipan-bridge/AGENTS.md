# lipan-bridge

- Keep [Rust views and events](src/view.rs), [Python](python/lipan/__init__.py),
  [Node](node/lipan.mjs) and [TypeScript declarations](node/lipan.d.mts)
  in sync with the [builder reference](README.md#builders-and-events).
- Keep the package version identical across [Cargo.toml](Cargo.toml),
  [python/pyproject.toml](python/pyproject.toml), [python/lipan/__init__.py](python/lipan/__init__.py),
  [node/package.json](node/package.json) and [node/lipan.mjs](node/lipan.mjs).
  Verify with `python3 scripts/build-artifacts.py --check-versions`.
- Keep control IDs stable across reorders. Dispatch each event to the handler
  from the latest view, even when a new view reuses an ID.
- Reserve the launched component's stdin and stdout for JSON. Send diagnostics
  to stderr and keep payloads private. Masked input values travel over the pipe.
- Share validation and widget construction between [terminal](src/main.rs)
  and [offscreen](src/offscreen.rs) sessions. Derive offscreen bounds and
  focus from the committed semantic tree.

Run `cargo test -p lipan-bridge` for the Rust protocol. For binding changes,
[build the matching binary and set the environment](README.md#try-it), then
run the [client checks](README.md#verify), including the Unix PTY tests.
Cargo alone skips the language clients.
