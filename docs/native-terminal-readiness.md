# When to make Native the default

Keep Native opt-in until the compatibility, resource and responsiveness checks
below pass together on the same release candidate. Keep Alacritty and Ghostty
selectable for comparison and rollback. A change to the default affects
`TerminalScreen::new`, managed PTYs and session restoration, even for
applications that never select a specific engine.

## Proposed release gates

| Area | Evidence required to change the default |
|---|---|
| Application behavior | All 27 recorded programs and every new fixture pass on each engine. Compare text, style, cursor, mode and reply changes against reviewed expectations. Exercise live Vim, Neovim, less and a nested tmux session through a Rozi client and server. |
| Input partitioning | Zero panics or output differences over at least one million deterministic malformed streams, 50,000 structured streams and all byte cuts of known failures. Run with and without terminal images. |
| Replay and resize | Zero unexplained text, style, wrap or cursor loss after scrolling, narrowing, widening and restoring a session. Include mixed clustering modes, a one-column viewport, hidden primary state and the first input after restoration. |
| Engine differences | Triage every new discrepancy in the 100,000-seed comparison. Preserve a minimal regression test for each fix. An independent expectation must explain each accepted divergence. |
| Long sessions | With 50,000 history lines per pane, verify the retained suffix in both client and server after one million truecolor lines. After warm-up, sample proportional set size (PSS) through at least five more rollovers. Investigate sustained growth above 10% or a failed history bound. |
| Latency | In at least five paired runs with 2,000 keys per configuration, require key-to-client-frame p99 below 1 ms when idle and within 10% of the faster reference under the same load. Repeat with concurrent compilation. Include burst and paced input. |
| Throughput | On the same machine, rotate the engine order and report medians across at least five runs. Require at most 10% slower than the faster reference for plain and styled output, small reads and the main resize cases. Review any regression above 5% against the previous Native build. |
| Platforms | Pass the Linux, macOS and Windows test jobs. Check a real PTY or ConPTY on each, including shell exit, keyboard input, paste, resize and reconnect. Verify the default build and all engine combinations. |

Record the source revisions, CPU, build profile, library versions, viewport,
history size, input corpus and background load. Compare the same PTY bytes at
both ends. Client frame emission excludes compositor and monitor delay.
Attribute a PTY scheduling change shared by all engines to the host.

## Repeatable checks

The [corpus guide](testing.md) covers fixture capture and reviewed engine
differences. Run the release sweep separately from the short CI sample.

```sh
cargo test --all-features --test widget_behavior_suite terminal_corpus
TUI_LIPAN_TEST_ENGINE=native cargo test --all-features --lib
TUI_LIPAN_TEST_ENGINE=ghostty cargo test --all-features --lib
TUI_LIPAN_VT_STRESS_SEEDS=1000000 cargo test --release --features terminal-native --lib malformed_native_streams
TUI_LIPAN_VT_STRESS_SEEDS=1000000 cargo test --release --all-features --lib malformed_native_streams
```

The malformed-input test mixes random bytes with partial CSI, OSC, DCS,
alternate screens, synchronization, Unicode and repeated characters. It
compares whole and fragmented delivery through the public screen API,
including replies and clipboard events, then reflows to one column and
compares replay bytes. A printed seed and chunk size reproduce a failure.
Keep minimized failing seeds in the ordinary test suite.

## How to interpret a disagreement

The two references sometimes converge after taking different actions. Inspect
the first differing prefix, then replay each engine's own export. Record both
the original and the minimized input because removing an operation can expose
another cause. The viewport and consensus counts overlap.

- [DCH](https://vt100.net/docs/vt510-rm/DCH.html) deletes from the cursor
  toward the right margin. An oversized count must preserve the prefix,
  including a previous HT marker. A tab and a run of blanks can render the
  same while yielding different copied text.
- [DECOM](https://vt100.net/docs/vt100-ug/chapter3.html#DECOM) homes the
  cursor on set and reset. Native homes even when origin mode was already
  reset. Sending `X`, `CSI ? 6 l`, `Y` leaves `Y` at the origin.
- [CBT](https://vt100.net/docs/vt510-rm/CBT.html) and
  [DECAWM](https://vt100.net/docs/vt510-rm/DECAWM.html) describe cursor
  movement and wrapping. The interaction with a pending wrap is an
  interoperability choice. Both references can retain a pending advance
  after back-tab. Moving left must not join unrelated rows on export.
- [Scrolling margins](https://vt100.net/docs/vt510-rm/DECSTBM.html) control
  which rows move. Preserve a fixed header on natural line advance. When a
  line edit displaces its continuation, test reflow for accidental joins.
- [xterm private modes](https://invisible-island.net/xterm/ctlseqs/ctlseqs.html)
  distinguish switching buffers (47), clearing on exit (1047) and saving and
  restoring the cursor (1049). Mixing entry and exit modes can expose
  different saved positions. Check the hidden primary cursor after resize.
- [Unicode grapheme boundaries](https://www.unicode.org/reports/tr29/) and
  terminal cell placement are separate decisions. DEC character operations
  do not specify modern wide-cell padding. If an edit removes a wrapped
  wide glyph, Native can retain a space at its former padding column to
  preserve the following row on replay. A half-glyph must never combine
  with the surviving half of a different glyph. Check cell widths and
  actual retained text before accepting a whitespace difference.

## Triage of the post-#620 editing corpus

The 100,000 generated traces use 14 operations, four live rows, two to nine
columns and 20 history rows. A viewport flag requires agreement between
Alacritty and Ghostty on visible text and cursor coordinates. A consensus
flag also checks physical text including history, wrap flags and replies.
The two tests can flag the same trace. Keep trailing spaces and tabs exact.

After the fixes in #621–628, viewport flags fell from 129 to 116 and
consensus flags from 171 to 123. The union fell from 207 to 152 seeds.
The following groups classify the reduced inputs by their main interaction.

| Interaction | Viewport | Consensus |
|---|---:|---:|
| Erasing a wrapped wide continuation, including an ensuing delete | 73 | 86 |
| Shifting or overwriting wide continuations | 9 | 8 |
| Scrolling a region | 12 | 11 |
| HT before deletion, insertion or a margin | 11 | 9 |
| Oversized deletion with other cursor motion | 5 | 1 |
| Resetting origin mode | 5 | 2 |
| Mixed alternate-screen transitions, including HT | 1 | 6 |

On 197 of the 239 reductions the three visible cursors agree and physical
text differs by one trailing space on one row. Other fields can differ too.
Native preserved physical text on self-replay of every reduction. This
does not establish equivalence for styling, cursor saves or future input.
Keep the cases visible until the observable effects have been reviewed.

The live Rozi probes also distinguish supported extensions from defects.
Native answers modifyOtherKeys queries, reports send-receive mode as
permanently set and ignores malformed Kitty keyboard commands without
changing valid flags. The two references differ on these probes. Check
the actual modes and the next key sent to the child alongside the replies.
