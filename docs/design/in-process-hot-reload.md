# In-process view reload

`WatchedFile<T>` keeps a typed value in step with a file while the app runs.
Use it to tune layout, labels, colors or control order in a screen that already
exists. The process, callbacks, focus, drafts and selections stay as they are,
because only the value changes.

Use [`lipan dev`](../quick-start.md#reload-a-running-app) for edits to Rust
logic, types, callbacks or the set of available widgets. It compiles those
changes and restores compatible state in a new process. No Rust is loaded or
evaluated from a watched file.

## Add it to an app

The [`watched_file` example](../../examples/watched_file.rs) is a complete app.
It needs `serde` with `derive` and `serde_json`. Any format works, because the
app supplies the parser.

1. Describe the view data and how to parse it. Give it a default in Rust.

   ```rust
   #[derive(Clone, Debug, Deserialize)]
   #[serde(deny_unknown_fields)]
   pub struct View {
       title: String,
       add_label: String,
       side_by_side: bool,
       list_first: bool,
   }

   impl Default for View {
       fn default() -> Self {
           Self {
               title: "Notes".to_owned(),
               add_label: "Add".to_owned(),
               side_by_side: false,
               list_first: false,
           }
       }
   }

   fn parse(text: &str) -> serde_json::Result<View> {
       serde_json::from_str(text)
   }
   ```

2. Keep the file in component state. Creating it performs no I/O.

   ```rust
   let embedded = parse(include_str!("assets/watched_file.json")).unwrap_or_default();
   let view = WatchedFile::new(&self.view_path, embedded, parse);
   ```

3. In `init`, load the file before the first frame and return the command that
   watches it. The example sets `live` from `cfg!(debug_assertions)`, so a
   release build shows the embedded value and never reads the file.

   ```rust
   if !self.live {
       return Update::none();
   }
   ctx.state.view.load();
   Update::full_with_command(ctx.state.view.watch(ctx.link(), Msg::View))
   ```

4. Apply each change in `update`.

   ```rust
   Msg::View(change) => {
       return if ctx.state.view.apply(change) {
           Update::full()
       } else {
           Update::none()
       };
   }
   ```

5. In `view`, build from `ctx.state.view.value()` and show
   `ctx.state.view.error()` somewhere visible. Give every control the file can
   move a stable `.key(...)` so it keeps its focus.

Try it on a copy of the starter file.

```sh
out=$(mktemp -d)
cp examples/assets/watched_file.json "$out/view.json"
echo "$out/view.json"
cargo run --example watched_file --features file-tree-watch -- "$out/view.json"
```

Type part of a note, set `side_by_side` and `list_first` to `true` and save.
The panes move and the draft keeps its text and caret.

Validate in the parser. Return an error for a value the view cannot show, such
as a duplicate control or a malformed color. The embedded value falls back to
the default if the file was invalid when the app was compiled, so test that the
file parses before a release.

## What happens on a save

- The watching thread reads and parses the file, then sends the result as a
  message. It holds no command worker, and automation still sees the app as idle.
- With the `file-tree-watch` or `theme-reload` feature the thread waits for
  operating system notifications, then for 15 ms without another write. It
  follows symlinks and sees editors that replace the whole file.
- Otherwise it reads the file about every 15 ms. It also switches to that for
  good when a directory on the path is missing or cannot be watched, or the
  system reports an error. Notifications can miss edits made by another
  computer on a shared drive, so leave both features off there.
- A failed load is retried for 150 ms before it is reported, which hides
  missing, empty and half-written files. A parser cannot tell a truncated file
  from a complete one if both are valid, so prefer an editor that saves
  atomically.
- A reported failure keeps the last good value and sets `error()`. The same
  failure is reported once. Restoring the previous contents clears it.
- Calling `load()` reloads immediately on the UI thread. Changes queued before
  that call are out of date and `apply` ignores them, as it does changes from a
  `WatchedFile` that has been replaced.
- Dropping the `WatchedFile`, for example when its component unmounts, stops
  the thread.

`debounce` and `retry_for` change the two delays. `timing()` reports how long
the last good load took to read and parse. Browsers have no file system, so on
`wasm32` both `load` and `watch` do nothing, report no error and leave the
initial value in place.

## Explore a larger view

The [task queue](../../examples/in_process_hot_reload/main.rs) puts its theme,
chrome, layout and control order in the file and shows reload timings.

```sh
out=$(mktemp -d)
cp examples/assets/in_process_hot_reload.json "$out/view.json"
echo "$out/view.json"
cargo run --example in_process_hot_reload --features file-tree-watch -- --spec "$out/view.json"
```

1. Focus the draft, type a few characters and select some text.
2. In your editor, set `layout.swap_panels` to `true` and change
   `theme.preset` to `dracula`. Save. Check the process ID, the highlighted
   task and your selection. Type again to check that focus stayed in the draft.
3. Try an invalid color such as `#éa`. The app shows an error and keeps the
   last valid view interactive. Fix the color to clear the error.
4. Press Ctrl+R to reload by hand and Esc to quit. Omit
   `--features file-tree-watch` to try polling. Without `--spec` the example
   watches the starter file in the checkout.

![The live task queue with a draft, selection, process ID and reload timings](/in-process-hot-reload.png)

The [task queue tests](../../tests/suites/widget_behavior/in_process_hot_reload.rs)
cover structural edits, invalid saves and recovery. The
[`WatchedFile` tests](../../tests/suites/widget_behavior/watched_file.rs) cover
ordering, cleanup, idle detection and symlinks.

## Measure save to paint

```sh
cargo run --example in_process_hot_reload --features file-tree-watch -- --measure 30 --debounce-ms 0
cargo run --example in_process_hot_reload --features file-tree-watch -- --measure 30 --debounce-ms 15
cargo run --example in_process_hot_reload -- --measure 30
```

The benchmark uses a private temporary file and an offscreen `TestBackend`.
It starts timing immediately before the atomic write and stops after
`capture_frame()` paints the cell buffer. On each iteration it checks the new
title and that the process ID, focus, selected task, draft text, caret and
selection are unchanged. Terminal output and emulator presentation are outside
this measurement.

A Linux x86-64 run used 30 saves at 120×30 and an unoptimized dev build with
debug information disabled. Other builds kept about half of the 16 cores busy.

| Backend | Quiet period | Median | p95 |
| --- | ---: | ---: | ---: |
| Notifications | 0 ms | 2.32 ms | 6.03 ms |
| Notifications | 15 ms | 17.94 ms | 18.74 ms |
| Polling | 15 ms interval | 14.94 ms | 16.05 ms |

The quiet period accounts for most of the default delay. A manual reload, which
skips the watcher, took 1.4 to 1.8 ms at the median. The benchmark saves right
after the previous reload, so polling waits almost a full interval each time.
Compare these numbers only with runs that measure the same stages. The
[native reload benchmark](../perf.md) also includes compilation, process
handoff and terminal output.
