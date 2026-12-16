# Four standalone terminal engines

**lipan-vt led 52 of 67 ingestion cases where all four engines were ranked.**
It used the least active memory in both scrollback tests and extracted 50,000
styled lines as plain text in 0.681 ms. Ghostty took 10.206 ms for the same
warmed read and used less memory after idle compression.

These measurements cover the terminal engine alone. Each engine runs in a
separate release executable. The timer excludes tui-lipan adapters, Rozi,
PTY transport and rendering. The [isolated workspace](Cargo.toml) has its own
[lockfile](Cargo.lock) and avoids linking Rio and Ghostty's conflicting SIMD symbols.

| Engine | Version | Direct API measured | Build isolation |
| --- | --- | --- | --- |
| `lipan-vt` | `0.1.1` (local `crates/lipan-vt`, `4c140430`) | `lipan_vt::Terminal` (`default-features = false`) | `bench-lipan` |
| `alacritty_terminal` | `=0.26.0` + `vte =0.15.0` | `Term<VoidListener>` + `Processor<StdSyncHandler>` | `bench-alacritty` |
| `libghostty-vt` | `1.0.2` (vendored via `tui-lipan-ghostty-vt-sys`) | Direct `<ghostty/vt.h>` C FFI (`ghostty_terminal_*`, `ghostty_render_state_*`, `ghostty_formatter_*`) | `bench-ghostty` |
| `rio-vt` | `=0.5.32` (`default-features = false`) | `Crosswords<VoidListener>` + `Processor` | `bench-rio` |

## Ingestion results

Each case is one input and one read-size setting. The leader has the highest
median MiB/s over nine trials. The counts give each case equal weight, including
multiple sizes for the same input. Small leads can change with run order or hardware.

| Cases | lipan-vt | Alacritty | Ghostty | Rio |
| --- | ---: | ---: | ---: | ---: |
| [Fixed reads](results/fixed-summary.tsv), all four ranked | 37 | 0 | 8 | 2 |
| [Variable reads](results/variable-summary.tsv), all four ranked | 15 | 0 | 3 | 2 |
| **All four ranked, 67 cases** | **52** | **0** | **11** | **4** |
| Fixed reads including exclusions, 56 cases | 46 | 0 | 8 | 2 |
| Variable reads including exclusions, 24 cases | 17 | 0 | 5 | 2 |
| **Including exclusions, 80 cases** | **63** | **0** | **13** | **4** |

