# Native terminal qualification

The [extended qualification](terminal/experiments/extended-qualification.md)
of tui-lipan `849ffe5` and Rozi `02fdccf` led to Native becoming the default.
Today [lipan-vt is the only embedded emulator](widgets/terminal.md#migrating-to-lipan-vt).
The historical comparisons below use builds from before engine selection was
removed. For new comparisons use the [standalone benchmark](https://github.com/tui-lipan/lipan-vt/tree/main/benches/standalone-vt).
For current framework checks see the [corpus guide](testing.md#terminal-byte-stream-corpus).

The [independent audit of Native](terminal/experiments/native-correctness-audit.md)
records the original reconnect, resize and redraw failures. See the
[repair results](terminal/experiments/native-replay-repairs.md) for the same
inputs on the corrected implementation and the remaining limits.
The [qualification of af4cf10](terminal/experiments/default-engine-qualification.md)
adds cross-platform checks, paired latency under compilation and an
additional Unicode replay case. [Unicode recovery and loaded input](terminal/experiments/continuation-and-latency.md)
covers the fix in `5af58f0` and measures the variation between sessions
running the same engine.
The [lipan-pty qualification](terminal/experiments/margin-and-pty-qualification.md)
covers the right-margin and Windows fixes in `dd8c038`. The [occupied
margin follow-up](terminal/experiments/occupied-margin-and-input.md)
fixes text loss in `ce1fd4c`. Even identical engines missed the paced
target in that round. [Unicode rows and paired input latency](terminal/experiments/unicode-rows-and-latency.md)
covers the throughput recovery in `849ffe5` and tests the latency margin
against each reference separately. Under compilation, rapid typing
against Alacritty was inconclusive in the full run. An independent
[192-round rapid-input comparison](terminal/experiments/rapid-input-under-load.md)
cleared the 10% margin against both references. It covered rapid
input only. The extended qualification then tested all three input
modes together in a fresh series.

## Proposed release gates

| Area | Evidence required to change the default |
|---|---|
| Application behavior | All 27 recorded programs and every new fixture pass on each engine. Compare text, style, cursor, mode and reply changes against reviewed expectations. Exercise live Vim, Neovim, less and a nested tmux session through a Rozi client and server. |
| Input partitioning | Zero panics or output differences over at least one million deterministic malformed streams, 50,000 structured streams and all byte cuts of known failures. Run with and without terminal images. |
| Replay and resize | Zero unexplained text, style, wrap or cursor loss after scrolling, narrowing, widening and restoring a session. Include mixed clustering modes, a one-column viewport, hidden primary state and the first input after restoration. |
| Engine differences | Triage every new discrepancy in the 100,000-seed comparison. Preserve a minimal regression test for each fix. An independent expectation must explain each accepted divergence. |
| Long sessions | With 50,000 history lines per pane, verify the retained suffix in both client and server after one million truecolor lines. After warm-up, sample proportional set size (PSS) through at least five more rollovers. Investigate sustained growth above 10% or a failed history bound. |
| Latency | Pass the [paired latency gate](#paired-latency-gate). Require every idle Native session p99 below 1 ms and evidence that loaded p99 is within 10% of each reference for rapid, paced and burst input. |
| Throughput | On the same machine, rotate the engine order and report medians across at least five runs. Require at most 10% slower than the faster reference for plain and styled output, small reads and the main resize cases. Review any regression above 5% against the previous Native build. |
| Platforms | Pass the Linux, macOS and Windows test jobs. Check a real PTY or ConPTY on each, including shell exit, keyboard input, paste, resize and reconnect. Verify the default build and all engine combinations. |

Record the source revisions, CPU, build profile, library versions, viewport,
history size, input corpus and background load. Compare the same PTY bytes at
both ends. Client frame emission excludes compositor and monitor delay.
Attribute a PTY scheduling change shared by all engines to the host.

## Distinct history and loaded input

Measure repeated and independently generated rows at the same width. Include
changes that split a glyph at the right margin. Check retained allocations
again after widening, and compare the entire exported text. The
[terminal lifecycle benchmark](perf.md) includes distinct CJK, accents and
clusters. Report ingestion separately from resize, scroll and restore. Check
a trailing styled space in the captured frame even when plain text trims it.

For input, rotate the three engines within each trial. Record each p99 alongside
the median, the burst size and the share of the trial with active compiler
workers. Compare a direct PTY echo with a full client and server run. To test
a periodic task, change its frequency or cost and compare the same intervals
with and without that work. A slower key during a scan alone cannot explain
the whole distribution.

## Paired latency gate

Decide the sample size and rules before measuring. Use 12 idle rounds
and either 48 or 192 rounds under continuous compilation. The extended
schedule uses 192 for all modes. Choose it up front when qualifying a
candidate under noisy load. Each round starts four
independent Rozi client/server sessions on private PTYs. Run Native
twice, once as the candidate and once as a control, plus Alacritty
and Ghostty. Use every launch order twice in each group of 48 loaded
rounds. Rotate sessions in blocks of 100 observations. Keep every
round and evaluate the full chosen sample once.

Warm up each mode with 80 bytes. Measure 2,000 rapid keys, 2,000 paced
keys (0.5 ms pause after each frame) and 1,000 eight-key bursts per
session. Write a burst once and time it through the complete client
frame containing the eighth response. Verify echoes in order. Take the
nearest-rank p99 per session and mode. Require every idle p99 for both
Native slots to be below 1 ms.

For each loaded mode, divide Native p99 by the corresponding reference
p99 in the same round. Keep separate series for Alacritty and Ghostty.
Picking the lower of two noisy values each round can make even identical
engines look slower. The sampling unit is the round. The following
binomial bounds on the median assume independent rounds with a stable
distribution. They do not account for a persistent change in host load.

| Loaded rounds | Upper bound on median | Adjusted lower bound |
|---:|---|---|
| 48 | 31st smallest | 16th smallest |
| 192 | 108th smallest | 79th smallest |

- Require the one-sided upper bound with at least 95% coverage to be
  at most 1.10 on all six comparisons.
- A lower bound above 1.10 indicates a regression. This lower
  bound uses a Bonferroni correction across the six opportunities to
  call a regression. Check candidate versus control the same way.
  A clear loss to the identical control invalidates attribution.
- An inconclusive result blocks promotion. Report the ratios and bounds,
  including the control. Keep the original data when following up.

To evaluate the [extended session summaries](terminal/experiments/extended-latency.tsv),
run the analyzer from the repository root. It exits successfully only on
a pass. Omit `--extended` for the [original 48-round dataset](terminal/experiments/unicode-latency.tsv).
The analyzer rejects a series of the wrong length.

```bash
python3 scripts/terminal_latency.py --extended docs/terminal/experiments/extended-latency.tsv
```

To reproduce the historical Linux comparison, use the [original collector](https://github.com/tui-lipan/tui-lipan/blob/eb4ac549d760b0c0d6cbb807ada11595c519abad/scripts/measure_terminal_latency.py)
from that checkout, Python 3.11 or later and a Rozi `02fdccf` release binary
built with `native-engine,ghostty-engine`. Set `ROZI` to its path. Run
the idle step first. Start and maintain compiler load separately for
the loaded step. Record worker count and activity. The collector does
not create or verify that load. Use `--smoke` for a single practice
round in a separate directory. Omit `--extended` from all three
commands below for the shorter schedule.

```bash
out=$(mktemp -d)
python3 scripts/measure_terminal_latency.py --extended "$ROZI" idle "$out/idle"
# Start the compiler workers before the next command.
python3 scripts/measure_terminal_latency.py --extended "$ROZI" loaded "$out/loaded"
cat "$out/idle/sessions.tsv" > "$out/sessions.tsv"
tail -n +2 "$out/loaded/sessions.tsv" >> "$out/sessions.tsv"
python3 scripts/terminal_latency.py --extended "$out/sessions.tsv"
```

## Diagnosing burst latency

Keep the session p99s, the raw timings and the direct PTY comparison.
For older logs a 2,000-key burst trial had only 250 observations. Its
p99 was the third slowest burst. A separate three-slot all-Native run
can help reproduce the bias in the earlier fastest-per-round comparison.

When a miss recurs, use the following additional measurements before
attributing it to the emulator.

1. Repeat with at least 1,000 independent writes per session and rotate
   all engines over at least ten sessions. Check the echoed bytes at both
   endpoints. Show cold attach separately from steady input. Use paired
   sessions as the sampling unit for uncertainty estimates.
2. Measure the same transport with a raw echo child. Trace the client input
   queue, server dispatch, child read and write, PTY delivery, screen updates
   on both sides, snapshot creation and frame emission. Use one monotonic
   clock on a single host. Record thread CPU time for work inside a stage
   and run queue time for scheduling evidence. A gap in wall time alone
   cannot distinguish a blocked thread from a runnable one.
3. Compare uninstrumented release builds first. Measure probe overhead
   separately. Count all emulator calls during a burst, even when output
   arrives in multiple reads. Work on different threads can overlap.
   Do not add independent stage percentiles or subtract an echo p99 from
   an application p99.
4. Vary one source of contention at a time. If the measured delay is
   shared across engines, track it on the affected host or application.
   Keep the end-to-end result visible in the release decision.

## Repeatable checks

The [corpus guide](testing.md#terminal-byte-stream-corpus) covers fixture capture and reviewed snapshots. Run the release sweep separately from the short CI sample.

```sh
cargo test --all-features --test widget_behavior_suite terminal_corpus
TUI_LIPAN_VT_STRESS_SEEDS=1000000 cargo test --release --features terminal-native --lib malformed_native_streams
TUI_LIPAN_VT_STRESS_SEEDS=1000000 cargo test --release --all-features --lib malformed_native_streams
cargo test --release --features terminal-native --lib --test widget_behavior_suite -- --ignored --nocapture native_edit_byte_cuts native_structured_unicode_reads terminal_corpus_native_byte_cuts
cargo test --release --all-features --lib --test widget_behavior_suite -- --ignored --nocapture native_edit_byte_cuts native_structured_unicode_reads terminal_corpus_native_byte_cuts
```

The malformed-input test mixes random bytes with partial CSI, OSC, DCS,
alternate screens, synchronization, Unicode and repeated characters. It
compares whole and fragmented delivery through the public screen API,
including replies and clipboard events, then reflows to one column and
compares replay bytes. A printed seed and chunk size reproduce a failure.
Keep minimized failing seeds in the ordinary test suite.

The ignored release tests replay each recorded program with a split at
every byte offset, preserving intermediate dumps, scrolls and resizes.
They also use the [#663](https://github.com/tui-lipan/tui-lipan/pull/663)
generators for 50,000 structured Unicode streams and 100,000 edit streams.
Check every cut of every edit stream, including seeds where the reference
engines disagree with Native. Each partition must match Native's own
whole delivery, including replay bytes before and after resizing. A
partition pass does not resolve a cross-engine disagreement. The older
36,330-cut cohort reported in #650 and #658 used a different corpus.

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
  do not specify modern wide-cell padding. Erasing a wrapped wide glyph
  in Native preserves its padding and keeps that column out of copied text.
  Replay recreates the wrap with a temporary wide glyph, then erases it.
  Overwriting the glyph with narrow text or shifting the continuation
  can expose a real space or a stored tab. A half-glyph must never combine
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

## Independent checks on line edits and replay

At the next review, keep the same 239 comparisons as a fixed cohort even
when a parser change alters the set of flagged seeds. Repeat the checks
on the original stream and its reduction. Compare each restored screen
against its own source immediately and in three separate trials.

1. Print `!` at the live cursor.
2. Double the width without changing the height.
3. Send DECRC (`ESC 8`) and print `!`.

Check visible text, styled rows, physical text including history, cursor
and wraps in every trial. This exposed four lost trailing tabs on immediate
restore, 37 differences after typing, 20 after widening and 44 after
restoring the saved cursor on the original streams. The groups overlap.
The Native regression tests cover a pending wrap, a saved pen, insert
mode, alternate buffers, scrolling margins and grapheme widths.

### What the additional probes established

- [ECMA-48 sections 8.3.32 and 8.3.67](https://ecma-international.org/wp-content/uploads/ECMA-48_5th_edition_june_1991.pdf)
  put the cursor at line home after DL and IL. Both action entries in
  [VT220 section 4.11](https://vt100.net/docs/vt220-rm/chapter4.html#S4.11)
  specify the first column and restrict editing to the scrolling region.
  The section's introduction contradicts those entries. On a four-column
  row, printing `abcd`, inserting a line and printing `X` should leave
  `X` at the start of the inserted line. xterm.js 6.0 and Ghostty agree.
  tmux 3.8 and Alacritty can retain the previous column.
- Applying that rule resolved six comparisons and exposed 34 others.
  All 34 reductions contain IL or DL. xterm.js placed the cursor at
  column one after the first such edit in all 34. Native and Ghostty
  agreed in all 33 cases reporting a visible cursor. One cursor was hidden.
  Twenty-three reductions also contain HT. Keep all 137 viewport and
  130 consensus flags visible, including the 34 new comparisons. An
  independent check of the edit does not certify every subsequent command.
- At six columns, `a`, HT, `CSI 9999 P`, `X` leaves `a` and `X` at
  opposite edges. A private tmux pane also retains the intervening tab
  on capture. xterm.js exposes spaces. Preserve the marker even if the
  row currently ends in blanks. A later write makes it copyable again.
- At five columns, `abcd中`, EL 2, CR LF, `next` leaves an empty row
  before `next` in both independent probes. The physical result survives
  Native replay. Dropping the former wide spacer without ending or
  completing the wrap can collapse that row. The same geometry check
  applies after a shift, overwrite or scroll of the continuation.
- ED 2 on the primary buffer can retain the previous viewport in history.
  tmux does so, while xterm.js drops it. After 1049 entry and 47 exit,
  check the active buffer before attributing an extra row to a failed erase.
  ED 3 clears saved lines independently. After printing the last column,
  HT stays on that row in Native, Ghostty and both independent probes.
  Alacritty advances immediately. With autowrap enabled, Native waits
  for a printable character to commit the wrap. Cursor-left or an erase
  can still cancel it, including after reattachment.
- Overwriting the last cell of a soft-wrapped row detaches it from the
  next row in Native and Alacritty, so a later widening keeps the rows
  apart. Ghostty keeps the wrap and joins them. Only a new autowrap
  joins the rows in Native. After a margin write, Alacritty also keeps
  the pending wrap through an origin-mode reset that homes the cursor in
  Ghostty and Native. The two quirks together can make both references
  agree on a wrap flag that Native clears.

The [DEC saved cursor](https://vt100.net/docs/vt510-rm/DECSC.html) and
[cursor restore](https://vt100.net/docs/vt510-rm/DECRC.html) can have
different positions and pens. A replay cannot place a saved cursor
outside the grid, so Native clamps it on resize as xterm and Alacritty
do. Modes 47 and 1047 keep the primary saved cursor, so the replay
enters the alternate buffer with 47 before 1049. Receivers without mode
47, such as Alacritty, still switch buffers on 1049 but lose that saved
cursor. Compare the state restored by a replay
across producers. Check exact replay bytes when comparing different
input partitions on the same engine. Full Native replay restores custom tab stops,
pending advances after backtab (using a temporary tab stop when needed),
and pending advances on rows ending in safe-to-redraw width-changing or
wide grapheme clusters, including on one-row grids.
If no safe row can be redrawn, Native sends a cursor position followed
by a bounded [DECRSPS cursor restore](https://vt100.net/docs/vt510-rm/DECRSPS.html).
This preserves a deferred advance without overwriting a tab, clearing
padding before a width-changing glyph or detaching a soft-wrapped row. Test the first subsequent print,
including on a one-row screen. Receivers that ignore the DEC restore
retain the position but may lose the deferred advance.
