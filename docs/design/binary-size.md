# Binary size

Downstream apps should not ship specialized widgets they never construct.
Applications keep the same builders, macros and features. Apps that use a
widget still pay for its implementation.

## Measure a downstream app

Run this from the repository root on Linux with Rust and GNU binutils installed.

```bash
./scripts/size-probe/check
```

The probe builds a small standalone Cargo workspace against the local framework.
It mounts a real component with the native runner but never starts it. Each row
reports the stripped executable in bytes, including Rust, the framework and its
linked dependencies. The terminal row enables the `terminal` feature while the
component still displays only a label.

The check also inspects the unstripped symbols. The flowchart control must
contain its renderer, and the `TextArea` editor control must contain its
renderer and key handler. The collections control must contain the `List` and
`Table` renderers, the charts control must contain the `Chart`, `Sparkline`
and `Heatmap` renderers, and the tabs control must contain the
`DraggableTabBar` renderer, reconciler, measurer and drag handler. Non-diagram
builds must omit the specialized diagram renderers and document diagram
rasterizer. All eight probes must omit document measurement, reconciliation
and theme resolution. Non-editor builds must omit the `TextArea` renderer,
reconciler, key handler, clipboard context and Vim dispatcher. Builds without collections must
omit `List` and `Table` measurement, reconciliation and rendering. Builds
without charts must omit the same stages of the three chart widgets. Builds
without `DraggableTabBar` must omit its measurement, reconciliation, rendering,
viewport layout and drag handlers, and builds without `HexArea` must omit its
measurement, reconciliation, rendering, key and drag handlers, pointer hit
testing and `HexHistory` edit/replay methods. If a toolchain starts inlining or
renaming these functions, inspect the controls before interpreting a missing
symbol as savings.

## Regression thresholds and reports

The Binary size workflow checks changes to the framework, macro crate and
probe on pull requests and pushes to main. You can also run it manually.

`./scripts/size-probe/check` wraps `scripts/size_gate.py check` and enforces
the stripped executable budgets committed in
`scripts/size-probe/thresholds.json`:

- **Pinned toolchain and host:** `thresholds.json` pins Rust `1.96.1` on
  `x86_64-unknown-linux-gnu`. When `RUSTUP_TOOLCHAIN` is unset and `rustup` has
  the pinned toolchain installed, the gate selects it automatically. Otherwise
  it exits with status `2` unless `--allow-toolchain-mismatch` is passed for an
  advisory local run. Only the pinned compiler and host can update the file.
- **Thresholds:** each probe records its measured `baseline_bytes` and a
  `max_bytes` budget (`+1.0%` slack to absorb minor dependency patch noise while
  catching unused-widget or dependency regressions). Exceeding `max_bytes` or
  failing any positive or negative symbol control exits with status `1`.
- **Reports:** pass `--json`, `--json-out <path>`, or `--markdown-out <path>`
  to export machine-readable or Markdown tables. When `GITHUB_STEP_SUMMARY` is
  set in CI, the Markdown table is appended automatically.
- **Updating budgets:** after an intentional size change or optimization on the
  pinned toolchain, run `./scripts/size-probe/check --update` (which refuses to
  write if any symbol control fails) and explain the diff in the PR.

Unit tests for threshold evaluation, symbol controls, toolchain pinning and
reports live in `scripts/test_size_gate.py` (`python3 -m unittest scripts.test_size_gate`).

For comparisons use the same probe source, probe lockfile, compiler, target,
linker and flags on both revisions. The probe has its own ignored Cargo.lock.
Record any dependency changes when comparing across releases. Use the same
method on an application that exercises the affected widgets before making
distribution decisions.

## December 2026 measurements

Linux x86-64 GNU, Rust 1.96.1, release optimization, ThinLTO, one codegen
unit and abort on panic. The starting revision was `9552c06f` (0.57.0).
The two columns use identical application code and dependency versions.

| Probe | Before (bytes) | After (bytes) | Saved |
| --- | ---: | ---: | ---: |
| Label, default features off | 5,900,264 | 5,100,168 | 13.6% |
| Label, default features | 6,348,088 | 5,547,640 | 12.6% |
| Label, only `terminal-rust` | 6,268,040 | 5,467,432 | 12.8% |
| One flowchart, default features off | 5,901,832 | 5,284,776 | 10.5% |

### Why the label kept diagrams

The shared layout and paint matches referenced all seven diagram implementations.
Each diagram now binds its measurement and reconciliation functions when it
becomes an element. The runtime node carries its paint function. This saved
380,272 bytes in the minimal build.

