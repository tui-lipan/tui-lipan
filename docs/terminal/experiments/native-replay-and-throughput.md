# Reconnecting mid-character and speeding up Native

The implementation at `712e867` keeps Native opt-in. The comparison starts at
`66d2242`. Both ran on the same Ryzen 7 9700X Linux host with Rust 1.96.1 in release
mode. [Raw measurements](native-replay-and-throughput.tsv) include the five rotations
and the separate control runs. The data uses B for the baseline, N for Native,
A for Alacritty, G for Ghostty and R for rio-vt. Use the [release criteria](../../native-terminal-readiness.md)
when choosing a default.

The [follow-up on reattachment and synchronized redraws](reattach-and-redraw.md)
checks the remaining replay gaps, investigates the flagged seeds and tests the
Rozi changes on Linux, macOS and Windows.

## What went missing on reconnect

- A client received literal `qk` in the middle of a line-drawing border. The replay now
  restores the designated character sets and active shift after repainting the grid.
  It also sets them before saving the cursor. In live Rozi, both endpoints reported
  `MARK┌──┐!` on Native, Alacritty and Ghostty.
- In nine columns, editing a line with a tab and wide-character padding could change
  copied text when the next character arrived. Restoring a pending wrap by reprinting
  a glyph could disturb the preceding line. Native now restores that state without
  overwriting the tab. Seed 58815 exercises the first subsequent write.
- Native treated selective erase as ordinary erase. A protected A followed by an
  ordinary B now gives `A !` after selective line erase and printing `!`. Protection
  survives SGR resets and replay. Protected history uses VT when binary v1 cannot
  carry it. Ghostty replay preserves protection on existing cells. Alacritty still
  gives `AB!` in the live test.
- The Alacritty adapter gave VTE extra bytes when finishing a UTF-8 character.
  On `é é`, a cut inside the first character could lose the space. The adapter now
  feeds leading continuation bytes individually. The corpus enforces the expected
  result without the two previous exceptions.
- A separate loss could occur when Rozi resynchronized between bytes. In three
  controlled floods the server exported its screen just after byte `C5` of `ł`
  on job 33000. The server kept the letter and the client lost it every time.
  Replay now ends with the incomplete scalar's prefix, at most three bytes.
  All three engines passed three forced splits each. The unit test covers every
  split of two-, three- and four-byte characters across all nine engine pairs.

