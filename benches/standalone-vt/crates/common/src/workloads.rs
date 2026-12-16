//! Deterministic workload generators, fixture loaders, and chunk iterators.
//!
//! Covers:
//! - The 56 fixed-read cases (containing the original 21) matching Rio's upstream
//!   `vt_input.rs` / `vt_sync.rs` and `output-pipeline-feed.tsv`
//! - The 24 variable-read cases matching `output-pipeline-variable.tsv`
//! - Five recorded applications from `tests/fixtures/terminal-corpus`
//! - Single-character and small-write latency sequences
//! - Repeated history rollover / active-idle memory streams
//! - Distinct ASCII, styled, CJK, and emoji resize histories
//! - Viewport, incremental damage, and text extraction workloads

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

pub const DEFAULT_ROWS: u16 = 40;
pub const DEFAULT_COLS: u16 = 120;
pub const DEFAULT_HISTORY: usize = 2_000;
pub const TARGET_BYTES: usize = 4 * 1024 * 1024;
pub const WHOLE_CHUNK: usize = 9_999_999;

#[inline]
pub fn xorshift64(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

/// Default path to `tests/fixtures/terminal-corpus` relative to this crate.
pub fn default_corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../tests/fixtures/terminal-corpus")
}

pub fn load_corpus_file(corpus_dir: &Path, filename: &str) -> Vec<u8> {
    let path = corpus_dir.join(filename);
    std::fs::read(&path).unwrap_or_else(|err| {
        panic!(
            "failed to read terminal corpus fixture {}: {err}",
            path.display()
        )
    })
}

/// One fixed-chunk ingestion case from the 56-case matrix.
#[derive(Clone, Copy, Debug)]
pub struct FixedCase {
    pub input: &'static str,
    pub chunk_bytes: usize,
    pub orig21: bool,
}