A second path remained. A custom document formatter can produce diagrams even
when Markdown is disabled. The shared document planner therefore kept the
rasterizer and graph routing code reachable. Binding planning and painting at
`DocumentView` construction saved a further 419,824 bytes. Both the main
renderer and separate scrolling surfaces use the same paint function.

The trade-off is two function pointers in each boxed diagram element and one
in its node. A document widget and its node each store a reference to a shared
function table. Calls through these pointers occur per widget, outside the
cell loops. No new heap allocation is required. These measurements cover file
size only. Check frame times and memory before extending this pattern to
frequent controls such as lists or editors.

## Dropping unused `TextArea` editor code

Linux x86-64 GNU, Rust 1.101.0, release optimization, ThinLTO, one codegen
unit and abort on panic. The starting revision was `0a929ea3` (0.60.0).
The two columns use identical probe source, probe lockfile, flags and
dependency versions.

| Probe | Before (bytes) | After (bytes) | Saved |
| --- | ---: | ---: | ---: |
| Label, default features off | 5,249,360 | 4,808,128 | 8.4% |
| Label, default features | 5,683,424 | 5,242,720 | 7.8% |
| Label, only `terminal` | 5,627,408 | 5,187,296 | 7.8% |
| One flowchart, default features off | 5,433,296 | 4,991,904 | 8.1% |
| One `TextArea`, default features off (control) | 5,255,360 | 5,264,496 | -0.2% |

### Why the label kept `TextArea`

Shared layout, reconciliation, rendering, input, drag, selection-clipboard and
semantic-action dispatchers called directly into `TextArea` measurement,
wrapping, painting, Vim motion handling, `TextEditor` state and mouse
selection helpers. Even an app that only mounted `Text` kept about 430 KiB
of unused editor code.

`TextArea` and `TextAreaNode` now store a reference to a static
`TextAreaDispatch` table bound at `TextArea` construction, following the same
pattern as `DocumentView`. Shared dispatchers call through that table, so apps
that never construct a `TextArea` let LTO and the linker discard its layout,
reconciliation, rendering, key/paste/Vim/scroll/drag/clipboard handlers,
semantic edit paths and `TextEditor`.

The trade-off is one `&'static TextAreaDispatch` pointer (8 bytes on 64-bit
targets) in each boxed `TextArea` and `TextAreaNode`, plus one pointer in
the transient mouse change record. The sizes of `Element` and `Node` stay
the same. The editor control grew by 9,136 bytes (+0.2%). Dispatch happens
outside line and cell loops and needs no extra heap allocation. These
measurements cover binary size only. Check editor frame times separately
when tuning hot paths.

Type-to-search uses the same `TextAreaDispatch` table to append typing and
paste. Direct calls from shared keyboard handling used to link editor history,
clipboard and Vim helpers even when no app code constructed a `TextArea`.
Attaching the `FocusGroup` modifier also binds a static table for navigation,
memory and search. This adds one pointer to each group's existing allocation
and leaves the sizes of `Element` and `Node` unchanged.

## Dropping unused `List` and `Table` code

Linux x86-64 GNU, Rust 1.96.1, release optimization, ThinLTO, one codegen
unit and abort on panic. The starting revision was `2c38ad42` (0.61.1).
The two columns use identical probe source, probe lockfile, flags, checkout
path and dependency versions.

| Probe | Before (bytes) | After (bytes) | Saved |
| --- | ---: | ---: | ---: |
| Label, default features off | 4,871,176 | 4,708,136 | 3.3% |
| Label, default features | 5,318,872 | 5,156,024 | 3.1% |
| Label, only `terminal` | 5,245,720 | 5,083,160 | 3.1% |
| One flowchart, default features off | 5,055,864 | 4,893,240 | 3.2% |
| One `TextArea`, default features off | 5,314,760 | 5,152,008 | 3.1% |
| One `List` and one `Table`, default features off (control) | 4,930,344 | 4,931,256 | -0.02% |

`List` and `Table` bind measurement, reconciliation and painting through static
tables, following the `TextArea` pattern. Only a few shared calls reached this
code. Selection, hit testing and scroll helpers are small and are still called
directly, so they remain in every build.

The trade-off is one pointer in each boxed `List`, `Table` and their nodes.
The sizes of `Element` and `Node` stay the same. Calls through the tables occur
per widget, outside row and cell loops.

