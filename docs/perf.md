# Performance

See the [rendering experiments](rendering/README.md) for the decisions behind the
native renderer, [comparisons](rendering/comparison.md) for the Linux measurements and
[renderer verification](design/native-renderer.md#verification) for the quick comparison command.
See the [framework experiments](design/framework-experiments.md) for dependency and caching
decisions and the [terminal notes](terminal/README.md) for emulator and Rozi measurements.
For release artifacts, see the [binary size measurements and regression probe](design/binary-size.md).

Performance work on [opencode-tui](https://github.com/tui-lipan/opencode-tui) found
several hot paths caused by doing valid work at the wrong scope or frequency.
Large transcripts, streamed updates, syntax-highlighted documents, and diff
views became cheaper once the app stopped rebuilding them for unrelated input
and scroll events.

Use this order when tuning an application:

1. Measure a release build with representative data and a fixed viewport.
2. Reduce how often work runs.
3. Reduce the scope of each update.
4. Memoize or cache only the expensive work that remains.
5. Bound retained data and background work.

## Choose the smallest `Update`

An update's refresh level determines how much of the UI pipeline runs:

| Return | Use when |
|--------|----------|
| `Update::none()` | Only non-visual metadata changed, or a widget already updated its runtime-owned visual state |
| `Update::terminal_paint()` | Only live terminal rows or fixed-size `TextSource` labels changed (requires `terminal`) |
| `Update::paint()` | The realized tree only needs repainting; no `view()` output or layout changed |
| `Update::paint_with_command(cmd)` | Repaint the existing tree and start work without rebuilding view or layout |
| `ctx.text_area_edit(key, &editor)` | Accept a [controlled editor change](text-editing.md#local-editor-updates) and allow a local repaint while it fits |
| `Update::render()` | The emitting component's subtree changed |
| `Update::render_with_command(cmd)` | The local subtree changed and background work must start |
| `Update::full()` | Root composition or another component scope depends on the change |
| `Update::full_with_command(cmd)` | A root-wide change also starts background work |
| `Update::command_only(cmd)` | Work must start, but no immediate visual state changed |

High-frequency callbacks deserve special attention. Scroll telemetry, drag
positions, cursor synchronization, hidden-screen cache updates, and stale-result
bookkeeping often need `Update::none()`. Use `Update::render()` when local state changes\nwhat a component displays.

`Update::paint()` is not a general shortcut for `render()`: use it only when
rerunning `view()` would produce the same element tree. See
[Components](components.md#the-update-return-type) for the complete update model.

### Keep high-frequency content out of the element tree

`Update::paint()` is only available when the frequent change does not alter what
`view()` returns — which is a property of how the data reaches the widget, not
just of the widget. Content passed *by value* forces a rebuild per change; a
handle to app-owned state the widget reads for itself does not.

`Terminal` shows both shapes: `snapshot` puts the screen's contents in the
element, so each chunk of PTY output needs `Update::render()`, while
[`screen`](widgets/terminal.md#live-screens-vs-snapshots) hands over the screen
and lets the same output be a repaint. `Text::from_source` applies the same approach to labels
whose allocated size is independent of their contents, such as a flex-width single-row title.
Terminal snapshots retain unchanged styled rows. Releasing an old snapshot before the
next partial update lets the screen reuse span storage even on changed rows. Older
snapshots remain valid if retained. Snapshot updates track changes independently of
paint damage, so a snapshot reader cannot consume the renderer's pending rows.

That repaint has a narrower level of its own. `Update::terminal_paint()` claims
live terminal and fixed-allocation `TextSource` content are the *only* things that look different.
A frame that keeps the claim repaints only damaged viewport rows and changed live-label rows,
so a spinner rewriting one character costs one row rather than every cell in
the window. Return it for pure screen output, and `paint()` when the same event
also moves an indicator or a border. Nothing has to be proved by hand: any other
update in the frame widens the level back on its own, and the cases a row
repaint cannot serve fall back to an ordinary paint. Multiple terminals can contribute damage to
the same frame; their affected rows are combined. Dense damage falls back to a single full paint
to avoid repeatedly walking the tree for most rows.

If multiple terminal widgets share one screen, refreshing them can consume the screen's damage
before every widget has observed it. A changed snapshot without damage forces a full paint, so all
widgets display the current contents.

Scrolling a live terminal is the same shape. The wheel and the scrollbar report
the new offset through `on_scroll_to`; move the screen with `set_scrollback` and
return `Update::paint()`, and the runtime asks for no more than a repaint on its
own side either. Not `terminal_paint()`: a moved viewport changes every row
without the emulator recording any damage, so a row repaint would leave the old
rows on screen.

Animated colours have the same two shapes. `Context::transition` returns the
interpolated value, so every frame of a fade must run `view()` for the new colour
to reach the rendered styles — a 160 ms focus fade at 60 fps is ten rebuilds of
the window. `Context::animated_color` instead returns a `Paint` naming the
transition, which the renderer resolves while drawing:

```rust
// Fades without re-running view(): the element is identical for the whole fade.
let border = ctx.animated_color("pane-border", target, config);
Frame::new().border(true).style(Style::new().fg(border))
```

Use it for chrome that merely fades — focus borders, titles, badges. The trade is
that the caller never sees the interpolated colour, so it cannot feed layout,
text, or a decision; that restriction is exactly what makes skipping `view()`
sound. A value read concretely even once keeps asking for view passes.

Long-running subtle effects need not use the same cadence as short feedback. Use
`Context::animated_color_with_frame_rate` for a breathing marker or ambient tint
that remains smooth with fewer repaints:

```rust
let marker = ctx.animated_color_with_frame_rate("status", target, config, 10);
```

The app-wide colour rate remains the default for ordinary fades. Overlapping
transitions share the fastest active cadence and never exceed `App::frame_rate`.

The strength of a render-time effect has the same two shapes. Feeding
`ctx.transition()` into `EffectScope::tint_by` rebuilds the window on every frame
of the fade, because the runtime cannot know the number only reached a tint.
`Context::animated_amount` returns an `EffectAmount` naming the transition
instead. `EffectScope::dim_by`, `lighten_by`, and `tint_by` accept it, as does
every `ColorTransform` (so a `Style` takes one through `transform_fg` /
`transform_bg`; the `Style::dim_by` / `tint_by` shorthands stay fixed `f32`s):

```rust
// Repaint-only: the scope is identical for the whole fade.
let alpha = ctx.animated_amount("pane-alert-tint", target_alpha, config);
EffectScope::new().tint_by(alert_color, alpha).child(pane)
```

For entry and exit, use the shared `VisibilityAnimation` recipe on supported widgets or
`Animated::visibility`. Collapsing height uses scalar measurements shared with the runtime node
rather than copying the expanded UI tree. A cached subtree probe skips visibility-free branches;
a warmed tree with no visibility state skips the synchronization walk entirely. Progress and natural
size invalidate measurement caches only when they change, so settled hosts preserve ancestor caches.

For an effect that animates indefinitely — a breathing alert — do not retarget a
transition on a timer. `Context::pulsing_amount` hands the whole pulse to the
animation registry: it starts at `from` when the key first appears, is sampled
at the pulse's own `frame_rate`, costs one paint per sample and no `view()`
passes, and needs no app state at all:

```rust
use tui_lipan::EffectPulse;

let alpha = ctx.pulsing_amount("pane-alert", EffectPulse::new(0.08, 0.20).frame_rate(10));
EffectScope::new().tint_by(alert_color, alpha).child(pane)
```

The value only changes on a sample, so every paint in between — including a
terminal-damage repaint of a few rows — sees the same value, and an unrelated
paint never advances the pulse. Samples follow the runtime clock rather than the
capped step transitions use, so a stalled loop never slows the pulse. Because the
registry schedules it, the amount works the same in a `Style` transform or a
hover effect; a pulse that a full paint did not read (an unhovered hover effect,
a scrolled-away pane) is suspended until one does, so it cannot keep an idle app
repainting. Still, request a pulse only while it is meant to show.

A late-bound value also limits how much of the screen it repaints. Each full
paint records which widgets resolved it, and a frame where only late-bound
values advanced repaints just those widgets' areas. A pulsing tab or a fading
border costs the cells of that widget, not the window. Keep a breathing value on
the smallest widget that shows it: one on a pane's frame repaints the whole
pane, one on a badge repaints the badge.

A pulse that has to keep step with something else - an app-side timer, another
pulse asked for later - can be anchored instead of starting when its key first
appears. `EffectPulse::starting_at(elapsed)` fixes its timeline to an instant on
the runtime clock, which `Context::elapsed()` reads: it holds at `from` until
then, and asked for late it joins the timeline where the clock says. Schedule the
timer's ticks on fixed deadlines from the same anchor (`anchor + beat * n`, less
`ctx.elapsed()`) rather than one beat after the previous tick was handled, so
handling latency never accumulates into drift between the two.

Animation keys are component-local: two instances of a pane component can both
use `"pane-alert-tint"` and each gets its own transition or pulse.

Neither makes images under the scope re-encode per frame: a transition recolors
image pixels once at its target, and a pulse leaves them untouched.

Verify the level you actually get with `TestBackend::update_level`, which reports
what a message's `update()` asked for:

```rust
use tui_lipan::UpdateLevel;

assert_eq!(backend.update_level(Msg::PtyOutput(bytes))?, UpdateLevel::Paint);
```

## Hover queries are priced per question, not per app

Reading hover during `view()` — `has_hover_within`, `has_hover_within_key`,
`hovered_node_id` — makes that view's output depend on where the pointer is, so
the runtime must re-run it when the answer changes. It records *which* questions
each view pass asked and which scope asked them, then answers a pointer movement
with the smallest refresh that fits: a repaint when no recorded answer changes,
and a layout pass over just the scopes whose answers did.

So a hover-revealed affordance in one corner of the UI does not make pointer
movement expensive everywhere else. Prefer `has_hover_within_key` over
`hovered_node_id` when you only care about one region: reading the hovered node's
identity makes *every* change of hovered node a change of answer.

Widgets that resolve their own highlight from the pointer position — tab strips,
lists, tables, draggable tab bars — need no view pass at all for their hover
feedback, and report dirt only when the highlighted item changes.

## Let widgets own high-frequency state

Avoid mirroring widget-owned state back into controlled props on every event. In
particular:

- Leave `ScrollView` uncontrolled during wheel and scrollbar interaction.
- Treat controlled offsets as one-shot programmatic requests, then release
  control after the widget reports the target position.
- Return `Update::none()` from viewport callbacks that only record offset or
  visibility metadata.
- Use `ScrollRequest`, keyed targets, `scroll_to_bottom()`, and a stable
  `scroll_state_key` instead of app-side page calculations or sentinel rows.
- Request layout only when a scroll event changes app-rendered chrome, such as a
  sticky header or a newly consumed anchor.

This prevents a feedback loop where scrolling changes props, reruns `view()`,
remeasures the document, and changes the controlled offset again. See the
[ScrollView scrolling model](widgets/layout.md#scrolling-model).

## Prefer flexible widths around large content

With the default flexible width and a height that depends on wrapping,
`Frame`, `VStack`, `HStack` and `Grid` defer measuring the content until layout
knows the width. Setting `.width(Length::Auto)` or a fixed height can trigger
an extra measurement each time `view()` builds the container. Keep the
default sizing around long text and transcripts when possible.

## Isolate expensive subtrees

Move a costly transcript, diff pane, or tool output into a child `Component` and
give it a semantic `memo_key()`. The key should contain every input that changes
the rendered subtree, but nothing else.

Useful patterns from opencode-tui:

- Reduce raw dimensions to the mode that affects output. For example, key a diff
  pane by split versus unified mode rather than every intermediate terminal
  width when layout already handles wrapping.
- Exclude callbacks from memo identity only when they are behaviorally identical
  and capture no changing data, including IDs or routing context.
- Cache derived values against a narrow content revision, not a generic render
  count.
- Test both sides of the contract: unrelated changes must retain the subtree,
  while every structural or content change must invalidate it.

For a smaller expensive region inside `view()`, use
`Memo::new(deps_hash).build(...)`. The dependency hash must include every
captured value that affects output. Use `Memo::with_call_site(...)` when a shared
helper creates memos, so separate call sites cannot collide.

`Component::memo_key()` retains a component subtree, while `.key(...)` preserves
reconciliation identity. A stable key is important for dynamic rows, focus, and
reorders, but does not enable memoization by itself. See
[Retained subtree reuse](components.md#retained-subtree-reuse).

## View timings and tracing

With `devtools` metrics visible, exclusive (self) `view()` time is sampled per
component and summed across stability passes. The overlay lists the slowest
views. With `profiling-tracing`, spans `component.view` / `component.refresh`
carry `component` and `scope` fields; `app.render_full` includes `root`.

## Input pressure

When many recent Full frames are both driven by input attributions and exceed
~16ms, the panel's `Input` row switches from `ok` to
`Input  N/60 full frames over budget`. Prefer Layout/Paint updates from
handlers, memoized subtrees, and `_arc` props — the signal is informational
only (no log spam).

## Memo miss reasons

With the `devtools` feature enabled, the stats panel's `Miss` row shows the top
miss reasons over the recent frame window. Reason bookkeeping (and the extra dependency
probe behind it) only runs while the panel is visible with `metrics: true`, so
shipping with `devtools` compiled in adds nothing beyond the plain hit/miss
counters until the panel is opened. Component retains report `no-cache`,
`key`, `dirty`, `dep:*` (theme/focus/hover/scroll/viewport/context/…), or
`child-refresh`. In-view `Memo` nodes report `view-cache`, `view-deps`, or
`view-structure`, and count toward the hit rate.

Only components with a `memo_key()` (and in-view `Memo` nodes) participate in
the hit/miss stats; plain components are not counted as misses. Counters move
when components actually re-expand (full renders and scoped layout refreshes),
so an idle app or a purely paint/layout-driven burst legitimately shows
`no data`.

## Keep props cheap and stable

Large immutable render inputs should be shared rather than cloned or deeply
compared on every streamed update:

- Collection widgets expose paired `x(impl IntoIterator)` + `x_arc(Arc<[T]>)`
  setters and store collections as `Rc<[T]>` or `Arc<[T]>` (for example `List::items_rc`,
  `Table::rows_arc`, `Tabs::tabs_arc`, `Chart::series_arc` /
  `ChartSeries::data_arc`, `Sparkline::data_arc`, `MultiSelect::items_arc`,
  `SearchPalette::items_arc` / `entries_arc`, `LogView::entries_arc`). Prefer
  holding the `Arc` in component state and passing it through `_arc` when the
  collection is unchanged between frames.
- For streaming updates pass `LogView::buffer(&logs)` to retain generation and
  entry numbers. With a fixed query, matching visits the appended tail and
  retains surviving hits. See [streaming logs](widgets/data.md#streaming-and-events).
- Tables too large to hold in memory can [load rows on demand](widgets/data.md#rows-on-demand).
- `TreeNode` clones share their children. Keep built branches in state and
  replace the one that changed. See [large trees](widgets/data.md#large-trees).
- Tiny label collections (`Radio`, `Breadcrumb`, `ComboBox`), filesystem-sourced
  `FileTree`, and text-content widgets (`DiffView`, `DocumentView`) intentionally
  skip the convention because the clone win is negligible.
- Put an `Arc::ptr_eq` fast path first in hand-written prop equality, followed by
  an allocation-free structural comparison when different allocations can still
  represent equal content.
- Do not rely on pointer-keyed layout-hash memoization of `Arc` collections:
  naive `as_ptr` hashing risks spurious relayouts when equal content lives in a
  new allocation. Content hashing remains the layout-hash contract; `_arc`
  setters are caller-side clone avoidance only. Pointer-keyed layout memoization
  remains future work if a safe epoch or generation scheme is designed.
- Use an explicit content epoch when identity fields do not capture in-place
  content changes.
- Make hand-written `PartialEq` implementations exhaustive so adding a prop
  forces its render semantics to be considered.
- Build invariant catalogs, color maps, parsed assets, and formatter inputs once,
  outside `view()`.

Do this for data that is large, shared, or expensive to compare. Small values do
not need `Arc` merely for consistency.

## Bound work before layout

The fastest row to measure is the row the app never builds:

- Cap long histories and search results to the amount the UI can use.
  When a multiline `Text` overflows its wrap width and has enough logical
  lines to fill its allocated height, reconciliation can skip counting the
  wrapped rows. Intrinsic layout can still need the full count, and a line
  below the clip can still determine the label's width.
- Collapse large tool output by default; only build the full document when the
  user expands it.
- Give immediate `ScrollView` children stable semantic keys. Set
  `estimated_child_height` when the default estimate differs materially from
  typical rows so virtual measurement can converge quickly.
- Cache repeated parsing or preprocessing with an explicit size bound and
  invalidation rule.
- Keep unchanged directory listings in app state so [FileTree can reuse
  branches](#incremental-filetree-updates). Evict listings for closed folders
  if the set grows without bound.
- Prefer framework `DocumentView`, `DiffView`, and syntax formatters over local
  implementations so formatting, measurement, and cache identity stay under one
  contract.

`ScrollView` keeps logical line offsets as `usize`, including for ordinary
children beyond line 32,767. The default virtual layout limits measurement and
mounting. If constructing a whole transcript is still expensive, use
[`lazy_children`](widgets/layout.md#building-rows-on-demand) to build the rows
around the viewport. This keeps search hits, scroll targets and viewport events
in the same index space as the data. Use a shared handle to the data so a view
can set up the closures without copying the transcript. Offscreen key lookup
can still scan the entire source. For frequent jumps or focus changes, pass
a reverse lookup to `lazy_children_indexed`. Reuse an index from application
state so rendering does not rebuild it. For precise location tracking see
[viewport events](events.md#scrollviewportevent).

### Reusing an unchanged DocumentView

Keep the source in an `Arc<str>` when a document stays visible beside a
changing prompt. Pass a clone of the same handle to `DocumentView::new`.
The built-in plain and Markdown formatters can then recognize identical
inputs on the mounted node without rehashing the text during reconciliation.
Rebuilding an equivalent string still allows reuse by content hash.
Custom formatters should include every setting that changes their output in
`ContentFormatter::cache_key`.

The renderer paints visible spans directly into the frame. It reuses scratch
space for table borders, line numbers and selection cuts across those rows.
This reduces per-frame allocation even when a sibling widget causes a redraw.
Changing the document can still require wrapping the whole text.

### Streaming Markdown into DocumentView

Pass the complete updated source to `DocumentView::new(...).markdown()`.
When the new text extends a live document with the same formatter and styles,
measurement and display reuse completed top-level blocks before the last safe
blank line (or after a permanently terminated closed fence, heading, or
horizontal rule) and can also resume inside a single growing unfinished block:

- **Paragraphs**: reuse completed leading lines in multi-line paragraphs and
  keep a safe inline prefix checkpoint inside a single growing line across
  plain prose, closed code spans, simple emphasis/strong/strikethrough, and
  simple inline links.
- **Tight lists**: reuse completed sibling items and attach an inline
  checkpoint when the trailing item is a single growing line.
- **Fences**: reuse already-terminated body lines inside an unclosed fence and
  scan only the newly appended suffix, transitioning Mermaid fences to diagrams
  once the closing fence arrives (and safely reopening if an info string is
  appended to an unterminated closing fence).

The formatter verifies the entire previous source against the new prefix before
reusing any cached state. Unclosed or nested inline delimiters, ambiguous
Unicode around delimiters, CRLF line endings, newly typed table separators,
edits to previous text, short documents (< 512 bytes), and cache misses fall
back conservatively to the last safe block boundary or a full parse so output
always matches a cold parse. Visual flattening, wrapping, and text indexing in
`DocumentView` still run for the updated document.

Run the following commands to reproduce the isolated formatter parse timings
and end-to-end `DocumentView` reconcile benchmarks:

```sh
cargo test --release --lib --features markdown streaming_markdown_parse_speedup_report -- --ignored --nocapture
cargo bench --features markdown --bench document_view_markdown -- document_view_markdown_streaming
```

Medians of 32 appends (isolated parser) and Criterion point estimates
(end-to-end `TestBackend` reconcile with `wrap(false)`) on Linux x86-64 with
Rust 1.101.0:

| Workload | Parser cold | Parser stream | Parsed bytes (cold → stream) | Reconcile cold | Reconcile stream |
|---|---:|---:|---:|---:|---:|
| 32 KiB single growing paragraph | 182.50 µs | 21.83 µs | 1,047,296 → 1,568 | 256.26 µs | 83.28 µs |
| 32 KiB tight growing list (500 items) | 542.29 µs | 48.80 µs | 1,051,808 → 4,222 | 804.44 µs | 254.25 µs |
| 64 KiB unfinished Rust fence | 32.50 µs | 1.29 µs | 2,117,472 → 704 | 244.44 µs | 212.71 µs |

### Incremental FileTree updates

In the default [FileTree](widgets/data.md#filetree) view, a watch batch or
replacement listing rebuilds rows in the affected directories and along
their paths to the root. Unchanged directories share their rows and visible
counts. FileTree still compares the supplied listing collection, so clone
unchanged listings and batch responses. A change to embedded Git status
recalculates parent markers from entries with status. Local watch batches
also check known symlinks in case their targets changed.

Active searches and `ChangedOnly` rebuild the filtered tree. Global row
style changes can invalidate all rows. Polling, periodic repair and an
explicit `entry_refresh_token` still read a full local snapshot of the
expanded directories.

Run the following command to time a single listing change in a workspace
with 100 directories of 1,000 files each.

```sh
cargo test --release --lib large_workspace_listing_update -- --ignored --nocapture
```

The test alternates adding and removing one file in a provided directory.
It times cloning props, applying the update and building the FileTree view.
Mounting, nested Tree and List rendering, layout and painting are outside
the timed loop. These are medians of 11 updates on Linux x86-64 with Rust
1.101.0, using the same test on `0a929ea3` and with branch reuse.

| Directories | Before | With branch reuse |
|---|---:|---:|
| All expanded | 165.85 ms | 0.54 ms |
| All collapsed | 5.37 ms | 0.21 ms |

### Incremental diff snapshots

Keep a [`DiffDocument` in editor state](widgets/input.md#live-diffs-in-an-editor)
and build one `DiffData` per transaction. With fixed context the snapshot
skips hidden rows. A full-context snapshot still builds rows for the entire
file. Batch edits when the user only sees the final revision.

The `diff_view/edit_` benchmarks change the first byte on 50 adjacent lines
in a synthetic 4,000-line file and keep three lines of context. Each path
applies the same changes and builds one snapshot. Setup, layout, painting
and lazy word highlighting are outside the timed loop.

| Update and snapshot | Run 1 | Run 2 |
|---|---:|---:|
| Edit a string and compare both files | 982.86 µs | 981.87 µs |
| Apply 50 document edits separately | 95.65 µs | 100.22 µs |
| Apply one document batch | 23.61 µs | 29.73 µs |

Criterion point estimates on Linux x86-64, Intel Core Ultra 5 338H, Rust
1.96.1 and `lipan-diff` 0.1.1. Each run used one CPU core while other builds
were running. The second batch estimate had a wide 95% confidence interval
of 23.66–37.98 µs. Distant edits can require several realignments and a
large visible diff costs more to materialize.

```sh
cargo bench --features diff-view --bench diff_view -- diff_view/edit_ \
  --sample-size 50 --warm-up-time 2 --measurement-time 5
```

### Widths in unwrapped editors

For large files, [`TextAreaPreset::Code`](text-editing.md#textarea--texteditor)
keeps one visual row per line by default. Unwrapped editors skip building the
per-character tables used for wrapping. For plain lines, each layout can
compare the current bytes to the row at the same line number or the same
distance from the end of the document. An exact match with unchanged tab
settings reuses the measured width. The two most recent layouts can hold
shared references to the original text. Scanning the bytes and rebuilding
row offsets still take time proportional to the document size.

### Wrapped editor edits

A mounted, wrapped `TextArea` can reuse complete logical lines at the same
content width and tab spacing. It compares bytes at the same line number
or distance from the end. A match keeps the row breaks and columns.
The editor updates byte offsets and line numbers for shifted rows, and
rechecks lines that need to gain or lose space for the caret. The two
cached layouts can cover both widths considered for a standalone scrollbar.

This saves Unicode measurement and wrapping work. Scanning the value,
rebuilding the row list and finding the longest line still take time
proportional to document size. A single long line can require full reflow.
Intrinsic size measurement can also lay out the document separately.
Folds, inline hints, placeholders, secondary carets, split diffs and lone
carriage returns use full layout. CRLF works like LF for reuse.

The `wrapped_edit` benchmark dispatches a distinct middle-line revision to
an 80 × 24 `TestBackend` with 4,097 nonempty lines of mixed prose, CJK,
combining marks and joined emoji, plus a final newline. The local case
keeps the previous revision. The cold case starts with an empty mounted
editor. Both time dispatch through reconciliation, excluding revision
construction, mounting and painting.

On Linux x86-64 with a Ryzen 7 9700X and Rust 1.101.0, Criterion measured
395.18 µs for the local edit and 3.9529 ms for cold layout across 70 samples
per case. Reusing the previous revision took about one tenth of the time.

```sh
cargo bench --bench text_area_reconcile -- wrapped_edit
```

### Incremental editor highlighting

With `syntax-lipan`, a `TextArea` using [`LipanSyntax`](text-editing.md#syntax-highlighting)
directly keeps a document on the mounted node. Edits update the affected
lines until the lexer can reuse the unchanged tail. A change to a multiline
string or comment can affect subsequent lines. Changing the language or
palette rebuilds the styled lines.

With `syntax-syntect`, a `TextArea` using `SyntectStrategy` directly keeps
parser checkpoints and styled lines on the mounted node. Keep that node's
identity stable as the value changes. After an edit, highlighting resumes
before the first changed line and reuses the unchanged tail when parser and
style state agree, including the language inside a Markdown fence. Changing
the language, theme or strategy configuration invalidates the checkpoints.
Opening a multiline comment can require reparsing to the end of the file.

When the value turns into another document, for example on a tab switch, or
an editor unmounts, its styled lines move to a per-thread store of the 8 most
recent documents, up to 8 MiB of text. Returning to identical text with the
same language, theme and configuration restores the lines without parsing.
Intermediate revisions of an edited document are not kept.

## Coalesce background and streamed work

Never block `view()` or normal `update()` with filesystem, network, parsing, or
expensive search work. Run it through `ctx.link().command(...)` and use the
narrow update that matches the immediate UI change. `Command::on_ui_thread` runs synchronously on the UI thread.

Do not `thread::sleep` inside a task to delay work. The executor is a fixed pool
of 2-8 workers, so a sleeping task holds one for its whole delay; a couple of
recurring ticks can park every worker and stall unrelated background work behind
them. Use `ctx.link().command_after(delay, ...)` or `link.send_after(delay, msg)`
to wait on a shared timer thread. See
[Components](components.md#delayed-work-debounces-retries-and-ticks).

For superseding work such as filter-as-you-type, use a keyed command with
`TaskPolicy::LatestOnly`. Cancellation is cooperative, so check
`is_cancelled()` and use `send_if_not_cancelled(...)` before publishing results.

For streamed views:

- Apply events incrementally instead of refetching and rebuilding the whole
  document after each token.
- Filter events by semantic relevance and debounce bursty refreshes, while
  preserving a final trailing refresh.
- Keep one authoritative reducer and monotonic sequence for live and cached
  views. Reject stale snapshots and mark invalidation explicitly.
- Prune side maps and cached derived state when their owning rows are evicted.

The runner processes messages for a few milliseconds at a time and then looks at input and draws, so
a stream faster than the app delays neither. Meanwhile some 30 frames a second are drawn, one more at
the frame rate after input and one for what the pane it went to writes back, and what input sends is queued behind a few messages of other threads, not all. Those wait in memory: a producer
that can outrun the app has to be held back by what the app has consumed.

These are app architecture decisions, but they determine how often tui-lipan is
asked to reconcile and lay out a large tree.

Prefer built-in spinners, transitions, and effects over an app-owned 16 ms
command loop. Remove completed effects and lower custom effect cadence where
possible so an idle app returns to event-driven rendering.

Auto-frame spinners share a 50 ms clock, but schedule their next update at the
next frame boundary their speed needs (100 ms at normal speed). A tick whose
rendered frame is unchanged does not request a paint. Manual `.frame(...)`
spinners are not advanced by the runtime.

On fullscreen surfaces, spinner changes reuse the retained frame and repaint
only the allocated rows of the affected widgets. Live terminal damage,
fixed-allocation live labels, and the areas of advancing late-bound values join
the same repaint, so an animated status does not force unrelated panes to be
painted in full. Embedded list and tab
spinners invalidate their containing widget's allocation. Dense damage,
overlays, inline surfaces, and cases without a valid retained frame use an
ordinary paint. Generic paint, layout, and full updates still take precedence;
the spinner optimization never assumes those changes are confined to its rows.

## Frame rate

Most frames come from something happening: a key, a message, a mouse event. The
frame rate governs the rest — the content that drives itself, where the app has
to *look* rather than be told:

- geometry/layout animations, concrete-value property transitions, and animated
  scrolls
- live terminal panes, since a child program writes whenever it likes and
  announces nothing

`App::frame_rate(fps)` sets that cadence, between 15 and 480; the default is
`DEFAULT_FRAME_RATE` (120). An idle app is unaffected: with nothing animating
and no live terminal the loop sleeps until an event or a message from a background
command wakes it. (On Windows it also looks around every 50 ms.)

Callbacks that change state during layout can require several reconciliation
passes. If the bounded pass limit is reached, the runtime schedules another
frame at this cadence so the last update appears without further input.

The same cadence caps continuous pointer input. Motion, drags, and the wheel can
report hundreds of times a second, far more often than any display shows a frame.
When such a report only needs a repaint, it draws in the next frame-rate slot
after the previous paint of any kind: at once if that paint is a full interval
old, and never later than one interval after it. A fast wheel over a terminal or
a dragged scrollbar therefore paints at most `frame_rate` times a second.
Keys, clicks, releases, and anything that needs layout or `view()` still draw
immediately.

Late-bound colors from `Context::animated_color` (and late-bound effect amounts
from `Context::animated_amount`) are different: advancing one
needs a repaint, but no `view()` or layout pass. By themselves they use
`App::color_animation_frame_rate(fps)`, clamped to the same 15..480 range and
defaulting to `DEFAULT_COLOR_ANIMATION_FRAME_RATE` (30). This gives a 160 ms
focus-border fade five intermediate paints instead of repainting a
terminal-sized tree roughly nineteen times. The effective color rate never exceeds `frame_rate`; while a
geometry or concrete-value transition overlaps it, both advance on the
higher-rate frame.

The cost of a higher rate is one look per frame at each self-driven thing, and
for a terminal pane that look is a cheap comparison against a screen that has
usually not moved. The reason to lower it is a machine where painting is the
expensive part — a slow remote link, a very large viewport — not a busy app.

```rust
App::new()
    .frame_rate(60)
    .color_animation_frame_rate(30)
    .mount(Root)
    .run()
```

Every live terminal pane is looked at on this cadence, not only the focused one,
so a pane rendering in the background reaches the same rate as one in front.

A pane showing pixels rather than text has a second cost, on the way out to the
host: a full window of them, every frame, deflated and base64-encoded and written
down stdout. Where the host can read a POSIX shared-memory object — asked at
startup, answered by the terminal itself — the pixels go there instead and the
escape sequence carries only a name. Nothing configures this, and a host that
could not answer — one reached over `ssh`, one that does not implement the
protocol — is not asked at all; see
[terminal images](widgets/terminal-images.md#out-the-other-side-to-the-host).

The frame itself is passed on at the size it arrived, with the host told which
cell box to scale it into. Resampling a full window of pixels costs more per frame
than the child spent drawing it, so it is worth knowing what makes it necessary:
a frame more than twice its box (a photograph shown small — shrunk once, then
cached), or a crop, which chooses which pixels to keep and so cannot be expressed
as a box size. What makes it *unnecessary* is the child drawing at a resolution
the host will actually display, which is what the pane's pixel dimensions tell it,
and those now come from the size the host reports rather than a guess.

## Diagnose before optimizing

Enable the built-in panel while investigating update scope and subtree reuse:

```toml
tui-lipan = { version = "*", features = ["devtools"] }
```

```rust
App::new().devtools_config(DevToolsConfig {
    logs: false,
    metrics: true,
    show_framework_logs: false,
})
```

The panel docks to the bottom of the viewport, with `DevTools` on its top border
and the `Stats` / `Logs` / `App` / `Inspect` tab strip on its last body row, directly above
the bottom border. Because that edge is the anchored one, the tabs stay in the
same cells no matter how tall the active tab's body is.

Drag the top border to resize the open tab. Click it to fit the content again.

Stats and App share one width policy: grow to fit the widest row, never below a
48-column floor, never past the viewport. Logs and Inspect always fill the
width, because log lines are long and neither tab's content should resize the
panel. Outside picking a widget, the panel claims no keys of its own beyond
`ctrl+c` on a selected Logs row; use the `toggle_devtools` binding (`F12` by
default) or `Context::hide_devtools()` to close it.

An open panel costs the app almost nothing, so its numbers describe the app
rather than DevTools. It rebuilds itself apart from the app: only its own view
runs and only its own cells are repainted, at most four times a second, and only
while it has something new to show. Neither its own redraws nor using the panel
count as app frames or reach paint observers, and an idle app with DevTools
open draws nothing at all.

The stats panel renders a fixed set of rows so nothing appears or disappears
between frames, and every value aggregates over the last 60 recorded frames
rather than the latest one (per-frame data at full frame rate is unreadable).
Rows top to bottom:

- `FPS / Nodes / Overlays`: headline counters (latest frame).
- `Frame` / `Recon` / `Draw`: average and worst frame time over the window.
- `Chart`: frame-time bar chart, one column per recorded frame. The scale
  floor is one 60fps frame budget (16.7ms), stretched by the worst frame in the
  retained history; bar heights are square-root compressed so typical
  sub-millisecond frames stay visible next to a spike. Spike tops render in the
  accent color. The scale covers the whole buffer rather than just the visible
  bars, because the caption's width feeds the panel width that decides how many
  bars fit - so a spike keeps the scale stretched until it ages out.
- `Updates`: how many window frames were full, layout-only, or paint-only.
- `Why`: top update sources (components and input paths) merged across the
  window, e.g. `input:scroll x120 · Sidebar x10`, or `idle`. Animation ticks,
  resize, and other framework-internal dirty marks are not attributed.
- `Memo` / `Miss`: window hit rate and top miss reasons.
- `Slow`: worst single-frame `view()` time per component.
- `Focus`: focused tag and key, focus policy, ring size (`r4` = 4 tab stops).
- `Input`: `ok`, or the input-pressure warning when input-driven full frames
  repeatedly blow the frame budget.

The App tab shows host-defined `DevToolsMetric` label/value rows in the order
returned by the factory passed to `Context::set_devtools_metrics`. Publishing
replaces the whole small snapshot; returning no rows clears it. The factory is
not invoked without the `devtools` feature. Publication never schedules an app
frame: rows that changed reach an open App tab on the panel's next refresh, so
publish initial rows from `init()` and new rows from `update()`. The tab fits its content within the
viewport, never shrinking below the panel's shared minimum, then scrolls
vertically instead of truncating rows. With no registered metrics it shows a
hint naming `set_devtools_metrics`. Keep values preformatted and cheap to clone—DevTools never invokes host callbacks while
rendering.

The App tab is deliberately not focusable, so clicking it never pulls focus off
whatever the app had focused - often the very thing being inspected. Its
overflowed rows are reached the two ways that need no focus: the mouse wheel,
and `PageUp` / `PageDown` via `ScrollView::ambient_page_scroll`. Ambient scroll
is a last-resort fallback, running only after widget, bubble, command, and
framework dispatch all decline the key, and only when the pane can actually move
in that direction, so the host app keeps first claim on its own page keys.

One caveat: ambient page scroll resolves to a *single* target, and declines when
more than one `ScrollView` in the tree opts into it. An app that enables
`ambient_page_scroll` on a scroll view of its own therefore loses page-key
scrolling on it while the DevTools App tab is open. Nothing scrolls to the wrong
place - the fallback simply stands down - and the wheel is unaffected on both.

The overlay and sampling slightly perturb the workload, so use tracing or a
benchmark for final comparisons.

### Inspect a widget and its input

Press `Shift+F12` (`inspect_widget`), or `Pick a widget` in the Inspect tab, and click a
cell. The arrow keys move the pick, `Shift+Up` and `Shift+Down` go to its parent
and back, `Enter` takes it and `Esc` cancels. The app sees none of this input, so
picking never moves focus or presses a button. `cargo run --example inspector
--features devtools` is a small app to try it on.

The widget that would get a click on that cell is tinted on the screen for as
long as the tab is open, or until `Unpick`. The tab describes it:

- `Widget` leads from the root component to it. Click an underlined step to look
  at that parent instead.
- `Size` is its whole rectangle. When an ancestor clips it, the part left and
  that ancestor follow. For a widget in an overlay, so does what is underneath:
  the overlay `blocks` it when it keeps the pointer from it, and `is over` it
  when it does not.
- `Layout` shows the width and height requested by the widget before the
  parent applies sizing policies, the slot passed into reconciliation, and
  any resolved minimum or maximum bounds in cells.
  Compare the slot to `Size` to see what the widget used.
- `Focus` leads to whatever has focus.
- `View` identifies the component containing the widget. With metrics enabled,
  it shows how often that instance ran `view()` over the last 60 recorded
  frames, its slowest call, and the latest memo miss in that window. Two
  instances of the same type have separate counts. A frame records up to
  512 calls. The panel marks the totals as sampled if it reaches the cap.

The control command `inspect` includes the same geometry in `layout` and the
component name in `owner`. Its `view_profile` includes total and peak times in
microseconds. It is null until a frame has been recorded. Inspecting a cell
through the control socket leaves timing collection off when the panel is closed.

The pick is a cell, not a widget. Close the modal, scroll or resize, and the tab
describes what is there now.

While the tab is open it also follows the app's last key, press, wheel, text or
paste: the widget it was sent to, what took it when that was something else, and
each step up to the frame that shows the result. A step is a component's update,
the wait for a command that update started, a layout or a paint. Waiting is drawn
as a thin line and work as a thick one. Pointer movement is left out, and typed
text never appears: a plain character shows as `Character key`. The panel grows
for a longer trace and keeps that height until you pick again or click its top
border. With the tab closed nothing is recorded.

With `devtools` compiled in, an automation ID also remembers the call that
assigned it, which [`lipan debug`](debugger.md#find-the-code-of-a-control) reads.
Each assignment stores a few pointers and formats nothing until the widget is
inspected. Without the feature, none of this is compiled.

For runtime spans and timing events, enable instrumentation and install a
subscriber in the app binary:

```toml
[dependencies]
tui-lipan = { version = "*", features = ["profiling-tracing"] }
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
```

```rust
tracing_subscriber::fmt()
    .with_env_filter("tui_lipan=trace,tui_lipan::perf=trace")
    .init();
```

The feature emits spans and events for full, layout-only, and paint-only frames,
drawing, reconciliation, and `DocumentView` formatting/cache work. A CPU profiler
should use an optimized build with debug symbols so inlined hot frames remain
visible.

Measure startup separately from steady-state rendering. Terminal capability
queries and readiness probes must have short bounds; otherwise a silent PTY or
test harness can look like a slow first frame even when no app view is running.

## Benchmarking

### Regression gate

Run the gate after changing rendering, layout, reconciliation, event routing or frame pacing:

```bash
python3 scripts/perf_gate.py check             # Exact counts against the committed baseline
python3 scripts/perf_gate.py check --json      # The same report for tools
python3 scripts/perf_gate.py time origin/main  # Elapsed time against a local revision
```

Both commands drive a release build of [`benches/perf_gate.rs`](../benches/perf_gate.rs). Each
workload sends real events to a 120×40 `HostedApp`, waits until the expected text or change is in a
presented frame, then lets follow-up frames settle. The host advances the app only for an event, a
wake, a presented frame or the deadline the app asked for. An app that spins, exits or never
answers fails with the workload and step.

| Workload | Interaction |
| --- | --- |
| `type_in_prompt` | Type into an `Input` beside a 2,000-row `List` and a document |
| `hold_arrow_in_list` | Repeat Down every 3 ms, faster than the frame rate |
| `hover_static_text` | Move the pointer where nothing reacts, which must paint nothing |
| `wheel_transcript` | Scroll 160 Markdown messages |
| `stream_reply` | Append to the last message while following the end |
| `resize_transcript` | Alternate between two widths |
| `navigate_lazy_transcript` | Jump to a distant search hit, move Down one message, prepend 256 older messages, then resize |
| `stream_lazy_code` | Follow the end of a lazy transcript while adding one Rust statement per frame |
| `terminal_log_line` | Feed one of four terminal panes two lines, 3 ms apart, then rest |

The lazy workloads start with 100,000 variable-height Markdown messages in
[`lazy_children_indexed`](widgets/layout.md#building-rows-on-demand). The app supplies
precomputed search hits so the gate measures navigation and rendering. The first
visible row must show the expected message after a jump, Down and a history load.
The gate enables `syntax-lipan` and checks that the new statement in the open
Rust fence appears with distinct token colors.

**`check`** counts 32 interactions after a warm-up. CI's Performance job runs it on Linux.

| Metric | Fails above | Meaning |
| --- | --- | --- |
| `allocations`, `allocated_bytes` | 1.05 × baseline | Requests on the UI thread, with reallocations at full size |
| `frames` | Baseline | Frames presented, including those after the answer |
| `damaged_cells` | Baseline | Cells the host has to redraw |
| `wait_us` | Baseline | Time on the controlled clock between an input and the frame that answers it |

Runner speed cannot change these numbers. Steps start on a fixed schedule, not after the previous
answer, so a late frame cannot hide by delaying the next input. The allocation slack is for changes
in `std` and in dependencies, which CI resolves without a lockfile. A failure lists the
[`alloc-probe`](../src/alloc_probe.rs) phases that grew. `paint and rest of frame` holds what no
other phase claims.

If a cost is intended, run `check --update` and justify the change to `benches/perf_gate.json` in
the PR. The baseline is absolute, so small increases in several PRs add up to a failure. `improved`
passes. Update the baseline to keep the gain.

**`time`** is opt-in because elapsed time depends on the machine. It builds the revision with the
working tree's workloads and `--locked` dependencies, then alternates 20 pairs of processes. A
revision that needs other dependencies fails to build and is not compared. For the p50 and p95 of
each workload it prints the median ratio and exact one-sided 95% bounds. Lower bounds are corrected
for the number of comparisons. A regression has its lower bound above 1.10. A pass has every upper
bound at or below it. Anything else is `inconclusive`. Pin a quiet core with `--cpu N` or raise
`--rounds`. On a clean tree, `time HEAD` shows the noise of the machine.

| Exit status | Meaning |
| --- | --- |
| 0 | Pass |
| 1 | Regression |
| 2 | The gate failed to build, run or compare. `--json` reports `"status": "error"` |
| 3 | Timing was inconclusive |

To see a failure, inject a regression with `check --fault allocations`, `damage` or `wait`, or with
`time HEAD --fault time`. CI adds `--self-test`, which requires each `check` fault to fail its own
metric and no other workload, and the counts to stay the same on a slowed host.

The gate does not cover work on other threads, native terminal output bytes, startup or
retained memory. See [editor and collection checks](editor-work.md) for work that must not grow with
document size. Keep the workloads compatible with older revisions, since `time` builds them there.

### Criterion and process benchmarks

Use `TestBackend` with a fixed viewport to benchmark application messages and
view/reconcile/layout work without terminal variance. Construct and warm the
backend outside the timed loop, then benchmark representative mutations such as
a streamed update, cache miss, width change, reorder, or far scroll jump. Call
`capture_frame()` when the benchmark should include backend painting.
For repeated captures, `capture_frame_into(&mut frame)` reuses the cell strings.
The `render_frame` benchmark measures both paths alongside hosted rendering,
ANSI encoding and recording. The [row study](rendering/experiments/row-reuse.md)
separates painting into recycled storage from detecting changed cells. In `document_view_wrap`, alternating between two
widths measures cache reuse. The resize sweeps measure fresh wrapping.

Use a separate PTY/process harness for startup, ready-frame latency, aggregate
CPU, and resident memory. Keep data, features, viewport, power state, terminal,
and build profile constant between comparisons.

tui-lipan's Criterion targets are:

```bash
cargo bench --bench document_view_markdown --features markdown
cargo bench --bench render_frame
cargo bench --bench render_frame --features terminal -- hosted/terminal
cargo bench --bench text_area_reconcile
cargo bench --bench text_area_reconcile --features syntax-syntect -- 'syntax_(edit|switch)'
cargo bench --bench document_view_wrap --features markdown
cargo bench --bench scroll_view_rich_children --features markdown
cargo bench --bench scroll_reorder_reconcile
cargo bench --bench list_rows
cargo bench --bench search_palette
cargo bench --bench image_backdrop --features terminal-images
cargo bench --bench terminal_snapshot --features terminal -- terminal_resize
cargo bench --bench terminal_snapshot --features terminal -- terminal_ingest_program
cargo bench --bench terminal_ingest --features terminal -- program_status_ingest
```

The `search_palette` group times one call to `rank_search_palette_indices`,
including query preparation, fuzzy matching and sorting. It builds the items
outside the timed loop. Cases cover a 64-command palette and 8,192-row
collections of file paths, commands with aliases and descriptions, and Unicode
labels. Each benchmark ID includes the result count and input size so a change
in match coverage is visible when comparing runs. The [typing group](#incremental-typing)
checks full sequences of queries and times preparation separately.

The `hosted/terminal` cases stream styled log lines into one or all four 120×32 panes
of a hosted app. Each pane starts with 5,000 history lines. The one-pane cases use
either an ASCII status or a Unicode check mark. Each iteration processes the output,
advances the app and acknowledges a rendered frame.

The `terminal_resize` group measures resize plus snapshot on persistent 253×64 screens with
5,000 history lines, in primary and alternate buffers. It separates unchanged dimensions from
alternating width and height changes. Repeating `TerminalScreen::resize` with the same clamped
dimensions preserves the cached snapshot and pending paint damage; genuine geometry changes
still resize and reflow normally. Cell-pixel changes use `set_cell_size` independently.
The `terminal_resize_prompt` group alternates the height of a 120-column screen with 50,000
history lines and an active OSC 133 prompt, redrawing the prompt after each resize like a
shell. Height changes keep archived scrollback compact, so they cost about as much as
without a prompt.

The `terminal_ingest_program` group feeds nine checked-in PTY recordings to fresh 80×24
screens with 10,000 history lines. Only `process_bytes` is timed. For comparisons across emulators, use
the [standalone lipan-vt suite](https://github.com/tui-lipan/lipan-vt/tree/main/benches/standalone-vt).

The `program_status_ingest` group compares OSC 7501 enabled, disabled with an empty store,
and disabled with a retained working record. It ingests 256 KiB of ordinary log output or
1,000 progress reports into a fresh 200×60 screen with 5,000 history lines. Screen creation
and initial retained-record setup are outside the timed loop; ingestion, event draining and
screen destruction are timed. This matches Rozi's original ingestion benchmark inputs and
measurement loop. An empty disabled store skips the status scanner, while a disabled store
with records still observes prompt and reset lifecycle events. Report enabled overhead against
the empty disabled case from the same revision and run.

### Save-to-frame latency in `lipan dev`

On Unix, run the benchmark in a quiet checkout with a fixed Rust toolchain.

```bash
cargo build -p lipan-cli
python3 scripts/bench-dev-reload.py target/debug/lipan --samples 20
python3 scripts/bench-dev-reload.py target/debug/lipan --samples 20 --reply
```

The benchmark copies [the draft example](../examples/dev_reload.rs) into a
temporary Cargo project, launches a private PTY and types a draft. It changes
the heading for each warm sample, then makes the heading compute the draft
length and tests that another keystroke changes it. Every replacement must
preserve the draft. The initial launch and the logic edit are reported
separately from the warm label median and nearest-rank p95.

`total` uses one monotonic clock from closing the edited file through the
first synchronized PTY frame containing the new heading. It excludes any
delay between terminal output and physical display. Compare it with `ready`,
the supervisor's readiness observation. Reload events divide each attempt
into detection and debounce, Cargo, handoff (including checkpoint and
shutdown), and replacement startup. Detection, startup and readiness are
estimates since the script aligns the supervisor clock to the return of
the process launch.

The default PTY is silent. Its first handoff still waits up to 500 ms for
the outstanding startup reply. Later basic fullscreen launches can
[reuse the default capabilities](DESIGN.md#native-development-reload)
until the session ends or the probe requirements change. Restart `lipan dev`
to renegotiate if a previously silent terminal becomes responsive.
Use `--reply` to simulate a local terminal that answers the DA1 ordering
query on startup and exit. It leaves all other queries unanswered.

Keep the sample count, profile overrides, parallelism and target cache
consistent. The first run with an empty benchmark target includes cold
dependency builds. Subsequent runs reuse those dependencies. Compare
distributions under the same conditions and avoid absolute CI thresholds
that depend on the machine.

### Drag-and-drop Base64 and provided FileTree paths

Run `./scripts/compare-dnd-file-tree` in a Git checkout containing `03420e73`.
It builds that revision's private helpers and your working tree's versions in
one temporary release binary. The old path helper uses `typed-path` 0.12.3
only in this comparison. The script checks decoded bytes, OSC 72 frames and resolved paths
before timing, alternates execution order, discards two warmup pairs and
reports medians over 15 pairs.

This run used `taskset -c 2 ./scripts/compare-dnd-file-tree` on x86-64 Linux,
Intel Core Ultra 5 338H, Rust 1.96.1. Times exclude rendering and I/O.

| Operation | Baseline | Updated | Speedup |
|---|---:|---:|---:|
| Decode 4,096 encoded bytes in one call | 27,543.0 ns | 955.6 ns | 28.8× |
| Same message in 47-byte chunks | 28,186.1 ns | 2,596.8 ns | 10.9× |
| Same message one byte at a time | 29,923.1 ns | 19,445.7 ns | 1.5× |
| Write 3,072 raw bytes as an OSC 72 stream | 2,973.5 ns | 711.7 ns | 4.2× |
| Same stream in 47-byte chunks | 6,822.1 ns | 2,179.0 ns | 3.1× |
| Provided path under a POSIX root | 479.3 ns | 66.6 ns | 7.2× |
| Windows drive | 2,009.7 ns | 88.7 ns | 22.6× |
| UNC share | 1,396.2 ns | 76.2 ns | 18.3× |
| Verbatim drive | 953.6 ns | 79.6 ns | 12.0× |

Each message starts a fresh decoder or writer with a reusable output buffer.
Single-byte calls exercise the carry buffer and leave no complete blocks for
bulk decoding. The writer emits the header and Base64 directly into the
output buffer and retains up to two bytes between calls.
Path times average six inputs including Unicode and parent traversal. Each
attempt resolves a path against a prepared root. Successful lookups also read
the parent and file name and strip the root prefix.

### Fuzzy palette ranking

Run `cargo bench --bench search_palette` for the one-shot helper and the
incremental index. The first table compares `rank_search_palette_indices`
at `72f42cf9` against `43638959` with the same one-shot benchmark added
and `nucleo-matcher` 0.3.1. Both optimized builds ran on one pinned Intel
Core Ultra 5 338H core on x86-64 Linux with Rust 1.96.1 and default features.
Criterion used 24 samples after a 500 ms warmup and a two-second measurement
window per case. Times include query compilation and sorting. They exclude
rendering and worker dispatch.

| Input and query | Matches / rows | Previous (µs) | lipan-match (µs) | Speedup |
|---|---:|---:|---:|---:|
| Commands, `git` | 24 / 64 | 11.78 | 2.41 | 4.88× |
| Paths, `xyz` | 0 / 8192 | 300.87 | 88.41 | 3.40× |
| Paths, `094spl` | 11 / 8192 | 324.39 | 94.60 | 3.43× |
| Paths, `spl` | 2048 / 8192 | 675.43 | 183.76 | 3.68× |
| Paths, `rs` | 8192 / 8192 | 2,549.90 | 194.81 | 13.09× |
| Paths, `src render` | 2048 / 8192 | 1,535.09 | 462.22 | 3.32× |
| Commands, `git` | 3072 / 8192 | 1,597.73 | 289.02 | 5.53× |
| Cities, `cafe` | 1024 / 8192 | 2,232.86 | 553.80 | 4.03× |

The geometric mean speedup was 4.61×. The dense case benefits from
borrowing labels, avoiding highlight buffers and sorting equal scores
together. A counting allocator measured 16,403 allocation and reallocation
calls before and 16 after, requesting 3,484,458 and 393,400 bytes respectively.
A stripped release executable ranking 1,129 repository paths shrank from
1,095,760 to 859,016 bytes. All 25 queries in that probe returned the same
sets of source indices with a median speedup of 3.60×. Ranking changed for
some queries because the new scorer rewards word starts and filenames.

Matching and collecting highlights alone gave smaller gains on several
inputs. Across the six path and city queries, the ratio of median times
ranged from 1.43× to 7.50× against the original per-row UTF-32 conversion
path. With Nucleo's input preconverted and lipan-match using raw strings,
the range was 0.72× to 7.27×. Nucleo won for `xyz`, `094spl` and `cafe`
in that comparison. These probes compiled each query once, reused the hit
buffer and interleaved 21 rounds of 12 passes per case.

A second run added `Matcher::indices_prepared` to compare both matchers with
precomputed fields. Ratios against preconverted Nucleo were 4.71× for `xyz`,
5.00× for `094spl`, 2.06× for `spl`, 7.47× for `rs`, 4.81× for `src render`
and 13.17× for `cafe`. The last case benefits from caching Unicode folding.
These figures exclude building the two sets of prepared fields.

#### Incremental typing

The `typing` group compares two ways to rank 8,192 path labels with
lipan-match. The rescan scores every raw string on each key. The index
prepares each label and reuses the complete set of previous matches when
safe. Both reuse output storage and sort the full result on each keystroke.
The benchmark asserts identical rankings and scores at every step.

| Six keys in sequence | Full rescans (µs) | Warm index (µs) | Speedup |
|---|---:|---:|---:|
| `s` through `search` | 1,322.87 | 861.37 | 1.54× |
| `0` through `094spl` | 611.20 | 104.91 | 5.83× |

Preparing the index from shared labels took 209.78 µs separately. A broad
first query still scans all fields. Selective queries gain more because
each new key leaves fewer fields to score. Indexing uses additional memory
for field metadata, folded Unicode text and the last set of results.

### Unix PTY reads

Run `cargo bench --bench terminal_pty --features terminal` on Unix.
The child writes a three-byte echo per key. Compare a single key with eight
keys in one write and in eight separate writes. The percentiles measure
the time from the first input write to the reader callback for the final
echo. They exclude screen updates and drawing. The other cases send two
million short lines through newline expansion and 64 MiB without newlines.
Compare throughput, output events, parent process CPU and voluntary context
switches alongside latency. A context switch may reflect other waits in the
process. Repeat runs on the same cores before drawing conclusions.

To measure a host with many idle PTYs and one active input at a time,
run `cargo bench --bench terminal_pty --features terminal -- --sessions=64`.
Try 16, 64 and 256 sessions in separate processes. Check descriptor and
process limits first. Startup includes spawning the shell, setting raw mode
and waiting for each child's ready byte. The host samples its CPU time and
voluntary context switches over 250 ms of idle time, then times 2,048
single-key echoes in rotation. Exit time runs from the first quit command
until every child has reported status zero. On Linux the first line also
reports host threads, open descriptors, resident memory and virtual address
space before the idle interval. These counts exclude the children.

### Standalone terminal throughput

Run the [four-engine benchmark](https://github.com/tui-lipan/lipan-vt/tree/main/benches/standalone-vt)
to compare lipan-vt, alacritty_terminal, libghostty-vt and rio-vt directly.
Each engine runs in a separate release executable. From the lipan-vt repository root on
Linux, pick an available logical CPU and run

```sh
python3 benches/standalone-vt/run.py --build --cpu 6
```

Local results go to `target/standalone-vt-results/`. The
[reference data](https://github.com/tui-lipan/lipan-vt/tree/main/benches/standalone-vt/results)
includes the raw trials, median rates, exclusions and verification for each case.
In the historical 0.1.1 run on a Ryzen 7 9700X, lipan-vt led 52 of 67 ingestion cases where all four engines
were ranked. It led 63 of 80 including cases with one engine excluded.
Read size matters. With numbered Japanese lines, lipan-vt led at 4 KiB
(1,017 MiB/s) and came fourth at 64 bytes (191 MiB/s).

The earlier [standalone ingestion comparison](terminal/experiments/standalone-ingestion.md)
includes per-trial measurements for lipan-vt, rio-vt and the tui-lipan adapters.
Use the same input bytes, chunk sizes, viewport and history limit for each engine.
Time the feed loop separately from snapshots, input latency and display.
For host workloads, repeat the comparison with output recording and protocol
observers enabled. Check transaction boundaries and classifications as well as
the final text. [Fragmented reads and output recording](terminal/experiments/fragmented-reads-and-recording.md)
shows how linking all engines changed the cost of a long byte comparison.
Compare [repeat commands and literal output](terminal/experiments/split-reads-and-repeats.md)
when a benchmark spends most of its time filling rows.
For [insertion and redraw benchmarks](terminal/experiments/insert-and-redraw.md),
check the emitted bytes. Bash Readline can choose different commands for the same
edit depending on `TERM`. Compare [character shifts and backspaces](terminal/experiments/character-shifts.md)
at the original editing boundaries as well as fixed read sizes. A single word motion
can become a long string of backspaces that a one-byte read cannot batch.

For [Rozi output measurements](terminal/experiments/output-pipeline.md), record
the starting cursor position and row contents. Test a fresh row and a row after
a resize or Unicode prompt. Clear the previous timing marker before measuring
a specific prompt. Keep an uninterrupted stream as a separate workload.

For [Unicode rows](terminal/experiments/unicode-rows-and-latency.md), vary how often
the consumer reads the viewport. A loop that only feeds bytes can miss work
deferred until the first frame. For the historical end-to-end input comparison see the
[paired latency gate](native-terminal-readiness.md#paired-latency-gate).

### Terminal history and replay

See [Native replay and throughput](terminal/experiments/native-replay-and-throughput.md) for
comparisons with Alacritty, Ghostty and standalone rio-vt. Include a numbered version
of each repeated record when estimating how a change will affect real logs.

`terminal_lifecycle` runs each workload in a fresh process so retained
allocator pages cannot affect another measurement. The optional filter selects a substring of the case ID.

```bash
cargo bench --bench terminal_lifecycle --features terminal -- build
cargo bench --bench terminal_lifecycle --features terminal
cargo bench --bench terminal_lifecycle --features terminal -- wide
cargo bench --bench terminal_lifecycle --features terminal -- cyrillic --chunk=64
```

By default each batch is one read. Use `--chunk=N` to split each batch into
reads of at most N bytes during `fill` and `roll`, including cuts inside UTF-8
and escape sequences. This keeps the original batch boundaries and leaves
`restore` unchanged. Compare digests with the same case at `chunk=batch`.

For dense styling, compare `/dense/active` and `/dense-counter/active`.
The first repeats one identical line. The second replaces its first four
columns with a changing counter, keeping the remaining 116 color changes.
Try both with `--chunk=64`. A read containing several identical, complete
SGR lines can reuse the parsed cells. A partial line or a different counter
requires fresh work. For a session, time server export, transfer and client
parsing separately and check the first frame and both endpoints' history.
Server export alone does not measure reattachment.

Each 120×32 screen receives two passes of 50,048 lines in batches of 128, first
filling a 50,000-row history and then replacing it. The cases cover styled build
logs, short ASCII, full-width rows, Unicode with links, pseudorandom printable
text and a style change in every column. Repeat runs and alternate case order
when comparing revisions. The probe prints one record per process.

The `wide` filter runs two 112-column cases. Compare repeated CJK with a
changing counter (`wide`) against independent ideographs (`wide-distinct`).
The latter tests reflow when rows share little text. Use `accents` for Latin
text and `clusters` for combining marks, emoji sequences, flags and symbols.
The `emoji` case enables DEC 2027 and mixes standalone glyphs, skin tones,
variation selectors, flags and joined families. Compare `fill`, `replay`,
`saved` and `restore` to separate segmentation from replay encoding and parsing.
Use `clustered-latin` for exactly the `accents` bytes with DEC 2027 enabled.
The `cyrillic` and `simple-emoji` cases also enable clustering and fill 112
columns with independent letters or two-column emoji. Compare them with
the joined sequences to isolate the cost of checking grapheme boundaries.
These randomized cases advance a fixed seed across batches and feed
the same input on each pass. Generation precedes the timers. The source
bytes remain resident, so compare RSS growth from `initial` within each case.

- Linux RSS in KiB includes both Rust and native allocations. `initial` is before
  feeding, `live` after both passes, `awake`
  after scrolling and `read` after exporting all text. Unavailable readings print `-`.
- Times are in microseconds. `fill` and `roll` each ingest `input` bytes.
- `resume` times writing a prompt and taking a snapshot. `wake` jumps to the
  oldest row and snapshots it. `scroll` measures 250 three-row advances and
  snapshot text hashing. `frames` measures 250 single-cell edits with snapshots.
- `export` reads all text. `replay` serializes `saved` bytes and `restore` feeds them
  into a fresh screen. `resize` measures a 120→90→120 column round trip. Compare
  retained row counts (`lines`, `resized`) alongside times because reflow at the
  history limit can discard rows.
- Within one build compare the text digests of the scrolled views (`view`),
  exported screen (`output`), restored screen (`restored`) and resized screen
  (`reflow`). `wire` hashes the replay bytes. Distinct streams can restore the same text.

### Reduce resident code pages on Linux

If the executable mapping dominates memory in `/proc/PID/smaps`, try
placing the functions a session uses next to each other. Linux may then
need fewer resident pages to run the same code. Check the mapping with
execute permission and compare its PSS (proportional set size) between
builds. Heap allocation and on-disk binary size can stay almost unchanged.

This optional experiment uses GNU nm, Valgrind Callgrind and the ELF LLD
linker on x86-64 Linux. Run a representative session of your app and quit
normally. Include startup, navigation and common updates. Use disposable
app state if the session can change user data. The example assumes Cargo's
default target directory and a compiler driver that invokes LLD.

```bash
set -euo pipefail
app=my-app
dir=$(mktemp -d)
export CARGO_PROFILE_RELEASE_STRIP=none
cargo rustc --release --bin "$app"
bin="target/release/$app"
cp "$bin" "$dir/baseline"
valgrind --tool=callgrind --demangle=no --compress-strings=no \
  --callgrind-out-file="$dir/calls" --log-file="$dir/log" "$bin"

awk -F= '/^fn=/{print $2}' "$dir/calls" | LC_ALL=C sort -u > "$dir/used"
nm -n --defined-only "$bin" |
  awk 'NR==FNR{used[$1]=1;next} $2 ~ /^[tT]$/ && $3 in used {print $3}' \
  "$dir/used" - > "$dir/order"
test -s "$dir/order"
cargo rustc --release --bin "$app" -- \
  -C "link-arg=-Wl,--symbol-ordering-file=$dir/order"
```

LLD moves the selected functions to the front in their original relative
order. Compare `$dir/baseline` and `$bin` outside Valgrind, including paths
you didn't exercise while recording. Measure latency as well as PSS.
Regenerate the order file when the source, compiler or build flags change.
A profile from one application is unlikely to fit another.

### Criterion baselines

Save and compare a baseline with Criterion's standard flags:

```bash
cargo bench --bench document_view_markdown --features markdown -- --save-baseline stable1
cargo bench --bench document_view_markdown --features markdown -- --baseline stable1
```

Read Criterion results by relative change and confidence interval, not one
absolute run. Treat very small changes as noise unless they reproduce; warm up,
alternate comparison order, and rerun before drawing conclusions.

For `DocumentView`, optimize cache misses first, width-driven reflow second, and
warm unchanged renders last. The warm path is already expected to be cheap.

The `hosted_streaming_reply` case in `scroll_view_rich_children` measures a key event
through presentation of a 122×38 frame. It updates the last of 320 Markdown messages
with a roughly 20 KiB reply and a unique suffix on each frame. Auto-height measurement
and display can share a live formatted document for the built-in plain and Markdown
formatters. Custom formatters keep their separate `measure_format` path.

## Checklist

- Does idle avoid unnecessary app-driven frames when no cursor, spinner,
  transition, or effect is active?
- Do high-frequency callbacks use the smallest correct `Update`?
- Does user scrolling remain widget-owned?
- Are expensive children keyed and memoized by semantic content only?
- Are large props shared and compared without temporary allocations?
- Are histories, outputs, caches, and pending work bounded?
- Is blocking work command-driven, cancellable, and coalesced?
- Was the change measured in a release build with representative data?

## Native terminal graphics

Natural-size Kitty sources use a backend-owned retained host scene. Source revisions reuse the
same host image ID. Unchanged placements emit no commands on an unrelated full-tree paint;
geometry or source changes refresh only the affected persistent placement IDs. Producer
retransmission deletes its old direct and virtual placements; an explicit new placement can reuse
the source upload ID but starts a new placement lifetime. Visible scanline intervals merge into rectangles. An unobstructed pane-sized image needs one native region. More
than 512 regions selects the existing composed renderer.

Terminal input classification comes from completed parser operations through `TerminalMutation`.
A query or incomplete upload does not request visual work. Live screen handles register weak
runner wakeups instead of imposing a frame-rate poll while quiet. A handle outliving its runner
returns to the compatibility polling path. Output an application forwards from another thread,
such as a multiplexer client receiving pane frames, arrives through `CommandLink` and wakes the
loop the same way, so it presents in the next frame slot rather than after the idle timeout.

`Update::terminal_graphics()` sends the scene diff directly when the last successful native
presentation plan remains valid, without painting the cell tree. Layout, terminal and overlay
geometry, effects, backdrop generations, measured host cells and capabilities invalidate the plan.
Composition and unsupported scenes widen to terminal paint automatically. Unchanged native panes
also retain their full presentation plans during partial text-row paints elsewhere in the tree,
so image-bearing trees no longer categorically require a full paint.

Continuous terminal output, graphics, pointer motion, drags and animations share phase-preserving
frame deadlines. Late frames skip slots without moving the phase. Input opens a 50 ms answer
window; layout and full updates can present immediately.

`TerminalScreen::set_presentation_token()` associates application sequences with retained state.
`Context::observe_terminal_presentations()` batches reports after successful, undiscarded host
writes. Parsing, captures and recording renders do not report presentation. Transport coalescing
and producer pacing belong to the session application.

Foundation validation on 2026-10-13 used `terminal_patch_layers` with native and composed modes in isolated
Ghostty windows at 980×720, scale 1, JetBrainsMono NF. Image-only, text-overlay, and block-overlay
captures each matched exactly in a 330×215 region at offset 0,20, with zero differing pixels out of
70,950. A separate instrumented debug run confirmed native commands reached the host. Three
unchanged `n` actions emitted zero additional image uploads or placements; the 192 TTY bytes were
ordinary frame/chrome output. This is correctness and traffic evidence for this fixture, not a
high-rate FPS, CPU, memory, or browser benchmark. The command counter was injected only into the
owned fixture executable and excluded Ghostty.

The measured debug executable had SHA-256
`80770ed728c6a55949ec55aeab0985aa3b9b8e1df148edfc9d995160eb05768a`.
It was built from base `35de344` with the foundation worktree changes before the checkpoint
commits. These measurements do not describe a published release or the later full pipeline.

Continuous terminal output, graphics, pointer motion and drags, paint updates, and framework
animation ticks share one presentation deadline. Animation ticks that need layout or a new view
also use that deadline. Explicit layout/full updates and input answer windows remain immediate.

### Terminal graphics aggregates

`terminal_graphics_metrics()` reports counters for parsers and host backends on the calling UI
thread: mutation classes, native source and placement changes, rectangle counts before/after
merging, direct graphics presentations and widened paints, committed graphics command bytes,
frame attempts, cell paints, successful host writes and abandoned frames. `TerminalGraphicsMetrics`
serializes with `terminal-serde`. Read it on demand or publish selected values through DevTools;
no per-frame logging is enabled.

Native operations and command bytes count only successful scene commits. An intermediate cell
flush does not increment presented FPS. Successful frame intervals retain a bounded window of
1024 samples and report p50/p95/p99/max in microseconds. `compose_us` measures normal frame time
excluding backend flushes; `host_write_us` measures backend flush duration, including failures.
Use an outgoing-wire trace for actual partial-write traffic and whole-process sampling for CPU,
RSS/PSS and producer/page-cache memory. These counters do not measure producer work before PTY
output or GPU scanout completion.

## Binary editing

For large in-memory files, keep a [HexBuffer](widgets/input.md#hexarea) in
component state and use `HexArea::on_delta`. Reusing the event's buffer gives
the editor a constant-time identity check. Rebuilding equivalent input from
a different allocation can require a byte comparison. The first delta indexes
the original allocation in 4 KiB pages. Each edit copies the page descriptors
and replaces the affected page. Insertions and deletions adjust following
offsets. Untouched pages can keep the original allocation alive. Rendering
reads visible bytes directly. Saving can stream `buffer.chunks()`.

The following Linux sample used the unoptimized test profile with debug
symbols off. Each process sent 100 alternating B and C hex keys to a 10 MiB
document through `TestBackend`, starting with a selection. One key is one
edit, so this replaces 50 bytes. Timings include key dispatch, component
updates and layout. Each probe then undoes all 100 steps and redoes them,
checking every byte, the cursor and the anchor.

| Output callback | Payload copied | Snapshot requests | Median per key | p95 per key | Peak RSS through typing |
| --- | ---: | ---: | ---: | ---: | ---: |
| `on_delta` | 409,600 B | 0 | 202 µs | 238 µs | 62,756 KiB |
| `on_change` | 1,048,576,000 B | 100 | 815 µs | 952 µs | 82,940 KiB |

Test-only counters measure byte payloads at the editor's copy sites, excluding
page descriptors, allocation metadata and initial input construction. RSS is
the process high-water mark from `/proc/self/status`, including initialization
and the test harness. Timings and RSS vary with hardware and load. Both paths
use the same 64 KiB default undo/redo budget. The contiguous results measure
the current compatibility callback with delta history.

Run each probe separately for independent RSS readings.

```bash
cargo test --lib measure_hex_delta -- --ignored --nocapture
cargo test --lib measure_hex_contiguous -- --ignored --nocapture
```
