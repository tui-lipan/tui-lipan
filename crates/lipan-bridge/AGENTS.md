# lipan-bridge

- Keep [Rust views and events](src/view.rs), [embed runtime](src/embed/mod.rs),
  [Python](python/lipan/__init__.py), [Node](node/lipan.mjs) and
  [TypeScript declarations](node/lipan.d.mts) in sync with the
  [builder reference](README.md#builders-and-events) and
  [embed guide](README.md#embed-in-an-app).
- `lipan_bridge::clients` embeds [node/lipan.mjs](node/lipan.mjs),
  [node/lipan.d.mts](node/lipan.d.mts) and [python/lipan/__init__.py](python/lipan/__init__.py)
  via `include_str!`. Keep those files self-contained with standard-library
  dependencies only.
- Keep the package version identical across [Cargo.toml](Cargo.toml),
  [python/pyproject.toml](python/pyproject.toml), [python/lipan/__init__.py](python/lipan/__init__.py),
  [node/package.json](node/package.json) and [node/lipan.mjs](node/lipan.mjs).
  Verify with `python3 scripts/build-artifacts.py --check-versions`.
  Standalone `run` and `offscreen` require matching package versions; embedded
  mode (`connect()`) checks only the wire `protocol` version (`1`).
- Keep control IDs stable across reorders. Dispatch each event to the handler
  from the latest view, even when a new view reuses an ID. In embedded mode,
  scope automation IDs and keys by surface (`<surface>/<id>`) and preserve
  optimistic local edits until `view.ack` catches up.
- Never block the UI thread in `ExtensionProcess::send`, `ExtensionProcess::drop`,
  or `RemoteSurface`. Keep all queues bounded, coalesce per-surface views, and
  enforce the 1 MiB line cap, 2 KiB stderr line truncation, 10 s `ready` timeout
  and 200 msg/s sustained flood stop.
- Reserve the launched component's stdin and stdout for JSON. Send diagnostics
  to stderr (redirecting `console.log` / `print` in embedded mode) and keep
  payloads private. Masked input values travel over the pipe.
- Share validation and widget construction across [terminal](src/cli.rs),
  [offscreen](src/offscreen.rs) and [embedded](src/embed/surface.rs) surfaces.
  Derive offscreen bounds and focus from the committed semantic tree.

Run `cargo test -p lipan-bridge` for the Rust protocol and embed runtime. For
binding changes, [build the matching binary and set the environment](README.md#try-it),
then run the [client checks](README.md#verify), including the Unix PTY tests.
Cargo alone skips the language clients.