/// The exact 56 fixed-read cases (first 21 are the original suite).
pub const FIXED_CASES: &[FixedCase] = &[
    // Original 21
    FixedCase {
        input: "plain",
        chunk_bytes: 64,
        orig21: true,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 64,
        orig21: true,
    },
    FixedCase {
        input: "nvim",
        chunk_bytes: 4096,
        orig21: true,
    },
    FixedCase {
        input: "btop",
        chunk_bytes: 4096,
        orig21: true,
    },
    FixedCase {
        input: "sync",
        chunk_bytes: 4096,
        orig21: true,
    },
    FixedCase {
        input: "raw",
        chunk_bytes: 4096,
        orig21: true,
    },
    FixedCase {
        input: "cjk",
        chunk_bytes: 4096,
        orig21: true,
    },
    FixedCase {
        input: "emoji",
        chunk_bytes: 4096,
        orig21: true,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 65536,
        orig21: true,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 65536,
        orig21: true,
    },
    FixedCase {
        input: "em",
        chunk_bytes: 65536,
        orig21: true,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "sync",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "two",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "bare",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "unique",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "latin",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "cyr",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "east",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    FixedCase {
        input: "em",
        chunk_bytes: WHOLE_CHUNK,
        orig21: true,
    },
    // Additional 35 fragmentation and non-repeating cases
    FixedCase {
        input: "plain",
        chunk_bytes: 32,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 128,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 4096,
        orig21: false,
    },
    FixedCase {
        input: "nvim",
        chunk_bytes: 127,
        orig21: false,
    },
    FixedCase {
        input: "nvim",
        chunk_bytes: 1024,
        orig21: false,
    },
    FixedCase {
        input: "nvim",
        chunk_bytes: 65536,
        orig21: false,
    },
    FixedCase {
        input: "unique",
        chunk_bytes: 64,
        orig21: false,
    },
    FixedCase {
        input: "unique",
        chunk_bytes: 4096,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 4096,
        orig21: false,
    },
    FixedCase {
        input: "cjk",
        chunk_bytes: 64,
        orig21: false,
    },
    FixedCase {
        input: "emoji",
        chunk_bytes: 64,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 16,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 256,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 512,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 1024,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 2048,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 16,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 128,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 256,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 512,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 1024,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 2048,
        orig21: false,
    },
    FixedCase {
        input: "nvim",
        chunk_bytes: 64,
        orig21: false,
    },
    FixedCase {
        input: "nvim",
        chunk_bytes: 256,
        orig21: false,
    },
    FixedCase {
        input: "emoji",
        chunk_bytes: 256,
        orig21: false,
    },
    FixedCase {
        input: "emoji",
        chunk_bytes: 1024,
        orig21: false,
    },
    FixedCase {
        input: "mixed",
        chunk_bytes: 8,
        orig21: false,
    },
    FixedCase {
        input: "nvim",
        chunk_bytes: 16,
        orig21: false,
    },
    FixedCase {
        input: "bare",
        chunk_bytes: 16,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 192,
        orig21: false,
    },
    FixedCase {
        input: "plain",
        chunk_bytes: 384,
        orig21: false,
    },
    FixedCase {
        input: "changing-lines",
        chunk_bytes: 64,
        orig21: false,
    },
    FixedCase {
        input: "changing-lines",
        chunk_bytes: 4096,
        orig21: false,
    },
    FixedCase {
        input: "random-rgb",
        chunk_bytes: 4096,
        orig21: false,
    },
    FixedCase {
        input: "nvim-once",
        chunk_bytes: 4096,
        orig21: false,
    },
];

/// One variable-chunk ingestion case from the 24-case matrix.
#[derive(Clone, Copy, Debug)]
pub struct VariableCase {
    pub input: &'static str,
    pub max_chunk: usize,
    pub base_seed: u64,
}

pub const VARIABLE_CASES: &[VariableCase] = &[
    VariableCase {
        input: "nvim",
        max_chunk: 31,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "nvim",
        max_chunk: 8191,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "nvim",
        max_chunk: 15,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "nvim",
        max_chunk: 63,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "btop",
        max_chunk: 31,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "btop",
        max_chunk: 8191,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "btop",
        max_chunk: 15,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "btop",
        max_chunk: 63,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "mixed",
        max_chunk: 31,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "mixed",
        max_chunk: 8191,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "mixed",
        max_chunk: 15,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "mixed",
        max_chunk: 63,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "plain",
        max_chunk: 31,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "plain",
        max_chunk: 8191,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "plain",
        max_chunk: 15,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "plain",
        max_chunk: 63,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "cjk",
        max_chunk: 31,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "cjk",
        max_chunk: 8191,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "cjk",
        max_chunk: 15,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "cjk",
        max_chunk: 63,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "emoji",
        max_chunk: 31,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "emoji",
        max_chunk: 8191,
        base_seed: 56_789_123,
    },
    VariableCase {
        input: "emoji",
        max_chunk: 15,
        base_seed: 12_814_901,
    },
    VariableCase {
        input: "emoji",
        max_chunk: 63,
        base_seed: 12_814_901,
    },
];

/// Recorded application fixture metadata.
#[derive(Clone, Copy, Debug)]
pub struct AppRecording {
    pub id: &'static str,
    pub filename: &'static str,
    pub rows: u16,
    pub cols: u16,
    pub history: usize,
    pub sustained_target_bytes: usize,
}

pub const APP_RECORDINGS: &[AppRecording] = &[
    AppRecording {
        id: "nvim",
        filename: "nvim-edit.vt",
        rows: 24,
        cols: 80,
        history: 2_000,
        sustained_target_bytes: 2 * 1024 * 1024,
    },
    AppRecording {
        id: "cargo",
        filename: "cargo-error.vt",
        rows: 24,
        cols: 80,
        history: 2_000,
        sustained_target_bytes: 2 * 1024 * 1024,
    },
    AppRecording {
        id: "btop",
        filename: "btop-sample.vt",
        rows: 24,
        cols: 80,
        history: 2_000,
        sustained_target_bytes: 2 * 1024 * 1024,
    },
    AppRecording {
        id: "bash",
        filename: "bash-color.vt",
        rows: 24,
        cols: 80,
        history: 2_000,
        sustained_target_bytes: 2 * 1024 * 1024,
    },
    AppRecording {
        id: "bash-wide",
        filename: "bash-color-120x40.vt",
        rows: 40,
        cols: 120,
        history: 2_000,
        sustained_target_bytes: 2 * 1024 * 1024,
    },
    AppRecording {
        id: "git",
        filename: "git-log.vt",
        rows: 24,
        cols: 80,
        history: 2_000,
        sustained_target_bytes: 2 * 1024 * 1024,
    },
];

pub fn find_app_recording(id: &str) -> AppRecording {
    APP_RECORDINGS
        .iter()
        .copied()
        .find(|r| r.id == id)
        .unwrap_or_else(|| panic!("unknown app recording: {id}"))
}

/// Build the exact byte stream for a named feed workload.
pub fn build_feed_input(name: &str, corpus_dir: &Path) -> Vec<u8> {
    match name {
        "plain" => plain(TARGET_BYTES),
        "mixed" => ansi_mixed(TARGET_BYTES),
        "two" => ansi_two_styles(TARGET_BYTES),
        "bare" => ansi_bare_csi(TARGET_BYTES),
        "unique" => truecolor_unique(TARGET_BYTES),
        "sync" => frames(TARGET_BYTES, true),
        "raw" => frames(TARGET_BYTES, false),
        "latin" => latin1(TARGET_BYTES),
        "cyr" => cyrillic(TARGET_BYTES),
        "east" => east_asian(TARGET_BYTES),
        "em" => emoji_status(TARGET_BYTES),
        "cjk" => numbered_japanese(45_000),
        "emoji" => continuous_clusters(100_000),
        "nvim" => load_corpus_file(corpus_dir, "nvim-edit.vt").repeat(128),
        "btop" => load_corpus_file(corpus_dir, "btop-sample.vt").repeat(128),
        "nvim-once" => load_corpus_file(corpus_dir, "nvim-edit.vt"),
        "changing-lines" => changing_lines(60_000),
        "random-rgb" => random_rgb_frames(24),
        other => panic!("unknown feed workload: {other}"),
    }
}

/// Split `bytes` into deterministic variable-size chunks using the exact xorshift64(13,7,17)
/// schedule from `output-pipeline-variable.tsv`.
pub fn split_variable_chunks(bytes: &[u8], max_chunk: usize, mut seed: u64) -> Vec<&[u8]> {
    assert!(max_chunk > 0, "max_chunk must be positive");
    let mut rest = bytes;
    let mut chunks = Vec::with_capacity(bytes.len() / (max_chunk / 2 + 1) + 1);
    while !rest.is_empty() {
        let r = xorshift64(&mut seed);
        let len = (1 + (r as usize % max_chunk)).min(rest.len());
        let (part, next) = rest.split_at(len);
        chunks.push(part);
        rest = next;
    }
    chunks
}

// ── Rio upstream & standalone-ingestion generators ──────────────────────────

pub const PLAIN_LINE: &str =
    "the quick brown fox jumps over the lazy dog 0123456789 lorem ipsum dolor sit amet";

pub fn plain(total: usize) -> Vec<u8> {
    let line = format!("{PLAIN_LINE}\r\n");
    line.repeat(total / line.len() + 1).into_bytes()
}

pub fn ansi_mixed(total: usize) -> Vec<u8> {
    let mut line = String::new();
    for i in 0..10 {
        let _ = write!(
            line,
            "\x1b[38;5;{}m\x1b[48;5;{}mword{i}\x1b[0m ",
            (i * 37) % 256,
            (i * 53 + 8) % 256
        );
        let _ = write!(
            line,
            "\x1b[1;38;2;{};{};{}mbold\x1b[0m ",
            (i * 31) % 256,
            (i * 67) % 256,
            (i * 13) % 256
        );
        line.push_str(if i % 2 == 1 {
            "\x1b[3mital\x1b[0m "
        } else {
            "\x1b[4munder\x1b[0m "
        });
    }
    line.push_str("\r\n");
    line.repeat(total / line.len() + 1).into_bytes()
}

pub fn ansi_two_styles(total: usize) -> Vec<u8> {
    let mut line = String::new();
    for i in 0..30 {
        line.push_str(if i % 2 == 0 {
            "\x1b[31mword\x1b[0m "
        } else {
            "\x1b[44mword\x1b[0m "
        });
    }
    line.push_str("\r\n");
    line.repeat(total / line.len() + 1).into_bytes()
}

pub fn ansi_bare_csi(total: usize) -> Vec<u8> {
    let mut line = String::new();
    for _ in 0..30 {
        line.push_str("\x1b[mword ");
    }
    line.push_str("\r\n");
    line.repeat(total / line.len() + 1).into_bytes()
}

pub fn truecolor_unique(total: usize) -> Vec<u8> {
    let cols = usize::from(DEFAULT_COLS);
    let rows = usize::from(DEFAULT_ROWS);
    let mut out = String::with_capacity(total + 65_536);
    let mut frame = 0usize;
    while out.len() < total {
        for y in 0..rows {
            let _ = write!(out, "\x1b[{};1H", y + 1);
            for x in 0..cols {
                let v = (x * 7 + y * 13 + frame * 31) % 253;
                let w = (x * 11 + y * 3 + frame * 17) % 251;
                let _ = write!(out, "\x1b[38;2;{v};{v};{v}m\x1b[48;2;{w};{w};{w}m\u{2580}");
            }
        }
        frame += 1;
    }
    out.into_bytes()
}

pub fn frames(total: usize, synced: bool) -> Vec<u8> {
    let cols = usize::from(DEFAULT_COLS);
    let rows = usize::from(DEFAULT_ROWS);
    let mut out = String::with_capacity(total + 65_536);
    let mut frame = 0usize;
    while out.len() < total {
        if synced {
            out.push_str("\x1b[?2026h");
        }
        out.push_str("\x1b[H\x1b[2J");
        for y in 0..rows {
            let text =
                format!("frame {frame} line {y} the quick brown fox jumps over the lazy dog");
            let _ = write!(
                out,
                "\x1b[{};1H\x1b[38;5;{}m{:<width$}\x1b[0m",
                y + 1,
                (y * 7 + frame) % 256,
                text,
                width = cols - 1
            );
        }
        if synced {
            out.push_str("\x1b[?2026l");
        }
        frame += 1;
    }
    out.into_bytes()
}

fn text_lines(line: &str, total: usize) -> Vec<u8> {
    let line = format!("{line}\r\n");
    line.repeat(total / line.len() + 1).into_bytes()
}

pub const LATIN1_LINE: &str =
    "déjà vu à côté de l'hôtel, señor Núñez pagó ñandú über straße façade naïve";

pub fn latin1(total: usize) -> Vec<u8> {
    text_lines(LATIN1_LINE, total)
}

pub const CYRILLIC_LINE: &str =
    "Съешь же ещё этих мягких французских булок, да выпей чаю 0123456789";

pub fn cyrillic(total: usize) -> Vec<u8> {
    text_lines(CYRILLIC_LINE, total)
}

pub const EAST_ASIAN_LINE: &str =
    "日本語のテキストを端末に表示する。中文字符宽度为二。한국어 문장도 포함한다 0123";

pub fn east_asian(total: usize) -> Vec<u8> {
    text_lines(EAST_ASIAN_LINE, total)
}

pub const EMOJI_STATUS_LINE: &str = "status: \u{2705} ok \u{1F680} deploy \u{1F44D}\u{1F3FD} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} \u{1F1E7}\u{1F1F7} done \u{2764}\u{FE0F} \u{1F600}\u{1F601}\u{1F602}";

pub fn emoji_status(total: usize) -> Vec<u8> {
    text_lines(EMOJI_STATUS_LINE, total)
}

pub fn numbered_japanese(count: usize) -> Vec<u8> {
    let suffix = "日本語".repeat(10);
    let mut out = String::with_capacity(count * 99);
    for i in 0..count {
        let _ = write!(out, "{i:06} {suffix}\r\n");
    }
    out.into_bytes()
}

pub fn continuous_clusters(count: usize) -> Vec<u8> {
    let mut out = String::with_capacity(8 + count * 35);
    out.push_str("\x1b[?2027h");
    for _ in 0..count {
        out.push_str("🧑🏽‍🚀🇵🇱e\u{0301}❤️中");
    }
    out.into_bytes()
}

pub fn changing_lines(count: usize) -> Vec<u8> {
    let mut rng = 0x0000_00ec_9e37_79b9u64;
    let mut out = String::with_capacity(count * 84);
    for i in 0..count {
        let req = xorshift64(&mut rng);
        let tx = xorshift64(&mut rng) as u32;
        let path = xorshift64(&mut rng) % 2_097_152;
        let bytes = xorshift64(&mut rng) % 10_000;
        let ms = xorshift64(&mut rng) % 1_000;
        let _ = write!(
            out,
            "{i:09} [{req:016x}] tx={tx:08x} GET /artifact/{path:08} {bytes:05} bytes {ms}ms\r\n"
        );
    }
    out.into_bytes()
}

pub fn random_rgb_frames(frame_count: usize) -> Vec<u8> {
    let cols = usize::from(DEFAULT_COLS);
    let rows = usize::from(DEFAULT_ROWS);
    let mut rng = 0x0000_00ec_cafe_babeu64;
    let mut out = String::with_capacity(frame_count * rows * cols * 40);
    for _ in 0..frame_count {
        for y in 1..=rows {
            let _ = write!(out, "\x1b[{y};1H");
            for _ in 0..cols {
                let bits = xorshift64(&mut rng);
                let r1 = (bits & 0xff) as u8;
                let g1 = ((bits >> 8) & 0xff) as u8;
                let b1 = ((bits >> 16) & 0xff) as u8;
                let r2 = ((bits >> 24) & 0xff) as u8;
                let g2 = ((bits >> 32) & 0xff) as u8;
                let b2 = ((bits >> 40) & 0xff) as u8;
                let _ = write!(
                    out,
                    "\x1b[38;2;{r1};{g1};{b1}m\x1b[48;2;{r2};{g2};{b2}m\u{2580}"
                );
            }
        }
    }
    out.into_bytes()
}

// ── Single-character & small-write latency generators ───────────────────────

pub const LATENCY_CASES: &[&str] = &[
    "lat-ascii-1b",
    "lat-cjk-3b",
    "lat-emoji-cluster",
    "lat-styled-small",
    "lat-readline-edit",
];

pub struct LatencyWorkload {
    pub setup_bytes: Vec<u8>,
    pub writes: Vec<Vec<u8>>,
    pub requires_mode_2027: bool,
}

pub fn build_latency_workload(case: &str) -> LatencyWorkload {
    const WRITES: usize = 4_000;
    match case {
        "lat-ascii-1b" => {
            let mut writes = Vec::with_capacity(WRITES);
            let mut col = 0usize;
            for i in 0..WRITES {
                if col == 78 {
                    writes.push(b"\r".to_vec());
                    col = 79;
                } else if col == 79 {
                    writes.push(b"\n".to_vec());
                    col = 0;
                } else {
                    let ch = b'a' + (i % 26) as u8;
                    writes.push(vec![ch]);
                    col += 1;
                }
            }
            LatencyWorkload {
                setup_bytes: Vec::new(),
                writes,
                requires_mode_2027: false,
            }
        }
        "lat-cjk-3b" => {
            let mut writes = Vec::with_capacity(WRITES);
            let mut rng = 0x1357_9bdf_2468_ace0u64;
            let mut col = 0usize;
            for _ in 0..WRITES {
                if col >= 76 {
                    writes.push(b"\r\n".to_vec());
                    col = 0;
                } else {
                    let cp = 0x4e00 + (xorshift64(&mut rng) % 20_000) as u32;
                    let ch = char::from_u32(cp).unwrap();
                    let mut buf = [0u8; 4];
                    writes.push(ch.encode_utf8(&mut buf).as_bytes().to_vec());
                    col += 2;
                }
            }
            LatencyWorkload {
                setup_bytes: Vec::new(),
                writes,
                requires_mode_2027: false,
            }
        }
        "lat-emoji-cluster" => {
            const CLUSTERS: &[&str] = &["🚀", "😀", "🧑🏽‍🚀", "👩🏻‍💻", "🇵🇱", "❤️", "👍🏽", "👨‍👩‍👧"];
            let mut writes = Vec::with_capacity(WRITES);
            let mut col = 0usize;
            for i in 0..WRITES {
                if col >= 60 {
                    writes.push(b"\r\n".to_vec());
                    col = 0;
                } else {
                    writes.push(CLUSTERS[i % CLUSTERS.len()].as_bytes().to_vec());
                    col += 2;
                }
            }
            LatencyWorkload {
                setup_bytes: b"\x1b[?2027h".to_vec(),
                writes,
                requires_mode_2027: true,
            }
        }
        "lat-styled-small" => {
            let mut writes = Vec::with_capacity(WRITES);
            let mut col = 0usize;
            for i in 0..WRITES {
                if col >= 96 {
                    writes.push(b"\r\n".to_vec());
                    col = 0;
                } else {
                    let color = (i * 13 + 17) % 231 + 16;
                    let s = format!("\x1b[38;5;{color}mw{i:04}\x1b[0m ");
                    writes.push(s.into_bytes());
                    col += 6;
                }
            }
            LatencyWorkload {
                setup_bytes: Vec::new(),
                writes,
                requires_mode_2027: false,
            }
        }
        "lat-readline-edit" => {
            let mut writes = Vec::with_capacity(WRITES);
            for i in 0..WRITES {
                let s = format!("\r\x1b[32m$ \x1b[0mgit commit -m \"step {i:04}\"\x1b[K");
                writes.push(s.into_bytes());
            }
            LatencyWorkload {
                setup_bytes: Vec::new(),
                writes,
                requires_mode_2027: false,
            }
        }
        other => panic!("unknown latency case: {other}"),
    }
}

// ── Memory & repeated history rollover generators ───────────────────────────

pub const MEMORY_CASES: &[&str] = &["mem-styled-50k", "mem-ascii-50k"];
pub const ROLLOVER_HISTORY: usize = 50_000;
pub const ROLLOVER_ROUNDS: usize = 7; // 1 initial fill + 6 full rollovers = 350,000 lines
pub const ROLLOVER_LINES_PER_ROUND: usize = 50_000;
pub const ROLLOVER_BATCH_LINES: usize = 1_000;

/// Format one batch of `ROLLOVER_BATCH_LINES` rollover lines into an existing `String`
/// buffer so memory sampling measures only terminal storage.
pub fn write_rollover_batch(case: &str, start_line: usize, buf: &mut String) {
    buf.clear();
    let tail = "x".repeat(90);
    for offset in 0..ROLLOVER_BATCH_LINES {
        let r = start_line + offset;
        match case {
            "mem-styled-50k" => {
                let _ = write!(
                    buf,
                    "\x1b[38;2;{};{};{}m{r:07} {tail}\x1b[0m\r\n",
                    r % 255,
                    (r / 255) % 255,
                    (r / 65_536) % 255
                );
            }
            "mem-ascii-50k" => {
                let _ = write!(buf, "{r:07} {tail}\r\n");
            }
            other => panic!("unknown memory case: {other}"),
        }
    }
}

/// Plain text (no SGR) of rollover line `r`, for independent expected-output verification.
pub fn rollover_expected_line(r: usize) -> String {
    format!("{r:07} {}", "x".repeat(90))
}

// ── Distinct resize history generators ──────────────────────────────────────

#[derive(Clone, Copy, Debug)]
pub struct ResizeSpec {
    pub id: &'static str,
    pub rows: u16,
    pub start_cols: u16,
    pub narrow_cols: u16,
    pub history_limit: usize,
    pub line_count: usize,
    pub requires_mode_2027: bool,
    pub expect_full_roundtrip: bool,
}

pub const RESIZE_SPECS: &[ResizeSpec] = &[
    ResizeSpec {
        id: "resize-ascii-10k",
        rows: 40,
        start_cols: 120,
        narrow_cols: 72,
        history_limit: 50_000,
        line_count: 10_000,
        requires_mode_2027: false,
        expect_full_roundtrip: true,
    },
    ResizeSpec {
        id: "resize-styled-10k",
        rows: 40,
        start_cols: 120,
        narrow_cols: 72,
        history_limit: 50_000,
        line_count: 10_000,
        requires_mode_2027: false,
        expect_full_roundtrip: true,
    },
    ResizeSpec {
        id: "resize-cjk-10k",
        rows: 40,
        start_cols: 120,
        narrow_cols: 72,
        history_limit: 50_000,
        line_count: 10_000,
        requires_mode_2027: false,
        expect_full_roundtrip: true,
    },
    ResizeSpec {
        id: "resize-emoji-10k",
        rows: 40,
        start_cols: 120,
        narrow_cols: 72,
        history_limit: 50_000,
        line_count: 10_000,
        requires_mode_2027: true,
        expect_full_roundtrip: true,
    },
    ResizeSpec {
        id: "resize-styled-50k-full",
        rows: 40,
        start_cols: 120,
        narrow_cols: 70,
        history_limit: 50_000,
        line_count: 50_040,
        requires_mode_2027: false,
        expect_full_roundtrip: false, // saturated history evicts on narrow; verify tail suffix
    },
];

pub fn find_resize_spec(id: &str) -> ResizeSpec {
    RESIZE_SPECS
        .iter()
        .copied()
        .find(|s| s.id == id)
        .unwrap_or_else(|| panic!("unknown resize case: {id}"))
}

/// Returns `(vt_bytes, independent_expected_plain_lines)`.
pub fn build_resize_workload(spec: ResizeSpec) -> (Vec<u8>, Vec<String>) {
    let mut bytes = String::with_capacity(spec.line_count * 140);
    let mut expected = Vec::with_capacity(spec.line_count);
    if spec.requires_mode_2027 {
        bytes.push_str("\x1b[?2027h");
    }
    const EMOJI_UNITS: &[&str] = &[
        "👨‍👨‍👧‍👦",
        "👩🏿‍🦯",
        "🧑🏻‍💻",
        "👩🏽‍🚀",
        "👨🏽‍🍳",
        "🏳️‍🌈",
        "👩‍⚕️",
        "🧑🏽‍🔬",
        "🇵🇱",
        "😀",
        "❤️‍🔥",
        "🚀",
    ];
    for i in 0..spec.line_count {
        let mut r = 1u64 + i as u64;
        match spec.id {
            "resize-ascii-10k" => {
                let mut plain_line = format!("{i:05} ");
                for _ in 0..19 {
                    let v = xorshift64(&mut r);
                    let a = (b'a' + (v % 26) as u8) as char;
                    let b = (b'a' + ((v >> 8) % 26) as u8) as char;
                    let c = (b'0' + ((v >> 16) % 10) as u8) as char;
                    let d = (b'a' + ((v >> 24) % 26) as u8) as char;
                    let _ = write!(plain_line, "{a}{b}{c}{d} ");
                }
                plain_line.pop(); // trim trailing space -> 100 columns
                bytes.push_str(&plain_line);
                bytes.push_str("\r\n");
                expected.push(plain_line);
            }
            "resize-styled-10k" | "resize-styled-50k-full" => {
                // 6 + 13*6 + 12 = 96 columns so narrowing 120->72 or 120->70 wraps every line.
                let mut plain_line = format!("{i:05} ");
                let _ = write!(bytes, "\x1b[1;38;5;{}m{i:05}\x1b[0m ", (i % 215) + 16);
                for seg in 0..13 {
                    let v = xorshift64(&mut r);
                    let fg_r = (v & 0xff) as u8;
                    let fg_g = ((v >> 8) & 0xff) as u8;
                    let fg_b = ((v >> 16) & 0xff) as u8;
                    let bg = ((v >> 24) % 215) as u8 + 16;
                    let tok = format!(
                        "{}{}{}{}{}{}",
                        (b'a' + ((v >> 32) % 26) as u8) as char,
                        (b'a' + ((v >> 37) % 26) as u8) as char,
                        (b'0' + ((v >> 42) % 10) as u8) as char,
                        (b'a' + ((v >> 46) % 26) as u8) as char,
                        (b'a' + ((v >> 51) % 26) as u8) as char,
                        (b'a' + ((v >> 56) % 26) as u8) as char,
                    );
                    let attr = match seg % 3 {
                        0 => "1;",
                        1 => "3;",
                        _ => "4;",
                    };
                    let _ = write!(
                        bytes,
                        "\x1b[{attr}38;2;{fg_r};{fg_g};{fg_b};48;5;{bg}m{tok}\x1b[0m"
                    );
                    plain_line.push_str(&tok);
                    if seg + 1 < 13 {
                        bytes.push(' ');
                        plain_line.push(' ');
                    }
                }
                bytes.push_str("\r\n");
                expected.push(plain_line);
            }
            "resize-cjk-10k" => {
                // 5 + 1 + 14 * (2+2+3) = 104 columns; column 72 splits a wide Han glyph!
                let mut plain_line = format!("{i:05} ");
                for _ in 0..14 {
                    let v = xorshift64(&mut r);
                    let c1 = char::from_u32(0x4e00 + (v % 20_000) as u32).unwrap();
                    let c2 = char::from_u32(0x4e00 + ((v >> 32) % 20_000) as u32).unwrap();
                    let _ = write!(plain_line, "{c1}{c2}abc");
                }
                bytes.push_str(&plain_line);
                bytes.push_str("\r\n");
                expected.push(plain_line);
            }
            "resize-emoji-10k" => {
                // 5 + 1 + 15 * (2 + 4) = 96 columns; column 72 splits wide clusters!
                let mut plain_line = format!("{i:05} ");
                for _ in 0..15 {
                    let v = xorshift64(&mut r);
                    let em = EMOJI_UNITS[v as usize % EMOJI_UNITS.len()];
                    let tag = format!(
                        "{}{}",
                        (b'a' + ((v >> 16) % 26) as u8) as char,
                        (b'0' + ((v >> 24) % 10) as u8) as char
                    );
                    let _ = write!(plain_line, "{em}:{tag} ");
                }
                plain_line.pop(); // trim trailing space
                bytes.push_str(&plain_line);
                bytes.push_str("\r\n");
                expected.push(plain_line);
            }
            other => panic!("unknown resize workload: {other}"),
        }
    }
    (bytes.into_bytes(), expected)
}

// ── Viewport, damage & text extraction generators ───────────────────────────

pub const OBSERVE_CASES: &[&str] = &[
    "viewport-full",
    "damage-cursor-only",
    "damage-single-char",
    "damage-status-row",
    "damage-scroll-region",
    "damage-full-repaint",
    "extract-ascii-50k",
    "extract-styled-50k",
    "extract-unicode-10k",
];

/// Styled viewport line used by `viewport-full` and `damage-*` benchmarks.
/// Every row has 10 styled 12-column segments = 120 columns, deterministic fg/bg/attrs.
pub fn styled_viewport_line(y: usize) -> String {
    let mut s = format!("\x1b[{};1H", y + 1);
    for run in 0..10 {
        let fg = (y * 10 + run) % 256;
        let bg = (y * 7 + run * 13 + 16) % 231 + 16;
        let attr = match (y + run) % 4 {
            0 => "1;",
            1 => "3;",
            2 => "4;",
            _ => "",
        };
        let label = format!("w{y:02}r{run}");
        let _ = write!(s, "\x1b[0;{attr}38;5;{fg};48;5;{bg}m{label:<12}");
    }
    s.push_str("\x1b[0m");
    s
}

/// Build text-extraction workload `(vt_bytes, expected_lines, history_limit, requires_2027)`.
pub fn build_extract_workload(case: &str) -> (Vec<u8>, Vec<String>, usize, bool) {
    match case {
        "extract-ascii-50k" => {
            let mut out = String::with_capacity(50_000 * 100);
            let mut expected = Vec::with_capacity(50_000);
            let tail = "abcdefghij".repeat(9);
            for i in 0..50_000 {
                let line = format!("{i:06} {tail}");
                out.push_str(&line);
                out.push_str("\r\n");
                expected.push(line);
            }
            (out.into_bytes(), expected, 50_000, false)
        }
        "extract-styled-50k" => {
            let mut out = String::with_capacity(50_000 * 130);
            let mut expected = Vec::with_capacity(50_000);
            let tail = "x".repeat(90);
            for i in 0..50_000 {
                let line = format!("{i:07} {tail}");
                let _ = write!(
                    out,
                    "\x1b[38;2;{};{};{}m{line}\x1b[0m\r\n",
                    i % 255,
                    (i / 255) % 255,
                    (i / 65_536) % 255
                );
                expected.push(line);
            }
            (out.into_bytes(), expected, 50_000, false)
        }
        "extract-unicode-10k" => {
            let spec = find_resize_spec("resize-cjk-10k");
            let (bytes, expected) = build_resize_workload(spec);
            (bytes, expected, 50_000, false)
        }
        other => panic!("unknown extract workload: {other}"),
    }
}