A replay represents committed state. Hosts should [wait for synchronized updates](../../widgets/terminal.md#exporting-replay-bytes)
and checkpoint between control sequences. An unconditional export in the middle of
`CSI ? 2026 h HELLO` still omits HELLO on Native and Alacritty. The new
`synchronized_update_pending()` query lets a host defer that export. The experiment
did not change Rozi's checkpoint scheduler. Alacritty and Ghostty still lose custom
tab stops and scrolling margins on replay. Ghostty's active protection setting
and its saved cursor after an intervening resize remain unverified.

## Ingestion

Native led both integrated alternatives on 20 of 21 inputs. Including standalone
rio-vt, Native led 14. Each row counts once, regardless of how often real users
encounter it. The gain column compares the two Native builds.

The largest wins came on repeated records. Plain whole-buffer output and plain
64 KiB reads fell about 3%. Ghostty led on whole-buffer synchronized frames
by 7%, while Native led on the same frames in 4 KiB reads.

| Input, MiB/s ↑ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| Plain, whole | 2,053 | 1,994 | 176 | 879 | 1,370 | 0.97× |
| Mixed ANSI, whole | 238 | 3,574 | 143 | 156 | 293 | 15.00× |
| Two styles, whole | 187 | 3,278 | 132 | 134 | 232 | 17.53× |
| Bare CSI, whole | 196 | 2,856 | 142 | 195 | 301 | 14.57× |
| Changing RGB pairs, whole | 214 | 218 | 198 | 168 | 317 | 1.02× |
| Latin, whole | 1,066 | 1,066 | 164 | 657 | 252 | 1.00× |
| Cyrillic, whole | 1,282 | 1,273 | 158 | 610 | 169 | 0.99× |
| Multilingual CJK, whole | 556 | 701 | 77 | 600 | 188 | 1.26× |
| Emoji status, whole | 198 | 2,623 | 135 | 336 | 148 | 13.24× |
| Synchronized frames, whole | 147 | 464 | 178 | 497 | 944 | 3.15× |
| Plain, 64 KiB | 1,961 | 1,895 | 176 | 831 | 1,361 | 0.97× |
| Mixed ANSI, 64 KiB | 193 | 1,419 | 140 | 153 | 293 | 7.34× |
| Emoji status, 64 KiB | 197 | 1,759 | 133 | 321 | 149 | 8.94× |
| Plain, 64 B | 340 | 392 | 130 | 29.65 | 1,081 | 1.15× |
| Mixed ANSI, 64 B | 119 | 173 | 90 | 23.20 | 262 | 1.45× |
| Synchronized frames, 4 KiB | 408 | 449 | 177 | 366 | 941 | 1.10× |
| Ordinary frames, 4 KiB | 411 | 449 | 178 | 373 | 942 | 1.09× |
| Numbered Japanese, 4 KiB | 278 | 407 | 111 | 372 | 187 | 1.46× |
| Continuous clusters, 4 KiB | 83 | 204 | 102 | 58 | 110 | 2.44× |
| Neovim, 4 KiB | 267 | 289 | 171 | 162 | 441 | 1.08× |
| btop, 4 KiB | 272 | 300 | 175 | 155 | 209 | 1.10× |

Five fresh-process rotations per case on CPU 6, 120×40 with 2,000 history rows.
The same input and chunk sizes went to each engine. Timing covered only the feed
loop. The table gives median MiB/s. We adapted [Rio's benchmark generators](https://github.com/raphamorim/rio/tree/2956580a62e1b3fd68b276cb6b35488bdfe41586/rio-vt/benches)
with a 4 MiB target rounded up to complete records. The three integrated engines
use `TerminalScreen::process_bytes` with `terminal-native`, `terminal-ghostty`
and `terminal-images`. Alacritty is 0.26.0 and libghostty-vt is 1.0.2.
Standalone rio-vt 0.5.32 uses its own grid and a void listener. It skips framework
observers. Erase-display history policies also differ. Ghostty kept zero history
rows on the frame tests where the others kept 2,000.

The numbered Japanese input is 45,000 lines of six digits, a space and ten copies
of 日本語 followed by CRLF. Continuous clusters enable mode 2027 and repeat
`🧑🏽‍🚀🇵🇱é❤️中` 100,000 times. The editor and monitor samples repeat recorded
Neovim and btop bytes 128 times.

### What changes when the rows differ

The parser can copy an exact repeat of a printable CRLF record after checking the
pen, scroll region and parser effects. Adjacent wrapped lines can belong to one
record. A query, link or cursor move breaks this shortcut. Whole-buffer speedups
on repeated records predict little about a log with changing job IDs.

In six additional alternating pairs during compilation, adding a six-digit counter
and a space to every record changed the result. Repeated emoji status with a counter
went from 196 to 203 MiB/s in one write. Numbered mixed ANSI went from 263 to
259 MiB/s in one write, 190 to 244 MiB/s at 64 KiB, and 113 to 151 MiB/s at
64 bytes. All replay hashes agreed with the baseline. With 16 active OSC 7501
records, plain 64-byte reads rose from 57 to 371 MiB/s by checking the status
revision instead of cloning every record twice per read.

Two gains also apply without repeated hard lines. Synchronized updates now search
the input for the first end marker before copying, and borrow complete frames.
A split marker only needs a search across the join. Continuous clusters skip
redundant segmentation work at known boundaries, including completed flag pairs.
A trailing zero-width joiner still requires a boundary check.

## Snapshots, history and resize

| Snapshot, ns ↓ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| Cursor only | 5,523 | 111 | 1,967 | 4,266 | 73 | 49.76× |
| Typing | 4,869 | 1,223 | 1,385 | 2,732 | 187 | 3.98× |
| Status row | 5,536 | 1,940 | 2,188 | 5,190 | 194 | 2.85× |
| Reverse index | 8,512 | 8,600 | 13,497 | 39,105 | 5,953 | 0.99× |
| Full repaint | 18,097 | 14,587 | 16,477 | 51,507 | 8,190 | 1.24× |

| History, ms unless noted ↓ | Previous Native | Native | Alacritty | Ghostty | rio-vt | Native gain |
|---|---:|---:|---:|---:|---:|---:|
| PSS delta, MiB | 17.52 | 17.63 | 18.80 | 54.14 | 54.82 | 0.99× |
| 100 scroll jumps | 1.89 | 1.57 | 2.06 | 5.18 | — | 1.20× |
| Replay export | 55.42 | 8.16 | 46.73 | 83.63 | — | 6.79× |
| Import | 10.97 | 11.42 | 37.58 | 19.34 | — | 0.96× |
| Full 120 → 70 | 9.04 | 4.00 | 85 | 9.16 | 13.37 | 2.26× |
| Full 70 → 120 | 4.27 | 1.32 | 30.21 | 3.41 | 1.49 | 3.23× |
| Fixed 120 → 72 | 0.62 | 0.59 | 28.38 | 1.50 | 1.87 | 1.05× |
| Fixed 72 → 120 | 0.56 | 0.57 | 14.55 | 1.12 | 0.56 | 0.99× |
| Distinct 120 → 72 | 2.62 | 0.75 | 28.42 | 1.46 | 1.84 | 3.48× |
| Distinct 72 → 120 | 1.74 | 0.56 | 14.89 | 1.09 | 0.56 | 3.11× |

Snapshot measurements time only snapshot construction after applying each change,
averaged over 2,000 updates after 100 warm-ups. The benchmark drops each returned
framework snapshot before the next write. Rio updates a persistent visible grid
from damage, which omits work such as constructing the framework's text view. Native shares immutable rows on cursor motion.
Retaining an older frame can still require copying on a later edit.

For full history, send 350,000 uniquely numbered RGB lines in 4 KiB reads with
50,000 history slots. Measure memory relative to an empty screen. Jump to 100
offsets at 500-row intervals. Each integrated engine exported 6,556,306 bytes and
restored the text exactly. Each widening retained a suffix of the generator.
Ghostty retained more rows after reflow. A spare-capacity test starts with 10,000
numbered rows of 14 groups of two Han characters followed by `abc`. Vary each
pair independently using xorshift64 (13, 7, 17), seeded by row number plus one.
Column 72 splits a wide glyph. All tests at that margin restored the full text.

A separate six-rotation control at widths 71, 73 and 74 during compilation
found a tradeoff on distinct content. Narrowing took 0.70–0.72 ms, down from
1.09–1.14 ms. Widening took 0.51–0.52 ms, up from 0.48–0.49 ms. The post-widen
PSS delta was about 7.1 MiB, up from 6.9 MiB. All 108 round trips across the
baseline, Native and Ghostty preserved all text.

## Live sessions and limits

Rozi used an isolated Linux test build of `9bfc6e6d` with the
[four-engine audit's compatibility edits and engine selector](default-engine-audit.md#candidate-and-scope).
Vim, Neovim, less and nested tmux reached both file markers,
resized and recovered the bottom marker on the next G. The pagers moved off that
marker during resize. All three sessions detached and reattached with animations disabled. An earlier
probe with animations enabled timed out looking for the raw marker on Alacritty.

For each engine, twelve floods sent 12,000 dense rows then 50,000 seeded Latin
rows. Use Python's `Random(222)`, 77 draws per job from `aüšłêßéź`, and a distinct
end marker per flood so a replay cannot satisfy the next wait. Compare both the
server and client with the generator. All 600,000 Latin rows per engine matched
at each endpoint. In a separate million-line run, all six endpoints returned
the expected 50,034 data lines. Native server/client PSS went from 28.8/40.6 MiB
at 250,000 lines to 29.3/41.8 MiB after one million, before full captures.

| Median session p99, µs | Native | Alacritty | Ghostty | Native over 1.10× |
|---|---:|---:|---:|---:|
| Idle, single | 153.3 | 159.3 | 167.7 | 4/10 |
| Idle, eight keys | 170.8 | 163.2 | 170.4 | 4/10 |
| Compile, single | 150.2 | 193.0 | 187.6 | 3/10 |
| Compile, eight keys | 188.9 | 214.8 | 232.3 | 3/10 |

Rotate Native, Alacritty and Ghostty over ten sessions each. Time one echo after
each of 2,000 paced keys and each of 1,000 eight-key bursts following warm-up.
Stop at the client frame terminator. Count a miss when Native p99 exceeds 1.10
times the faster reference in the same round. The compilation run included
compiler activity in 293 of 364 sampling intervals. The idle run had none in
344 intervals. Median paired ratios to the faster reference were 0.960 for
single keys and 0.963 for bursts during compilation. The respective 95%
bootstrap intervals across sessions were 0.831–1.162 and 0.767–1.130.
The earlier concurrent runs varied widely, so the medians alone cannot establish
a latency advantage.

These are local PTY measurements. The shipping Rozi build, remote sessions,
desktop presentation, Windows and macOS still need qualification.

## Correctness checks

- The final all-feature workspace run passed 5,869 tests with 29 ignored.
  Native and Ghostty overrides each passed 5,008 library tests.
- Release checks with and without images each covered one million malformed
  streams, 50,000 structured Unicode streams, 8,502,396 edit cuts, 50,907
  recorded-program cuts and the original 36,330 splits across 1,033 traces.
- All 3,944 fully qualified Unicode 17 emoji preserved text and occupied two
  columns with mode 2027 enabled. Another 100,000 mixed streams matched one-byte
  delivery and the build before the grapheme optimization.
- Across 100,000 seeded edit streams, immediate replay, the next print, widening,
  and DECRC followed by a print gave zero self-replay mismatches. Repeating the
  checks after narrowing and widening also passed. All 10,000 generated reflow
  histories kept the baseline digests at five geometries.
- Against the two integrated references the existing union of 1,435 flagged
  seeds stayed unchanged. The viewport flag compares text and cursor. The broader
  flag adds physical text, wraps and replies. Native's serialized bytes changed on
  22 seeds. None changed the corresponding live observations. These flags still
  need individual conformance judgments.
