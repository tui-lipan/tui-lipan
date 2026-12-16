# Insert mode, line redraws and fragmented input

This experiment (vt-boost-runs) compares [the previous candidate](split-reads-and-repeats.md)
at `33ecaae` with `2ae278a` on the local `vt-boost/main` branch. Native stays opt-in.
The largest win is specific to terminal insert mode, enabled by `CSI 4 h`. An editor
can implement its own insert mode without ever sending this command.
With the command active, 45,000 long lines reached an attached Rozi client in
8.91 ms, down from 214.24 ms. Replaying a captured Bash editing session yielded
a 2.05× gain under VT102 and a 6% slowdown under xterm.

## Row edits

### Shift the suffix once per inserted run

- **Idea** — inserting one character moves the text to its right. Repeating that shift for
  each character in a long read copies the same suffix many times. Move the surviving
  text once per row and keep deferred, unstyled ASCII in its byte buffer.
- **Where** — `4e50acc`, Native `edit.rs` and `grid.rs`. For styled or wide cells, the
  existing shift operation handles both ends of a cut glyph. Special character sets
  and the last column still use the scalar writer.
- **Result** — all insert cases improved in all 14 alternating pairs at both widths.
  The first prototype shifted whole cells in batches. It cut the 120-column long
  line case from 89.13 to 14.57 ms over three exploratory pairs. Keeping the row
  compact cut it further to 2.57 ms in the final trials.
- **Verdict** — adopted. The input generator uses 45,000 updates with changing numbers.
  `insrep` also uses the repeat command optimized in the previous round.
- **Revisit if** — styled insertion is common enough to justify shifting style runs.
- **Evidence** — [paired edit and client timings](insert-and-redraw-trials.tsv),
  external `work.rs` and `ins1-work.tsv`, plus `crates/lipan-vt/tests/streams.rs`.

| Standalone feed, 4 KiB reads | Columns | Before (ms) | After (ms) | Speedup |
|---|---:|---:|---:|---:|
| Eight characters (`ins8`) | 120 | 8.74 | 0.63 | 13.88× |
| Insert after column eight (`ins`) | 120 | 18.37 | 0.94 | 19.57× |
| Numbered long lines (`inslong`) | 120 | 89.73 | 2.57 | 34.88× |
| Colored insertion (`insrich`) | 120 | 21.04 | 6.99 | 3.01× |
| Progress using REP (`insrep`) | 120 | 106.77 | 1.87 | 57.08× |
| Progress using REP (`insrep`) | 240 | 242.26 | 1.90 | 127.66× |
| Same progress without insert mode (`progress`) | 120 | 2.29 | 2.30 | 0.99× |

### Preserve compact lines across erase and redraw

- **Idea** — a short status line often ends in `CSI K` to clear the rest of the row.
  Leave an untouched blank suffix alone. Clip deferred ASCII and its final style
  runs on shorter redraws. Continue reporting damage and clearing the wrap flag.
- **Where** — `4e50acc`, Native grid and erase handling. Selective erases, colored
  backgrounds and edits that require splitting a style run retain the cell path.
- **Result** — at 120 columns, 45,000 short updates fell from 2.68 to 1.13 ms.
  Colored logs with erase fell from 11.92 to 6.07 ms. Both improved in all 14
  pairs. The same log without erase changed little, from 2.82 to 2.78 ms. Alternating colors on
  a 64-character field regressed from 4.00 to 4.35 ms in 14/14 pairs.
- **Verdict** — adopted. The gain depends on which erase command the application uses.
  Rich emitted 601 full-line erases in its capture and remained close to baseline.
- **Revisit if** — alternating field colors dominate a trace.
- **Evidence** — [paired trials](insert-and-redraw-trials.tsv), cases `short`, `log`,
  `rawlog`, `color` and `rich`.

## Small reads

### Finish text and color sequences before creating a dispatcher

- **Idea** — a read split in the middle of UTF-8 or SGR can finish one sequence
  and start the next. Keep only the incomplete suffix and stop before controls
  that require observers or replies.
- **Where** — `42e8606`, Native `parser.rs` and `NativeEngine::feed`. The grid change
  in `4e50acc` also defers cell creation for shorter ASCII prefixes at column zero.
- **Result** — Native led rio-vt 0.5.32 on all 24 variable-read medians and 284/288
  pairs. The smallest lead was 0.6% on emoji. Native improved over the previous
  Native build in 18 of 24 medians.
- **Verdict** — adopted. Moving the short parser ahead of the existing plain ASCII
  check cost throughput in exploratory trials, so plain text keeps priority.
- **Revisit if** — the narrow margins disappear on another host or compiler.
- **Evidence** — [variable reads](insert-and-redraw-variable.tsv), 12 rotated trials per
  case with equal seeded boundaries. Rates are MiB/s. Higher is better.

| Variable reads | Before | Native | Rio | Native wins vs Rio |
|---|---:|---:|---:|---:|
| Mixed ANSI, 1–15 B | 174.32 | 207.34 | 196.52 | 11/12 |
| Emoji, 1–15 B | 69.57 | 76.44 | 75.98 | 11/12 |
| Neovim, 1–15 B | 248.77 | 250.64 | 245.44 | 12/12 |
| Plain, 1–15 B | 295.24 | 303.16 | 283.26 | 12/12 |
| Mixed ANSI, 1–31 B | 239.87 | 228.14 | 224.88 | 11/12 |
| Emoji, 1–31 B | 86.36 | 87.84 | 82.01 | 12/12 |
| Distinct CJK, 1–63 B | 172.41 | 156.41 | 136.42 | 12/12 |

### Keep interleaved Unicode and control bytes on one parser path