The [performance gate](../perf.md#regression-gate) passed on Rust 1.101.0.
Across 32 interactions, `hold_arrow_in_list` and `type_in_prompt` each
allocated 256 bytes more than the committed baseline. Allocation counts,
frame counts, damaged cells and virtual wait times stayed the same in both
workloads. Machine load made the wall-clock comparison inconclusive.

## Dropping unused chart code

Linux x86-64 GNU, Rust 1.96.1, release optimization, ThinLTO, one codegen
unit and abort on panic. The starting revision was `5baa0cfb` (after 0.61.1).
The two columns use identical probe source, probe lockfile, flags, checkout
path and dependency versions.

| Probe | Before (bytes) | After (bytes) | Saved |
| --- | ---: | ---: | ---: |
| Label, default features off | 4,707,496 | 4,607,904 | 2.1% |
| Label, default features | 5,155,512 | 5,055,552 | 1.9% |
| Label, only `terminal` | 5,082,664 | 4,983,968 | 1.9% |
| One flowchart, default features off | 4,892,600 | 4,793,136 | 2.0% |
| One `TextArea`, default features off | 5,151,368 | 5,051,600 | 1.9% |
| One `List` and one `Table`, default features off | 4,930,616 | 4,830,960 | 2.0% |
| One `Chart`, `Sparkline` and `Heatmap`, default features off (control) | 4,713,672 | 4,714,936 | -0.03% |

`Chart`, `Sparkline` and `Heatmap` bind measurement and reconciliation through
the same wrapper as the diagrams, and their nodes carry the paint function.
Layout hashing, cloning and the semantic summaries are small and are still
called directly, so they remain in every build.

The trade-off is two function pointers in each chart element and one in its
node. Calls through them occur per widget, outside sample and cell loops.
`Sparkline` was the largest inline element variant, so it is now boxed like
`Chart`. Each sparkline element costs one more heap allocation, and
every `Element` shrinks from 864 to 792 bytes. The size of `Node` stays the
same. These measurements cover file size only.

## Dropping unused `DraggableTabBar` code

Linux x86-64 GNU, Rust 1.96.1, release optimization, ThinLTO, one codegen
unit and abort on panic. The starting revision was `c90b1800` (after 0.62.0).
The two columns use identical probe source, probe lockfile, flags, checkout
path and dependency versions.

| Probe | Before (bytes) | After (bytes) | Saved |
| --- | ---: | ---: | ---: |
| Label, default features off | 4,620,448 | 4,512,960 | 2.3% |
| Label, default features | 5,068,256 | 4,960,768 | 2.1% |
| Label, only `terminal` | 4,997,616 | 4,889,664 | 2.2% |
| One flowchart, default features off | 4,805,568 | 4,698,208 | 2.2% |
| One `TextArea`, default features off | 5,076,368 | 4,968,976 | 2.1% |
| One `List` and one `Table`, default features off | 4,844,256 | 4,738,576 | 2.2% |
| One `Chart`, `Sparkline` and `Heatmap`, default features off | 4,727,496 | 4,620,008 | 2.3% |
| One `DraggableTabBar`, default features off (control) | 4,633,744 | 4,634,624 | -0.02% |

`DraggableTabBar` and `DraggableTabBarNode` now carry a static
`DraggableTabBarDispatch` table bound at `DraggableTabBar::default()` /
`DraggableTabBar::new()`, following the `TextArea`, `List` and `Table` pattern.
Layout measurement, reconciliation, painting, `WidgetNode` hit-testing and
context-menu routing, keyboard and scroll handlers, mouse click gathering,
middle-click close, hover target resolution, drag reorder/transfer/edge-scroll
handlers, tab spinner animation and semantic child projection all dispatch
through that table (with transient `DraggableTabBarAction` and
`DraggableTabBarDrag` values carrying the same pointer). Apps that never
construct a `DraggableTabBar` drop 103–106 KiB of unused tab strip code.

The trade-off is one `&'static DraggableTabBarDispatch` pointer (8 bytes on
64-bit targets) in each already-boxed `DraggableTabBar` and
`DraggableTabBarNode`, plus one pointer in transient click/drag records. The
sizes of `Element` and `Node` stay the same, and the positive control grew by
880 bytes (+0.02%). Dispatch occurs per widget/interaction outside cell loops
and adds no heap allocations. These measurements cover file size only.

## Dropping unused `HexArea` code

Linux x86-64 GNU, Rust 1.96.1 (`rustc 1.96.1 (31fca3adb 2026-06-26)`), release
optimization, ThinLTO, one codegen unit and abort on panic. Built on top of
revision `58f3a9a6` (after 0.63.0) and measured once with
`./scripts/size-probe/check` against the committed `thresholds.json` baselines
(recorded at `9065f09d`, so the `editor` and `collections` deltas also include
intermediate framework changes between `9065f09d` and `58f3a9a6`).

| Probe | Baseline (`thresholds.json`) | After (bytes) | Delta vs. baseline |
| --- | ---: | ---: | ---: |
| Label, default features off (`minimal`) | 4,512,960 | 4,405,120 | -107,840 (-2.39%) |
| Label, default features (`default`) | 4,960,768 | 4,852,576 | -108,192 (-2.18%) |
| Label, only `terminal` (`terminal`) | 4,889,664 | 4,788,048 | -101,616 (-2.08%) |
| One flowchart, default features off (`flowchart`) | 4,698,208 | 4,590,128 | -108,080 (-2.30%) |
| One `TextArea`, default features off (`editor`) | 4,968,976 | 4,882,704 | -86,272 (-1.74%) |
| One `List` and one `Table`, default features off (`collections`) | 4,738,576 | 4,734,232 | -4,344 (-0.09%) |
| One `Chart`, `Sparkline` and `Heatmap`, default features off (`charts`) | 4,620,008 | 4,511,928 | -108,080 (-2.34%) |
| One `DraggableTabBar`, default features off (`tabs`) | 4,634,624 | 4,526,560 | -108,064 (-2.33%) |

`HexArea` and `HexAreaNode` now carry a static `HexAreaDispatch` table bound at
`HexArea::default()` / `HexArea::new()`, following the `TextArea`, `List`,
`Table` and `DraggableTabBar` pattern. Layout measurement, reconciliation,
rendering, keyboard navigation and nibble/structural editing (including
`HexHistory` and `HexBuffer` edit paths), wheel scrolling, mouse click and
hover pointer hit-testing, drag selection (with transient `HexAreaDrag`
carrying the same pointer), selection clearing and semantic summary formatting
all dispatch through that table. Apps that never construct a `HexArea` drop
about 105 KiB of unused hex viewer/editor code, and `scripts/size_gate.py`
enforces negative symbol controls for `HexArea` across all eight probes
(`12/12` positive, `43/43` negative controls passing; `thresholds.json` left
unchanged).

The trade-off is one `&'static HexAreaDispatch` pointer (8 bytes on 64-bit
targets) in each already-boxed `HexArea`, in each `HexAreaNode`, and in the
transient `HexAreaDrag` record. `NodeKind::HexArea` is now boxed
(`Box<HexAreaNode>`) and updated in place on reconciliation via
`NodeKind::set_hex_area`, matching `TextArea`, `List`, `Table` and
`DraggableTabBar` so neither `Element` nor `Node` grows (initial mount of a
`HexArea` adds one heap allocation, reused across updates). Dispatch occurs per
widget or interaction outside row and byte loops. These measurements cover file
size only.

## Dropping unused `DocumentView` layout and theme code

The minimal label still linked document measurement, reconciliation and style
resolution through shared layout and theme passes. Binding these functions
in the existing `DocumentDispatch` table saved 74,736 bytes (1.69%). The
table gains four function pointers shared by all documents. Each widget
and node keeps its existing pointer and needs no additional allocation.
Shared input code still includes document selection and scrolling.

Both builds used the same lockfile, release settings and Rust 1.96.1 on
Linux x86-64 GNU, starting at `36a5bed7c` (0.65.0). Both disabled default
features. To reproduce the control, replace `Text::new("Hello")` in the
minimal probe with `DocumentView::new("Hello")`.

| Probe | Before (bytes) | After (bytes) |
| --- | ---: | ---: |
| Label | 4,433,696 | 4,358,960 |
| One document | 4,919,656 | 4,919,800 |

## Rozi case study

A separate Linux x86-64 comparison used Rozi 0.4.0 with tui-lipan 0.56.2 and
the release build's 64-byte loop alignment. The CLI measured 43.20 MiB with
all engines, 40.68 MiB without Ghostty and 40.09 MiB with Native alone.
Disabling extension action schema validation saved 4.63 MiB with all engines
present, but broke the action contract. That experiment measures the cost of
a capability and is unsuitable for shipping.

Always compare whole artifacts for these decisions. Named functions in the
Ghostty archive accounted for about 539 KiB, yet the complete CLI shrank by
2.52 MiB when Ghostty was disabled. Adapters, generated code, data and shared
dependencies make per-crate symbol totals poor predictors of removable bytes.
The Rozi measurements predate the framework changes above and cannot be added
to the label savings.
