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
`Table` renderers, and the charts control must contain the `Chart`, `Sparkline`
and `Heatmap` renderers. Non-diagram builds must omit the specialized diagram
renderers and document diagram rasterizer, and non-editor builds must omit the
`TextArea` renderer, reconciler, key handler and Vim dispatcher. Builds without
collections must omit `List` and `Table` measurement, reconciliation and
rendering. Builds without charts must omit the same stages of the three chart
widgets. If a toolchain starts inlining or renaming these functions,
inspect the controls before interpreting a missing symbol as savings.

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
