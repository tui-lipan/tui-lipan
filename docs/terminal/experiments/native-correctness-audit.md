# What changes after reconnecting a Native terminal?

**Keep Native opt-in at `08116e9`.** A reattached client can lose text, make
plain text clickable, or put the next character in a different place from
the server. Fix replay before changing the default. Keep the
[output optimizations](output-pipeline.md). The same probes failed at
`4363895`, when the standalone crate was extracted.

Three reviewers examined replay, Unicode and terminal controls independently
without benchmark results. We rebuilt both revisions in release mode on
Linux with Rust 1.96.1 and compared their output. Live tests used the
[previous Rozi integration build](output-pipeline.md) with protocol 52.
This audit covers correctness and memory. It does not qualify performance
or other platforms.

The [repair report](native-replay-repairs.md) reruns these probes on the corrected implementation.

## Reproduce the differences

Sizes below are **rows × columns**. Use a fresh Native `TerminalScreen` with
100 history rows unless specified. In each replay trial feed the prefix,
check that `replay_pending()` is false, and send `export_replay_bytes()` to
a fresh screen. Feed the suffix to both. Compare visible rows, physical text,
wraps, cursor, styles, hyperlinks and replies. The strings use Rust escapes.

| Size | Prefix | Suffix | Uninterrupted → restored |
|---|---|---|---|
| 2×4 | `\x1b[?2027h  🇦X\x1b[H🇧` | None | Two independent regional indicators above X → only X on row one |
| 3×12 | `\x1b]8;;https://example.test/\x07A\x1b[?1049h\x1b]8;;\x07X` | None | Plain X → a link covering X and the blank before it |
| 3×12 | `abc\rX` | `\x1b[2b` | `XXX` → `Xcc` |
| 3×12 | `A\x1b[?47hX\x1b[?47l` | `\x1b[?47h` | Retained X → empty alternate screen |
| 4×8 | `A\x1b[?47h` | `\x1b8!` | Exclamation mark in column one → column two |
| 3×12 | `\x1b[?2004h\x1b[?2004s\x1b[?2004l` | `\x1b[?2004r\x1b[?2004$p` | Bracketed paste restored → disabled |

The first four also fail with `write_viewport_replay_bytes`. That path
additionally loses a custom tab stop set with `\x1b[3g\x1b[4G\x1bH\r`.
After `\tX`, the zero-based cursor column is 9 instead of 4. Full replay
passes this tab test.

Append three CRLF pairs to the first prefix before export. Two history rows
become one after full replay. `write_history_snapshot` returns `Ok(true)`,
but `TerminalHistorySnapshot::decode` rejects those bytes with
`TLVH row count or width mismatch`. In `crates/lipan-vt/src/replay.rs`,
both repaint loops separate cells after a joiner. Independent regional
indicators can still combine when emitted together and change where the
next row wraps. Preserve cell boundaries in both paths and check the
snapshot decoder as well as the visible text.

### Live client and server

In a 35×118 Rozi pane, place the two indicators in the last four columns.
They stayed above X on the server. After reconnect, X moved onto the same
line on the Native client, even after clearing history. Ghostty and
Alacritty each kept their own original layout. The engines differed on
the initial layout.

All three clients produced `Xcc` while their servers produced `XXX`.
Native and Ghostty also lost the retained alternate screen. Alacritty
showed `AX` on both ends. The hyperlink difference was measured through
the framework API. These live captures did not establish click behavior.

## What the larger checks missed

