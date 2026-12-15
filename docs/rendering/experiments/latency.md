# From keypress to visible text

[Rendering experiments](../README.md) · [Application comparison](../comparison.md#eight-frameworks)

## Find the cost in the observer

The first live-label prototype changed two labels and asked for a local
paint. Buffering the synchronized-update opener seemed to halve latency.
A trace of 180 updates showed two PTY reads on every update. The first
read contained only the eight-byte opener. The driver checked 1,920
unchanged screen positions before it could read the cells.

We tried a second validator. It checked the marker first to reject an
incomplete frame quickly, then still checked every position before sending
the next key. Both validators fed every byte to libvterm.

| Rapid input in the prototype | Full scan µs | Marker first µs |
| --- | ---: | ---: |
| Rebuild the list | 22.69 | 19.05 |
| Rebuild with buffered opener | 17.92 | 17.85 |
| Live labels with scoped update | 19.95 | 10.93 |
| Same with buffered opener | 10.02 | 10.09 |

Most of the apparent live-label gain depended on the observer.
[#688](https://github.com/tui-lipan/tui-lipan/pull/688) still grouped the
opener with the frame, attempted to close a failed draw and preserved
scoped update requests when a handler passed a key to its parent.
A separate hosted counter with 200 labels went from 133.6 to 3.96 µs
when updating a fixed-size live label. A regular component render went
from 132.9 to 66.1 µs. That comparison eliminates PTY reads altogether.

## Follow the key before painting

[#693](https://github.com/tui-lipan/tui-lipan/pull/693) let the Unix event
loop poll terminal input and external wakes together. Two later probes
asked what the UI thread still does when it has little to paint.

- [Shortcut lookup](https://github.com/tui-lipan/tui-lipan/pull/698) now
  indexes larger tables by chord prefix and normalized key. A miss with
  512 bindings fell from 735 to 18 ns in isolation. The live list with
  512 commands went from 8.05 to 7.60 µs per rapid selection and PSS rose
  from 7,701 to 7,886 KiB. At one to four bindings some lookups cost
  2–3 ns more. Small tables keep a short scan.
- [Focus routing](https://github.com/tui-lipan/tui-lipan/pull/699) reuses
  the resolved focus chain. Without a focused target or nested components,
  it skips searching the tree for a mounted group. A handled key requesting
  no paint went from 12.20 µs to 179 ns at 4,096 labels. At one label it
  went from 205 to 220 ns. This isolates `TestBackend::send_key`, excluding
  terminal parsing, rendering and output.

## Live labels and code layout

The [ordinary list](../comparison.md#same-app-across-revisions) rebuilt a
multiline label. We separately retained 20 live labels, updated two and
requested partial paint. We built the live app with `terminal-rust` and
also tried fat link-time optimization (LTO) and ordering functions using
a profile of the same UI. These choices affect build time and the amount
of executable code the process touches.

| 16 matched blocks | Rapid µs | Paced µs | Paced CPU µs/key | PSS KiB |
| --- | ---: | ---: | ---: | ---: |
| Ordinary list | 9.84 | 101.53 | 92.30 | 6,528 |
| Live labels | 7.60 | 72.65 | 64.93 | 7,119 |
| Live with fat LTO | 7.31 | 64.82 | 57.86 | 5,775 |
| Same with functions reordered | 7.23 | 63.60 | 55.36 | 1,995 |
| Vercel TUI | 10.88 | 69.73 | 54.54 | 1,704 |

Reordering saved 65% of proportional resident memory relative to the LTO
build. The executable mapping accounted for most of it. Vercel still
used less memory and slightly less paced CPU time. In 12 more blocks on
another CPU pair with a different seed and 96 paced keys per process,
the reordered app took 54.25 µs vs Vercel's 63.66 µs. Without reordering,
the paired interval included parity. Both trials exercised the same UI
used for profiling. See [the optional Linux procedure](../../perf.md#reduce-resident-code-pages-on-linux)
and the [process data](../comparison.md#check-the-numbers).

## Where memory went

[#700](https://github.com/tui-lipan/tui-lipan/pull/700) reduced retained
node and component storage. Eight large widget variants allocate their
payloads separately on mount and reuse them during reconciliation. With
1,000 rows, the text tree used 2,678,412 live requested bytes, down 26%.
One component per label used 12,621,808 bytes, down 37%. The input-heavy
tree grew **16%** to 5,486,412 bytes. The probe compared the preceding
13 patches with the integrated build. It excludes allocator rounding,
stack and executable pages. Those figures cannot predict process PSS.

## Leave room for idle behavior

With the reordered binary, rapid and paced keys retired about 38,650 and
39,165 user instructions per key. Generic hardware cache misses rose from
75 to 4,836. This is consistent with lost locality after a pause. The
counter cannot separate instruction and data caches or isolate scheduling
and frequency changes.

During two five-second idle windows, the ordinary list consumed 494 and
548 µs of CPU time. Vercel consumed 58 and 62 µs. The Unix runner checks
the terminal size every 100 ms so a missed signal cannot leave an app at
the wrong size indefinitely. We kept that fallback.