- **Idea** — avoid setting up two parsers when a short read alternates UTF-8 glyphs
  and escape sequences. Route these directly to the dispatcher for reads of
  16 bytes or more.
- **Where** — `2ae278a`, `NativeEngine::feed`.
- **Result** — the first integrated candidate fell from 359 to 303 MiB/s on distinct
  truecolor in 64-byte reads. In seven exploratory rotations, extending the short
  parser dropped it further to 235 MiB/s. Routing directly to the dispatcher
  reached 436 MiB/s. In the final comparison it reached 446 MiB/s against
  367 for the previous Native and 282 for Rio.
- **Verdict** — adopted. The final implementation also regressed on variable CJK
  reads up to 63 bytes, down 9% against the previous Native.
- **Revisit if** — profiling identifies an inexpensive way to handle short mixed runs.
- **Evidence** — external `adjacent.tsv`, `escape.tsv` and the fixed trials below.

### Fixed reads and recording

Native led Rio on all 56 [fixed-size feed medians](insert-and-redraw-feed.tsv),
winning 843/848 pairs. The first 52 cases used 14 rotations and the last four used
30. Native improved on its own previous median in 45/56 cases. On the 21 common
adapter cases, integrated Native led Alacritty and Ghostty in all 294 pairs each
and improved over its previous implementation in 13 medians.

The largest fixed-read regression was btop in 4 KiB reads, down from 337 to
317 MiB/s in all 14 pairs. With recording and protocol observers enabled,
4 KiB Neovim dropped from 297 to 287 MiB/s in 10/10 pairs. See the external
`server/server.tsv` for the separate recording trials.

## An attached Rozi client

### Compare two Bash terminal profiles

- **Idea** — capture Bash Readline inserting text before an existing suffix under
  `TERM=vt102` and `TERM=xterm-256color`. Repeat each frozen stream to just
  under 4 MB and measure engine time separately from the time to receive a marker
  at an attached client's PTY.
- **Where** — archived `capture_readline.py` and `rozi/perf.py`. Rozi 0.3.1 protocol 52,
  Native on both sides, CPUs 1–6, 120 × 40 cells, 50,000 history lines.
- **Result** — Readline sent 50 insert-mode sequences in the VT102 capture. That
  replay fell from 15.30 to 4.91 ms standalone in 14/14 pairs. The xterm profile
  used `CSI 21 @` and regressed from 6.60 to 7.67 ms in all 14 pairs. These
  measurements include the entire replay. Individual keystrokes need separate tests.
- **Verdict** — the improvement reached the attached client when the producer used
  insert mode. The client took 11% longer to display short redraws despite a faster
  standalone feed. Changing logs and Rich were close to baseline.
- **Revisit if** — character insertion with `CSI @` appears frequently in modern sessions.
- **Evidence** — [client trials](insert-and-redraw-trials.tsv), six alternating rounds
  with one excluded warmup and two timed passes per workload in each round.

| Trigger to final marker | Before (ms) | After (ms) | Faster pairs |
|---|---:|---:|---:|
| Eight-character inserts | 22.39 | 4.27 | 12/12 |
| Long lines in insert mode | 214.24 | 8.91 | 12/12 |
| Insert mode plus REP | 245.41 | 9.91 | 12/12 |
| Short redraws | 6.35 | 7.04 | 1/12 |
| Colored logs with erase | 27.96 | 15.37 | 12/12 |
| Bash VT102 recording | 36.63 | 17.88 | 12/12 |
| Bash xterm recording | 13.61 | 14.43 | 1/12 |
| Rich recording | 11.33 | 11.37 | 6/12 |
| Git recording | 5.25 | 5.41 | 5/12 |
| Changing logs | 6.43 | 6.47 | 6/12 |

## Correctness

- Two sets of 40,000 fragmented streams matched the previous revision on
  480,000 reply batches and 213,516 full-state comparisons. An additional
  20,000 streams matched published lipan-vt 0.1.0.
- All 4,612 intermediate views of seven recordings matched across chunk sizes
  of 1, 15, 37 and 4,096 bytes. Checks covered text, cells, wraps, cursor and damage.
- Bare and images plus serialization each passed 36,330 historical splits,
  one million malformed streams, 50,000 structured Unicode streams, 8,502,396 edit
  cuts and 50,907 recording cuts. All 27 recorded programs passed on all three engines.
- All 45 live flood checks matched. Two Kitty reconnects under headless Sway
  preserved every tested image pixel. Vim and Neovim passed resize checks.
  The end marker in less disappeared immediately after resize, directly and under
  tmux, on all three engines. Pressing `G` restored it.

## Measurement pitfalls

- Linux, Ryzen 7 9700X, Rust 1.96.1, release builds. The engine probes used CPU 6
  and 2,000 history lines. Times are medians, with ratios calculated before rounding.
  A faster feed loop need not imply equivalent behavior across engines.
- A preliminary fixed-read run resumed after interruption. The final revision
  completed a fresh run. The first client timing attempt on that revision timed
  out waiting for nine ASCII R characters after Git output. The redraw emitted
  only eight. We discarded that incomplete timing attempt. The final harness
  uses distinct Cyrillic markers absent from the ASCII payloads and checks each
  marker in both the client and server after stopping the timer.
- The Rozi build uses an isolated integration checkout with compatibility changes.
  PTY timing stops before physical presentation. Windows, macOS and loaded input
  latency were outside this Linux run.
- The external archive `vt-boost-runs/lipan-vt-2ae278a.tar.gz` includes the generators,
  recordings, standalone sources and lockfiles. Run `CPU=6 ./edits.sh`, `CPU=6 ./run.sh`
  and `CPU=6 python3 vary.py` separately from the extracted directory on an available
  core. The portable runner omits the framework and Rozi. Code layout can shift
  close results.