The [historical comparisons](../../native-terminal-readiness.md#independent-checks-on-line-edits-and-replay)
test different properties. Feeding the same bytes across a read boundary
can give identical results even when replay later loses state.

- **Reference comparison.** On 100,000 seeds, Alacritty and Ghostty agreed
  against Native in 70 viewport and 55 consensus comparisons over 86 distinct
  seeds. The complete records matched byte for byte between the two revisions.
  Compared with the older 267-record archive, 106 mode/seed pairs remained,
  161 disappeared and 19 appeared. A reference disagreement needs review.
- **Self-replay.** On the same seeds, compare Native with a restored copy in
  four independent trials. All 218 immediate differences involved only
  hyperlinks. Printing `!` or doubling the width separately yielded 216 and
  217 hyperlink-only differences. Sending `ESC 8` then `!` produced 5,884
  differences, including 5,620 in visible text. Of the 5,884 inputs, 5,790
  contained mode 47 entry. Explicitly saving the alternate cursor with
  `ESC 7` before moving it prevented the small column-one failure above.
  The trials overlap and the generator favors small grids and mode changes.
  These counts cannot estimate how often users encounter the problem.
- **Frozen corpus.** The same four trials over 1,033 archived inputs found
  three differences, all after `ESC 8` and `!`. Inputs 220 and 747 duplicate
  seed 89979. Input 515 is seed 6825. All indices are zero-based. Both
  revisions produced identical results in both self-replay suites.

## Other failures to cover

- **Resize.** Feed `abcdef\r` into 3×8 with zero history, narrow to 3×4 and
  type `Z`. Native and Alacritty retain only `Zf` and two empty rows.
  Ghostty keeps `Zbcd`, `ef` and a blank. With ten history rows Native
  scrolls `abcd` into history and still overwrites `e`. Review the viewport
  anchor in `engine/native/grid/reflow.rs` before evicting the cursor row.
- **Glyph width.** With clustering on, a 1×4 Native terminal without history
  loses `abc` on `abc⚡\u{fe0e}` in one read and bytewise. The glyph wraps
  before the selector narrows it. In 1×8 insert mode,
  `abcdefgh\r\x1b[4h⚡\u{fe0e}` leaves an extra blank and loses `g`.
- **Synchronized output.** In 4×4, `\x1b[?2026hA\x1b[?2026;25lB\x1b[6n`
  immediately displays AB and replies at row one, column three on Ghostty.
  Native and Alacritty still hold the frame. Native scans for a literal
  end sequence. Test combined resets and mode queries inside the frame.
- **Redraw.** On 2×6 after `abc` and `take_damage()`, `\x1b]12;#12ab34\x07`
  changes the captured cursor color. Native and Ghostty return an empty
  mutation and no damage. Alacritty marks the cursor cell. Also cover
  resetting the color with `\x1b]112\x07`.

## Full history captures and memory

A private Rozi session printed two million numbered truecolor lines in
50,000-line batches with 50,000 history rows. From batch 20 through 40,
capture full text on the server and client after each batch, then sample
combined proportional set size (PSS) after 150 ms. All 210 Native captures
preserved the expected numbered suffix. Across five processes started
from scratch, PSS grew by 0.3%, 59.3%, 59.8%, 60.1% and 61.5%. The median
increase exceeds the [10% investigation threshold](../../native-terminal-readiness.md).
Most growth appeared in the client.

Without intermediate captures, one Native control stayed at 68.5 MiB
before the last capture. One capture-heavy trial each grew 43.8% with
Alacritty and 29.1% with Ghostty. Investigate client allocation lifetimes
and allocator retention before assigning the growth to the engine.
These measurements alone cannot establish a leak.

## The less end marker

In a bare Linux PTY, `less` 710 displayed the end marker after `G`.
Shrinking from 40×120 to 34×95 made the application itself send rows
through 95 and omit the marker. Another `G` restored it. All three engines
replayed the captured bytes correctly. Live Rozi matched this behavior
directly and under tmux. Vim and Neovim retained the marker.

## Repeat the audit

The external archive `vt-release-audit/lipan-vt-audit-08116e9.tar.gz`
contains the Cargo probes, seeded comparisons, frozen inputs, reference
observations, PTY bytes and private-session drivers. Extract it outside
the repository. From its root, run `./run.sh /path/to/tui-lipan bare`
and `./run.sh /path/to/tui-lipan media`. The latter enables terminal
images and serialization. On the candidate both configurations produced
identical replay and differential records. The Rozi checks run separately
and require a compatible binary. The archive README describes the options.
