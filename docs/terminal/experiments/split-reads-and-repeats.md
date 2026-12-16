# Split reads and repeat commands

This follow-up (vt-boost-next) compares the [previous candidate](fragmented-reads-and-recording.md)
at `7e6ae20` with `005f07e` on the local `vt-boost/main` branch. Native remains opt-in.
The largest improvement depends on how the application writes a repeated character.
A 120-column progress bar sent with REP took 14.3× less time to process in the engine.
Through an attached Rozi client the speedup was 2.90× with REP and 1.15× with literal text.

## Repeated characters and scrolling

### Process a printable REP as a run

- Idea: `#` followed by `CSI 112 b` writes 113 copies of the same character.
  Reuse the normal ASCII writer for runs of eight or more printable repeats.
- Where: `005f07e`, `crates/lipan-vt/src/engine/native/control.rs`. A 256-byte stack
  buffer bounds the temporary storage even for large repeat counts.
- Result: all 14 pairs improved for each REP workload below. The captured ncurses
  stream emitted zero REP commands and improved in only four pairs.
- Verdict: adopted. It removes per-character dispatch while preserving the literal
  writer's handling of wrapping, character sets, insertion, style and damage.
- Revisit if: profiling shows real applications spend time on short or non-ASCII repeats.
- Evidence: [paired timings](repeat-trials.tsv), `crates/lipan-vt/tests/streams.rs`
  and the external `work.rs` and `views.rs` probes.

| Standalone feed, 4 KiB reads | Viewport | Before (ms) | After (ms) | Speedup |
|---|---:|---:|---:|---:|
| 45,000 bar updates with REP | 120 × 40 | 32.90 | 2.30 | 14.29× |
| 45,000 bar updates with REP | 240 × 60 | 65.68 | 2.85 | 23.07× |
| 45,000 numbered lines with REP | 120 × 40 | 40.73 | 3.52 | 11.57× |
| 400 ncurses frames repeated eight times | 120 × 40 | 18.85 | 19.02 | 0.99× |

### Rotate the viewport on reverse index

- Idea: rotate the row deque when scrolling down across the entire screen.
- Where: `80fbf94`, Native grid. The partial-margin path stays separate.
- Result: 45,000 reverse indexes fell from 2.54 to 1.26 ms at 40 rows and
  from 5.09 to 1.27 ms at 200 rows. Both improved in 14/14 pairs. With partial
  margins at 200 rows the change was small, 20.29 to 20.00 ms in 10/14 pairs.
- Verdict: adopted. The full-screen operation avoids shifting rows one by one.
- Revisit if: partial scrolling dominates a recorded workload.
- Evidence: [paired timings](repeat-trials.tsv), cases `down` and `part`.

## Fragmented reads

### Keep split UTF-8 on the printable path

- Idea: retain a valid incomplete scalar, join a bounded printable prefix from
  the next read, and leave malformed input to the parser. Find control bytes
  in eight-byte blocks. Reuse joined widths for exact cluster matches.
- Where: `80fbf94` and `9ce949f`, Native grid, parser and cluster handling.
- Result: Native won all 144 pairs on the previous variable-read matrix.
  With the additional 1–15 and 1–63 byte ranges it led rio-vt 0.5.32 on 22 of
  24 medians and 263 of 288 pairs. The two losses below persisted across all seeds.
- Verdict: adopted. Keep ASCII accumulation separate from already encoded UTF-8.
  A prototype that stored both as bytes slowed CJK with reads up to 8,191 bytes
  from about 660 to 555 MiB/s. The final implementation reached 663 MiB/s.
- Revisit if: short ANSI and emoji fragments are frequent in an application trace.
- Evidence: [variable reads](split-reads-variable.tsv), 12 rotations per case.
  Each engine received the same precomputed chunk boundaries for a given seed.

