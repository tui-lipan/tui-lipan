# Binary size

A one-label terminal app got 13.6% smaller when the linker could discard unused
diagram and document code. Applications keep the same builders, macros and
features. Apps that use the widgets still pay for their implementation.

## Measure a downstream app

Run this from the repository root on Linux with Rust and GNU binutils installed.

```bash
./scripts/size-probe/check
```

The probe builds a small standalone Cargo workspace against the local framework.
It mounts a real component with the native runner but never starts it. Each row
reports the stripped executable in bytes, including Rust, the framework and its
linked dependencies. The terminal row enables the Native emulator feature while
the component still displays only a label.

The check also inspects the unstripped symbols. A flowchart build must contain
its renderer, and the label builds must omit the specialized renderers and
document diagram rasterizer. If a toolchain starts inlining or renaming these
functions, inspect the control before interpreting a missing symbol as savings.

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
