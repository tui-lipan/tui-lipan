# In-process hot reload prototype

Research note for the [roadmap](../../ROADMAP.md#exploring) item exploring
in-process hot reload beyond [native rebuild and restore](../quick-start.md#reload-a-running-app).

The runnable prototype lives in
[`examples/in_process_hot_reload/`](../../examples/in_process_hot_reload/main.rs),
with its starter view description at
[`examples/assets/in_process_hot_reload.json`](../../examples/assets/in_process_hot_reload.json)
and focused tests in
[`tests/suites/widget_behavior/in_process_hot_reload.rs`](../../tests/suites/widget_behavior/in_process_hot_reload.rs).

## Question

`lipan dev` already reloads arbitrary Rust edits by compiling in the background
and restoring serialized component state in a replacement process. That gives
full Rust expressiveness and memory safety, but pays Cargo compile/link time and
a process boundary on every save.

This experiment tests a complementary, 100% safe alternative
(`#![forbid(unsafe_code)]`, no dynamic linking): keep a native stateful
`Component` running in the **same PID**, move mutable visual and structural
configuration into an external versioned JSON view description, and reload it
in-process on save while preserving focus, `ItemId` selection, `TextInput`
cursor/anchor state, and typed Rust data.

## Prototype architecture

No global runner changes or new dependencies were needed. The prototype builds
entirely on existing `tui-lipan` primitives:

1. **Typed native state vs. declarative view spec.**
   `HotReloadLab` owns strongly typed Rust state (`Vec<TaskItem>`, `ItemId`
   selection, `TextInput` draft with cursor and selection anchor, filter
   boolean, interaction counter, and process PID). The external JSON file
   (`ViewSpec`, `schema_version = 1`) controls theme preset and color
   overrides, panel orientation (`horizontal` / `vertical`), panel order
   (`swap_panels`), flex weights, padding/gap, border style, button variant,
   row density, labels, visibility toggles, and control slot order.
2. **Immediate wakeups without starving the command pool.**
   `init()` spawns a dedicated watcher thread (`hot-reload-spec-watch`) from a
   short-lived `Command` instead of blocking a worker in the global
   `TaskExecutor` pool. With `--features file-tree-watch`, it watches the spec
   file's parent directory via `notify` so atomic temp-file + `rename` saves
   trigger reliably even when the inode changes. Under default features it falls
   back to a lightweight `std::fs` poller. Sending `Msg::Watch(...)` over
   `CommandLink` wakes the native `App` event loop immediately via
   `CommandWake`, while keeping automation idle between saves.
3. **Startup race elimination.**
   Immediately after subscribing to the directory (or starting the poll loop),
   the watcher compares the file on disk against the content hash loaded during
   `init()` and emits `WatchUpdate::Ready`. Edits saved during startup are
   picked up without blind readiness sleeps.
4. **Graceful handling of transient and invalid edits.**
   - `ViewSpec` uses `#[serde(deny_unknown_fields)]`, checks `schema_version`,
     validates numeric bounds and duplicate control slots, and verifies ASCII
     hex colors before slicing (rejecting malformed non-ASCII strings such as
     `#éa` without panicking).
   - Trailing-edge debounce (default `15 ms`, configurable via `--debounce-ms`)
     coalesces editor save bursts.
   - Missing files (`NotFound`), whitespace-only files, and EOF-truncated JSON
     during in-place writes are treated as transient for a grace window
     (`150 ms` by default) and retried before reporting an error.
   - Persistent syntax or validation errors keep the last valid `ViewSpec`
     active, increment a rejection counter, show a non-destructive inline banner
     and toast, leave the app interactive, and clear automatically on the next
     valid save.
5. **State and focus continuity across structural mutations.**
   Every interactive widget carries a stable `.key(...)` (separate from its
   `.automation_id(...)`), list selection uses `ItemId` (`selected_id` /
   `on_select_id`), and text editing uses `Input::bound(&ctx.state.draft)`.
   Flipping layout orientation, swapping panels, and reordering control slots
   keep focus, cursor, selection anchor, and selected task intact.

## Running and measuring

```bash
# Interactive run with OS filesystem notifications
cargo run --example in_process_hot_reload --features file-tree-watch

# Portable default-features run (polling fallback)
cargo run --example in_process_hot_reload

# Reproducible offscreen save-to-paint measurement (private temp file)
cargo run --example in_process_hot_reload --features file-tree-watch -- --measure 30 --debounce-ms 0
cargo run --example in_process_hot_reload --features file-tree-watch -- --measure 30 --debounce-ms 15
```

### Measured timings

Recorded on Linux x86_64 in the `dev` profile (`debug = 0`), `120x30` viewport,
`notify` backend, `30` atomic saves mutating title, theme preset, orientation,
panel order, border style, button variant, and control order while asserting
unchanged PID, focus key, `ItemId` selection, and `TextInput` text/cursor/anchor.

All `--measure` rows time **offscreen `TestBackend`** execution ending *after*
`capture_frame()` paints the cell buffer (excluding terminal ANSI diff writing,
PTY I/O, and terminal emulator rasterization).

| Metric (offscreen `TestBackend`, 120×30, N=30) | `debounce=0ms` median | `debounce=0ms` p95 | `debounce=15ms` median | `debounce=15ms` p95 |
|---|---:|---:|---:|---:|
| Save → `notify` → read → parse/validate → layout → offscreen paint | 1.71 ms | 1.81 ms | 16.81 ms | 17.12 ms |
| File read (`fs::read`) only | 0.002 ms (2 µs) | 0.01 ms | 0.009 ms (9 µs) | 0.01 ms |
| JSON parse + validate only | 0.024 ms (24 µs) | 0.05 ms | 0.055 ms (55 µs) | 0.08 ms |
| Offscreen cell paint (`capture_frame`) only | 0.715 ms | 0.74 ms | 0.741 ms | 0.82 ms |
| In-memory parse + dispatch/layout + offscreen paint (no FS) | 1.41 ms | 1.51 ms | 1.41 ms | 1.74 ms |

Key takeaways from the breakdown:

- Pure in-process work (parse + validate + component update + view/reconcile/layout
  + offscreen cell paint) takes **~1.4 ms** even in an unoptimized `dev` build.
- With `notify` and `debounce = 0 ms`, end-to-end on-disk atomic save to painted
  offscreen frame is **1.71 ms median / 1.81 ms p95**.
- At the default `15 ms` debounce, **~89%** of the `16.81 ms` end-to-end latency
  is the intentional burst-coalescing debounce window, not framework overhead.
- A live headless native `App` process driven over `TUI_LIPAN_CONTROL`
  (`debounce = 15 ms`) applied a theme + vertical + panel-swap edit, rejected an
  invalid edit with an inline banner, and recovered on the next valid save—all
  under the same OS PID, observed across the control socket in **23.8 ms**
  (including control client round-trip).

## Comparison: data-driven in-process vs. `lipan dev` vs. dynamic linking

| Dimension | Data-driven in-process (this prototype) | Rebuild-and-restore (`lipan dev`) | Unsafe dynamic linking (`dlopen` / hot-patch) |
|---|---|---|---|
| Save-to-frame latency | **~2 ms** (`debounce=0ms`) / **~17 ms** (`debounce=15ms`) offscreen | Hundreds of ms to several seconds (incremental `cargo build` + spawn; see [`bench-dev-reload.py`](../../scripts/bench-dev-reload.py)) | ~100 ms–1 s (still compiles + links a dylib) |
| Process identity & live handles | **Same PID**; sockets, PTYs, threads, `Rc`/`RefCell` graphs, animations, and undo history stay alive | **New PID**; only explicitly checkpointed state (`save_reload_state` / `restore_reload_state`) and keyed focus/scroll survive | Same PID, until ABI drift or unload bug crashes it |
| Scope of edits | Only properties, themes, layouts, and slots modeled in the schema | **Arbitrary Rust**: new state fields, messages, widgets, algorithms, and dependencies | Rust function bodies, with fragile restrictions on struct layout and trait objects |
| Safety & Rust ABI risk | **100% safe Rust** (`#![forbid(unsafe_code)]`); invalid edits are rejected cleanly | **100% safe Rust**; failed builds keep the previous binary running | **High UB risk**: unstable Rust ABI, `TypeId` divergence across dylibs breaks `Any`-based downcasts (`Component`, `ContextValue`, `ThemeExtension`, `Command`), dangling `Callback<T>` closures on unload |
| Maintenance cost | Schema + renderer mapping per app or tool | Generic across every `tui-lipan` app | Heavy compiler/linker/platform coupling |

## Limits and findings

1. **Clear expressiveness ceiling.** Data-driven reload cannot add a new `Msg`
   variant, change business logic in `update()`, add new typed fields to
   `State`, or instantiate a widget kind that the host binary did not compile
   in. Any arbitrary Rust edit still belongs to `lipan dev`.
2. **Schema discipline is the price of safety.** Catching typos (`deny_unknown_fields`),
   versioning (`schema_version`), validating color strings and bounds, and
   retaining the last valid snapshot make the loop rock-solid—but every newly
   editable knob must be wired into the schema and `view()`.
3. **Debounce dominates perceived latency.** Because parse + layout + paint
   finish in ~1.4 ms, tuning or dynamically adapting debounce (e.g., short
   debounce for atomic renames, grace window only on incomplete reads) has a
   larger effect than micro-optimizing JSON parsing.
4. **No global runner support is required.** `CommandLink` wakeups, stable
   `.key(...)` focus retention, `ItemId` selection, and `ThemeProvider` already
   give applications everything needed for sub-20 ms in-process view reloads.

## Recommendation

Keep **`lipan dev`** as the primary workflow for general Rust development, and
treat **safe data-driven in-process reload** as a targeted complement for
high-frequency visual tuning (themes, layout proportions, chrome, copy, design
tokens) and developer tools such as the [widget explorer](developer-tools.md).
Do not pursue unsafe dynamic linking (`dlopen`) in `tui-lipan`: its `TypeId`
and closure-lifetime hazards conflict directly with the framework's erased
`Component`, `ContextValue`, `ThemeExtension`, and `Callback` architecture, and
the safe alternatives cover both ends of the latency-vs-expressiveness spectrum
cleanly.