| Standalone feed, MiB/s | Before | Native | Rio | Native wins vs Rio |
|---|---:|---:|---:|---:|
| Plain, 1–31 B | 331.81 | 457.13 | 414.58 | 12/12 |
| Mixed ANSI, 1–31 B | 206.52 | 237.06 | 222.60 | 12/12 |
| Emoji, 1–31 B | 58.12 | 83.67 | 81.07 | 12/12 |
| Mixed ANSI, 1–15 B | 162.55 | 177.25 | 194.77 | 0/12 |
| Emoji, 1–15 B | 50.38 | 70.51 | 76.11 | 0/12 |
| Plain, 1–8,191 B | 2,751.31 | 2,666.18 | 1,317.77 | 12/12 |

On [fixed reads](split-reads-and-repeats.tsv), standalone Native led Rio on all
56 medians and 844/848 pairs. Its smallest median lead was 3.3% on plain 512-byte
reads. Native improved on its own baseline in 41/56 cases. Changing log lines in
4 KiB reads fell from 2,074 to 1,947 MiB/s, slower in 29/30 pairs. The integrated
adapter improved in 14/21 medians and led Alacritty and Ghostty in every one of
294 pairs per engine. These comparisons time ingestion only.

## Attached Rozi client

### Compare equivalent bars over the PTY

- Idea: send the same progress bar either as REP or 113 literal characters.
  Time from triggering the producer to receiving the final marker in the client PTY.
- Where: external `rozi/perf.py`, Rozi 0.3.1 integration checkout, protocol 52,
  Native on both sides, 120 × 40 cells and 50,000 rows of history.
- Result: [paired timings](repeat-trials.tsv) cover six alternating rounds,
  each with one warmup excluded and two measured passes per workload.
- Verdict: the REP gain reaches the client. Synchronized updates were slower
  on the median with inconsistent pair results.
- Revisit if: a real capture uses REP heavily. Count the commands first.

| Workload | Before (ms) | After (ms) | Faster pairs |
|---|---:|---:|---:|
| Progress with REP | 72.78 | 25.10 | 12/12 |
| Literal progress | 28.40 | 24.68 | 12/12 |
| ncurses recording four times | 92.52 | 84.42 | 9/12 |
| Changing logs | 6.02 | 5.78 | 7/12 |
| Dense color | 30.06 | 29.03 | 8/12 |
| Random RGB | 19.15 | 18.72 | 6/12 |
| Synchronized updates | 9.57 | 10.09 | 5/12 |

## Correctness checks

- Both bare and images plus serialization passed the 36,330 historical cuts,
  one million malformed streams, 50,000 structured Unicode streams, 8,502,396
  edit cuts and 50,907 recording cuts per configuration.
- Across 40,000 fragmented streams the previous and new builds matched on
  240,000 reply batches and 106,675 full states. All timed standalone repeat
  probes matched on final text and cell hashes, wraps and cursor. The ncurses
  recording matched at 1,045 intermediate views including damage.
- All 45 live flood checks matched on client and server. Native retained the
  expected tail after one million lines. Both Kitty image reconnects matched
  pixel for pixel under headless Sway. Vim and Neovim passed resize checks.
  In less, directly and under tmux, the end marker was missing immediately
  after resize on all three engines. Pressing `G` restored it.

## Measurement pitfalls

- Linux, Ryzen 7 9700X, Rust 1.96.1, release builds. Standalone timings used
  logical CPU 6. Rozi used CPUs 1–6. Timings are medians. The fixed matrix
  uses 14 rotations for 52 cases and 30 for four additional cases. Dashes
  indicate unmeasured adapters. Equal input sizes do not prove equal engine semantics.
- Repeated bars are synthetic. The captured ncurses result did not reproduce
  an early speedup. Client PTY timing excludes presentation on a physical display.
  This round did not measure loaded keystrokes or repeat Windows and macOS checks.
- The external archive `vt-boost-next/lipan-vt-005f07e.tar.gz` includes the
  standalone sources, fixtures and lockfiles. From the extracted directory run
  `CPU=6 ./run.sh`, `CPU=6 python3 vary.py` and `CPU=6 ./repeats.sh` separately
  on an available core. The portable harness builds fewer executables than the
  integrated run. Code layout can change close results.