The original 21 workloads are a subset of the fixed reads, marked `orig21=1`.
lipan-vt led **20/21** including six cases with an exclusion, or **14/15** with
all four ranked. Rio led the remaining case, btop repeated 128 times at 120×40.
The [recorded application tests](#recorded-applications) use the recording's own size.

| Selected inputs, median MiB/s ↑ | lipan-vt | Alacritty | Ghostty | Rio |
| --- | ---: | ---: | ---: | ---: |
| Repeated plain text, 4 KiB | **2,393.20** | 256.14 | 2,174.77 | 1,353.75 |
| Changing lines, 4 KiB | 1,920.70 | 255.93 | **2,140.48** | 1,315.77 |
| Mixed ANSI, 4 KiB | **508.54** | 213.04 | 285.39 | 288.46 |
| Numbered Japanese, 4 KiB | **1,017.20** | 269.09 | 808.94 | 972.12 |
| Numbered Japanese, 64 B | 191.10 | 252.39 | 477.21 | **485.35** |
| btop, 4 KiB | 327.90 | 266.64 | 329.94 | **346.73** |

Ghostty led all tested fixed plain reads from 128 through 2,048 bytes and
several small variable reads of CJK and emoji. Repeated lines can benefit from
row reuse. Use changing lines and recordings to judge less repetitive streams.

### Why Rio's initial mode matters

The suite starts with grapheme clustering off and discards terminal replies.
The `emoji`, `lat-emoji-cluster` and `resize-emoji-10k` inputs request DEC mode 2027
explicitly. Rio normally starts with clustering on. In a separate
[12-rotation control](results/rio-mode-control.tsv), changing that setting
reversed the order on both inputs. These trials are separate from the 80 cases.

| Median MiB/s ↑ | Rio default | Rio clustering off | lipan-vt clustering off |
| --- | ---: | ---: | ---: |
| btop, 4 KiB | 208.51 | **348.02** | 326.95 |
| Numbered Japanese, 64 B | 157.30 | **471.14** | 191.74 |

To repeat the control, build a second copy of [bench-rio](crates/bench-rio/src/main.rs)
that skips `term.set_grapheme_clustering(false)` when `RIO_DEFAULT` is set.
Use this binary for both Rio variants. For each of `fixed btop 4096` and
`fixed cjk 64`, run Rio default, Rio off and bench-lipan in fresh processes
on CPU 6, rotating the first variant each round. Pass
`--corpus-dir tests/fixtures/terminal-corpus` from the repository root.
Final normalized text, visible glyphs, cursor and history counts agreed.
btop exits to a blank screen, so this check cannot establish intermediate frame parity.

## Reproduce the suite

Run from the repository root on Linux with Python 3, Rust, Zig and `taskset`.
Choose a logical CPU allowed by your environment. Use `--cpu -1` to skip pinning.

```sh
export CARGO_TARGET_DIR="$PWD/target"
cargo test --locked --manifest-path benches/standalone-vt/Cargo.toml
python3 benches/standalone-vt/run.py --build --cpu 6
```

The runner writes to `target/standalone-vt-results/` by default, keeping the
[reference results](results/) intact. Use `--quick` for a smoke test or
`--suite observe --out-dir target/observe` for one suite. Use `--build` after
source changes to avoid reusing stale binaries.

The [reference run](results/environment.json) used Linux x86-64 on a Ryzen 7
9700X, logical CPU 6, performance governor and boost enabled. Rust 1.96.1 built
the release binaries. Zig 0.17.1 built vendored Ghostty in ReleaseFast mode
with a baseline CPU target. The sys crate includes local patches. The harness
calls the upstream C API. The recorded Git revision identifies the engine source
before the benchmark files were committed.

Each trial uses a new process. Engine order rotates by case and trial.
The tables report medians across nine rotations for ingestion, recordings and
small writes, five for memory and seven for resizing and observation. The
[workloads](crates/common/src/workloads.rs) use a 120×40 terminal with 2,000
history rows for ingestion and small writes, 50,000 for memory and resizing.
Variable reads share a seed across engines and change it each rotation.

## What verification covers

The [verification table](results/verification.tsv) has 113 rows across all
suites. `na` marks a check that does not apply or has no independent expectation.
The runner rejects explicit expectation failures, inconsistent latency passes
and changes to recorded output metadata across rotations.

- The [independent checks](crates/common/src/expected.rs) cover specific properties
  of 35 ingestion cases. The other 45 rely on comparing engines. All 80 agreed
  on final viewport text and cursor among ranked engines. Styled viewport digests
  agreed in 64. On `mixed` and `two`, Rio retains foreground color on blank cells.
- Extracted history can differ even when the visible screen matches. Alacritty
  and Rio join soft wraps. lipan-vt and Ghostty keep physical line breaks.
  Ghostty evicts whole pages, so it can retain fewer lines at the same cap.
- Recordings check markers or the final primary screen. Damage tests compare the
  updated mirror with a fresh viewport read. The full viewport test uses a
  generated styled grid. Extraction checks generated lines.

Thirteen ingestion cases exclude one engine. The raw times remain visible.

| Affected inputs | Engine omitted from the ranking | Reason |
| --- | --- | --- |
| Eight `emoji` cases | Alacritty | Lacks DEC mode 2027, changing cluster widths and wrap points |
| Three `sync` or `raw` cases | Ghostty | Erasing the display leaves zero history rows here, versus 2,000 on the others |
| Two `em` cases | Ghostty | Regional indicators occupy two cells each in legacy mode, versus one on the others |

## Other measurements

### Recorded applications

Each single-pass trial takes the median of 200 feeds into fresh terminals,
excluding construction. Sustained trials repeat the same recording. Both use
4 KiB reads at the recorded geometry with 2,000 history rows.

| App | Geometry | Single-pass µs ↓ (lipan / alacritty / ghostty / rio) | Sustained MiB/s ↑ (lipan / alacritty / ghostty / rio) |
| --- | --- | ---: | ---: |
| Neovim (`nvim-edit.vt`) | 80×24 | **22.1** / 56.0 / 44.4 / 35.0 | **670.6** / 276.4 / 381.6 / 453.5 |
| Cargo (`cargo-error.vt`) | 80×24 | **1.33** / 2.62 / 2.67 / 1.46 | **746.5** / 185.3 / 401.4 / 387.3 |
| btop (`btop-sample.vt`) | 80×24 | 53.7 / 60.7 / **46.4** / 46.7 | 346.9 / 276.7 / 334.9 / **351.9** |
| Bash (`bash-color.vt`) | 80×24 | 1.30 / 1.41 / 2.11 / **1.01** | 307.3 / 214.5 / 397.2 / **402.9** |
| Bash wide (`bash-color-120x40.vt`) | 120×40 | 1.30 / 1.40 / 2.67 / **1.01** | 307.3 / 206.1 / 378.1 / **394.0** |
| Git (`git-log.vt`) | 80×24 | **3.85** / 71.1 / 6.05 / 11.1 | **431.6** / 189.0 / 337.0 / 334.2 |

### Single-character and small-write latency (steady-state, amortized ns/write ↓, timer overhead `34.6 ns`)

| Case | `lipan-vt` | `alacritty_terminal` | `libghostty-vt` | `rio-vt` | Leader |
| --- | ---: | ---: | ---: | ---: | --- |
| `lat-ascii-1b` (1 B ASCII) | 13.2 (p99 71) | **9.0** (p99 31) | 12.9 (p99 31) | 11.2 (p99 31) | `alacritty_terminal` |
| `lat-cjk-3b` (3 B CJK) | 26.2 (p99 251) | **12.9** (p99 41) | 22.7 (p99 50) | 18.9 (p99 41) | `alacritty_terminal` |
| `lat-emoji-cluster` (2027) | **65.9** (p99 341) | 40.3* (excl.) | 89.9 (p99 441) | 92.8 (p99 211) | `lipan-vt` |
| `lat-styled-small` (~20 B) | **36.9** (p99 120) | 87.1 (p99 131) | 73.1 (p99 611) | 64.3 (p99 121) | `lipan-vt` |
| `lat-readline-edit` (~40 B) | **58.1** (p99 90) | 176.1 (p99 200) | 97.2 (p99 131) | 82.0 (p99 111) | `lipan-vt` |

\*`alacritty_terminal` does not implement DEC mode 2027 and is excluded from `lat-emoji-cluster` ranking.

### Active / idle memory & repeated 50k history rollovers (350,000 distinct lines, 120×40)

| Workload | Engine | Fill 50k (ms ↓) | Median rollover 50k (ms ↓) | Active PSS (MiB ↓) | Idle compress / Idle PSS | After full read PSS (MiB ↓) |
| --- | --- | ---: | ---: | ---: | --- | ---: |
| Styled RGB (`mem-styled-50k`) | `lipan-vt` | 11.87 | 9.66 | **17.83** | n/a | **22.56** |
| Styled RGB (`mem-styled-50k`) | `alacritty_terminal` | 41.25 | 30.70 | 139.93 | n/a | 144.75 |
| Styled RGB (`mem-styled-50k`) | `libghostty-vt` | **11.10** | **5.93** | 52.25 | 11.70 ms / **4.61 MiB** | 60.01 |
| Styled RGB (`mem-styled-50k`) | `rio-vt` | 22.03 | 23.69 | 54.93 | n/a | 61.19 |
| Plain ASCII (`mem-ascii-50k`) | `lipan-vt` | **3.37** | 2.96 | **3.60** | n/a | **8.40** |
| Plain ASCII (`mem-ascii-50k`) | `alacritty_terminal` | 36.92 | 27.31 | 139.92 | n/a | 144.75 |
| Plain ASCII (`mem-ascii-50k`) | `libghostty-vt` | 7.12 | **2.51** | 50.73 | 3.63 ms / **2.23 MiB** | 56.11 |
| Plain ASCII (`mem-ascii-50k`) | `rio-vt` | 10.91 | 5.73 | 48.82 | n/a | 53.64 |

Memory is process proportional set size (PSS) above the baseline taken after
allocating the input buffer and before constructing the terminal. The test
fills the history and rolls it over six times. Ghostty retained 49,746 styled
or 49,689 ASCII history rows. The others retained 50,000. Only Ghostty exposes
explicit idle compression. The [per-round samples](results/memory-rollover-raw.tsv)
include the retained tail checks and the first full read after compression.

### Resize reflow on distinct history (narrow / widen, ms ↓)

The 10k cases round-tripped the text exactly. Narrowing the full 50k history
evicts rows on every engine. That case checks the retained suffix and allows
different amounts of history to survive.

| Case | Widths | `lipan-vt` | `alacritty_terminal` | `libghostty-vt` | `rio-vt` | Leaders (narrow / widen) |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `resize-ascii-10k` | 120↔72 | **0.52** / **0.31** | 4.99 / 2.25 | 1.21 / 0.87 | 1.60 / 0.48 | `lipan-vt` / `lipan-vt` |
| `resize-styled-10k` | 120↔72 | **1.54** / 1.16 | 5.07 / 2.35 | 7.08 / 6.31 | 1.94 / **0.46** | `lipan-vt` / `rio-vt` |
| `resize-cjk-10k` | 120↔72 | **0.79** / **0.37** | 4.92 / 2.12 | 1.53 / 1.06 | 2.34 / 0.57 | `lipan-vt` / `lipan-vt` |
| `resize-emoji-10k` (2027) | 120↔72 | 4.73 / 2.39 | 9.84* / 4.99* | 10.54 / 9.82 | **2.26** / **0.50** | `rio-vt` / `rio-vt` |
| `resize-styled-50k-full` | 120↔70 | **12.03** / 3.72 | 29.52 / 5.09 | 37.54 / 16.81 | 14.77 / **1.59** | `lipan-vt` / `rio-vt` |

\*`alacritty_terminal` excluded on `resize-emoji-10k` (no DEC 2027).

### Viewport read, incremental damage, and text extraction

Extraction measures plain text, including from styled history. Each trial
warms the engine with one extraction, then averages ten reads. The memory
test above measures a separate first read after rollover.

| Case | Unit | `lipan-vt` | `alacritty_terminal` | `libghostty-vt` | `rio-vt` | Leader |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| `viewport-full` (40×120 styled) | ns ↓ | 12,868 | **11,222** | 46,453 | 24,914 | `alacritty_terminal` |
| `damage-cursor-only` | ns ↓ | 76.7 | 59.3 | 2,528.5 | **50.9** | `rio-vt` |
| `damage-single-char` | ns ↓ | **46.6** | 52.6 | 1,035.1 | 712.0 | `lipan-vt` |
| `damage-status-row` | ns ↓ | 414.4 | **375.9** | 3,462.6 | 717.0 | `alacritty_terminal` |
| `damage-scroll-region` | ns ↓ | **11,250** | 11,458 | 38,980 | 26,745 | `lipan-vt` |
| `damage-full-repaint` | ns ↓ | 14,228 | **12,237** | 46,791 | 27,246 | `alacritty_terminal` |
| `extract-ascii-50k` | ms ↓ | **0.68** | 19.28 | 9.84 | 15.91 | `lipan-vt` |
| `extract-styled-50k` | ms ↓ | **0.68** | 18.46 | 10.21 | 15.44 | `lipan-vt` |
| `extract-unicode-10k` | ms ↓ | **1.45** | 3.70 | 1.94 | 3.09 | `lipan-vt` |
