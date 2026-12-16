# Replay, reflow and full captures

The [independent audit](native-correctness-audit.md) tested what happens after
a reconnect. A screen can look right until a program repeats a character,
restores a cursor or returns to a retained alternate screen. The follow-up
compares against the running source after each of those operations.

## Replay the original inputs

Use the audit archive and its four independent trials. Each trial starts
with a new source and a fresh same-sized receiver. Keep the 100,000 generated
inputs separate from the 1,033 frozen traces, which include duplicates.

| Difference after restore | Before | Fixed |
|---|---:|---:|
| Immediate hyperlink ranges | 218 | 0 |
| Print `!` | 216 | 0 |
| Double the width | 217 | 0 |
| Restore the saved cursor and print `!` | 5,884 | 0 |
| Visible text alone in that last trial | 5,620 | 0 |
| Frozen traces, all four trials combined | 3 | 0 |

The first five rows count generated inputs. The visible-text row is a
subset of the previous row. Results matched with terminal images and
serialization enabled and disabled. All 36,330 historical byte splits
passed per build. The separate comparison against Alacritty and Ghostty
still reports 70 viewport and 55 consensus differences over 86 seeds.
Those records are byte-identical to the audit. They require separate
compatibility judgments.

## Why the first command changed

- Mode 47 can leave an inactive grid behind. Native now seeds it during
  the initial alternate-screen visit, including saved cursor and keyboard
  state. The compatibility switch through mode 1049 previously saved a
  copy of the primary cursor on an untouched alternate screen. Restoring
  the default save there fixes the large group of cursor differences.
- REP uses the last graphic the program printed. Repainting can change it
  even when the visible screen is identical. A bounded private DCS restores
  that scalar and origin mode after painting, before a partial control
  prefix. See [the replay contract](../../widgets/terminal.md#exporting-replay-bytes).
- Repaint closes an inherited OSC 8 link before entering alternate content.
  One case remained after that change. In seed 4209, a wide glyph wrapped
  and a later edit replaced its continuation with an unlinked glyph.
  Recreate the padding with its original link before changing the pen.
- Two independent regional indicators can form a flag if repainted as a
  single run. Reserve their columns and restore each independently. Check
  both the screen and the history decoder. Also install custom tab stops
  when restoring a viewport with no scrollback.

## Keep the right row and glyph

On narrowing, unused rows below the cursor can absorb wraps. A shell
redrawing an OSC 133 prompt needs its reflowed prompt position instead
of the temporary cursor left by clearing that prompt. Keep occupied rows,
tracked positions and wrap continuations.

When a text presentation selector narrows a wide glyph, restore any
displaced cells or scrolled row before writing the narrow result. This
covers a selector split across reads, insert mode and disabled wrapping.
Two limits remain. A reconnect between the base and selector cannot
recover previously displaced cells from a repaint. An eviction count
already delivered to a host in a previous read cannot be retracted.

A combined mode reset now releases synchronized output. Queries inside
the update observe mode 2026 set. Cursor color and shape changes mark
the cursor cell for redraw even when the text is unchanged.

## Measure the cost

The standalone comparison used release builds of the audit revision
and the updated workspace plus the previous rio-vt 0.5.32 runner. Twelve
rotating trials on one Ryzen 7 9700X core measured feed throughput.
The benchmark verifies input size, history size and text length between
Native builds. The replay comparisons above check output separately.

| Workload | Previous Native MiB/s | Fixed Native MiB/s | rio-vt MiB/s |
|---|---:|---:|---:|
| Plain, 64-byte reads | 1,291 | 1,231 | 1,078 |
| Mixed ANSI, 64-byte reads | 398 | 391 | 258 |
| Neovim, 4 KiB | 528 | 493 | 438 |
| Synchronized frames, 4 KiB | 1,964 | 1,796 | 914 |
| CJK, 4 KiB | 597 | 621 | 183 |
| Mixed emoji, 4 KiB | 195 | 196 | 109 |

Native led all 13 sampled workloads. Neovim fell 6.5% and synchronized
frames fell 8.6% from the earlier Native build. Both merit profiling.
The release criteria also require live latency and platform evidence on
the same candidate. Keep Native opt-in.

## Live Rozi and full-history captures

The Linux integration build used the same Rozi 0.3.1 checkout and compatibility
changes as the audit, with protocol 52. All ten Native client snapshots
matched their server's rows and cursor, including the first REP after
reconnecting and the return to mode 47. Vim, Neovim, less and nested tmux
completed on all three engines. The external engines still produced
`Xcc` on REP after reconnect. The Native continuation record is specific
to Native. The spans check does not exercise clicking a link.

In Rozi, move the captured string into the JSON envelope and serialize
through a buffered writer on the control connection. This removes two
full copies of the reply. The UI still produces the original capture.
The JSON format and allocator configuration stayed unchanged.

Each trial printed two million numbered truecolor lines in a fresh
session with a 50,000-line history. Measure combined client and server
PSS after the 20th and 40th batches. Capture the full history on both
ends after every batch from 20 through 40, inclusive.

| Build | Trials | Change in combined PSS |
|---|---:|---|
| Audit build | 5 | +0.3%, +59.3%, +59.8%, +60.1%, +61.5% |
| Rozi capture fix alone | 3 | −4.7%, +0.4%, −5.0% |
| Both fixes | 5 | −4.7%, −4.7%, +0.4%, −4.1%, −4.4% |

The final five trials retained the expected suffix in all 210 captures.
Median growth per trial fell from +59.8% to −4.4%. This measures memory
retention in one workload. It cannot establish the absence of a leak.

## Verification

The workspace passed 5,923 all-feature tests with 29 ignored. The example
suite passed 84 with one ignored. Each engine override passed 5,006
library tests. Rozi's separate test suite used its released framework
dependency. The new framework and Rozi changes were exercised together
in the live build described above.

Each image configuration passed one million malformed inputs, 50,000
structured Unicode streams, 8,502,396 edit cuts and 50,907 recording
cuts. A separate probe split six Native replay streams at every byte
and checked all three receivers. All 4,524 visible-text comparisons
matched. Native ignored eleven invalid continuation payloads at every
cut. These are Linux results. Windows and macOS were outside this run.
