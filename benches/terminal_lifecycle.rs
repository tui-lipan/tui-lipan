//! End-to-end terminal measurements. See docs/perf.md for workload and output units.
use std::env;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::hint::black_box;
use std::process::Command;
use std::time::Instant;

use tui_lipan::{TerminalEngineKind, TerminalScreen};

const ENGINES: &[(TerminalEngineKind, &str)] = &[
    #[cfg(feature = "terminal")]
    (TerminalEngineKind::Alacritty, "alacritty"),
    #[cfg(any(feature = "terminal-rust", not(feature = "terminal")))]
    (TerminalEngineKind::Native, "native"),
    #[cfg(feature = "terminal-ghostty")]
    (TerminalEngineKind::Ghostty, "ghostty"),
];
const ROWS: u16 = 32;
const COLS: u16 = 120;

const BATCH_ROWS: usize = 128;

fn next_random(state: &mut u32) -> u32 {
    *state ^= *state << 13;
    *state ^= *state >> 17;
    *state ^= *state << 5;
    *state
}

fn corpus(case: &str, random: &mut u32) -> Vec<u8> {
    use std::fmt::Write;
    let mut chunk = String::new();
    for i in 0..BATCH_ROWS {
        match case {
            "short" => write!(chunk, "error {i}: foo.rs:24"),
            "build" => write!(
                chunk,
                "\x1b[32m✓\x1b[0m task {i:03} \x1b[36mtests::hosted::pane_updates\x1b[0m \
                running with capture at ./build/output \x1b[2m({i} ms)\x1b[0m"
            ),
            "unicode" => write!(
                chunk,
                "\x1b[31m👩‍💻混合\x1b[m \x1b]8;;https://example.test/{i}\x07file\x1b]8;;\x07 {}",
                "e\u{301}".repeat(8)
            ),
            "full" => write!(chunk, "{i:05} {}", "x".repeat(114)),
            "dense" | "dense-counter" => {
                // A changing prefix prevents byte-identical line reuse.
                let start = if case == "dense-counter" {
                    write!(chunk, "{i:04}").unwrap();
                    4
                } else {
                    0
                };
                for j in start..COLS {
                    write!(chunk, "\x1b[3{}mx", j % 7).unwrap();
                }
                write!(chunk, "\x1b[m")
            }
            "entropy" => {
                for _ in 0..84 {
                    chunk.push(char::from(b'!' + (next_random(random) % 94) as u8));
                }
                Ok(())
            }
            // Both are 112 columns wide. Only the repeated case can reuse
            // the same history record for a large fraction of its rows.
            "wide" => write!(chunk, "{i:04}{}", "漢字画像認識".repeat(9)),
            "wide-distinct" => {
                for _ in 0..56 {
                    let cp = 0x4e00 + next_random(random) % 0x5000;
                    chunk.push(char::from_u32(cp).unwrap());
                }
                Ok(())
            }
            "cyrillic" => {
                for _ in 0..112 {
                    let cp = 0x430 + next_random(random) % 32;
                    chunk.push(char::from_u32(cp).unwrap());
                }
                Ok(())
            }
            "simple-emoji" => {
                let units = [
                    '😀', '😐', '🦀', '🐘', '🐱', '🐶', '🐟', '🐦', '🍎', '🍄', '🌐', '🌍', '🚀',
                    '💻', '🍉',
                ];
                for _ in 0..56 {
                    chunk.push(units[next_random(random) as usize % units.len()]);
                }
                Ok(())
            }
            "accents" | "clustered-latin" => {
                let letters = ['a', 'ü', 'š', 'ł', 'ê', 'ß', 'é', 'ź'];
                for _ in 0..112 {
                    chunk.push(letters[next_random(random) as usize % letters.len()]);
                }
                Ok(())
            }
            "emoji" => {
                let units = [
                    "👨‍👨‍👧‍👦",
                    "👩🏿‍🦯",
                    "🧑🏻‍💻",
                    "👩🏽‍🚀",
                    "👨🏽‍🍳",
                    "🏳️‍🌈",
                    "👩‍⚕️",
                    "🧑🏽‍🔬",
                    "🇲🇽",
                    "👨🏻‍🚒",
                    "😀",
                    "❤️‍🔥",
                ];
                write!(chunk, "job {i:05}").unwrap();
                for _ in 0..10 {
                    chunk.push(' ');
                    chunk.push_str(units[next_random(random) as usize % units.len()]);
                }
                Ok(())
            }
            "clusters" => {
                let units = ["e\u{301}", "a\u{308}", "👩🏽‍💻", "🧑‍🚀", "🇵🇱", "文", "✓", "→"];
                for _ in 0..26 {
                    chunk.push_str(units[next_random(random) as usize % units.len()]);
                }
                Ok(())
            }
            _ => unreachable!(),
        }
        .unwrap();
        chunk.push_str("\r\n");
    }
    chunk.into_bytes()
}

// Process accounting includes Rust and native engine allocations alike.
fn rss_kib() -> String {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|status| {
            let line = status.lines().find(|line| line.starts_with("VmRSS:"))?;
            Some(line.split_whitespace().nth(1)?.to_owned())
        })
        .unwrap_or_else(|| "-".into())
}

fn digest(value: impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    value.hash(&mut hash);
    hash.finish()
}

fn timed<T>(operation: impl FnOnce() -> T) -> (u128, T) {
    let start = Instant::now();
    let result = operation();
    (start.elapsed().as_micros(), result)
}

fn measure(id: &str, engine: TerminalEngineKind, case: &str, idle: bool, history: usize) {
    let mut screen = TerminalScreen::with_engine(engine, ROWS, COLS, history);
    if matches!(
        case,
        "emoji" | "simple-emoji" | "clustered-latin" | "cyrillic"
    ) {
        screen.process_bytes(b"\x1b[?2027h");
    }
    let batches = (history + usize::from(ROWS)).div_ceil(BATCH_ROWS);
    // Keep generation outside both timers. Advance the seed between batches
    // of independent rows, preserving the original repeated fixtures.
    let distinct = matches!(
        case,
        "wide-distinct"
            | "accents"
            | "clusters"
            | "emoji"
            | "cyrillic"
            | "clustered-latin"
            | "simple-emoji"
    );
    let mut random = 0xf231_8947;
    let chunks: Vec<_> = (0..if distinct { batches } else { 1 })
        .map(|_| corpus(case, &mut random))
        .collect();
    let input: usize = chunks.iter().cycle().take(batches).map(Vec::len).sum();
    let read_size = env::args()
        .find_map(|arg| arg.strip_prefix("--chunk=").map(str::to_owned))
        .map(|n| {
            n.parse::<std::num::NonZeroUsize>()
                .expect("positive chunk size")
                .get()
        });
    let initial = rss_kib();
    let mut feed = || {
        for chunk in chunks.iter().cycle().take(batches) {
            for bytes in chunk.chunks(read_size.unwrap_or(chunk.len())) {
                screen.process_bytes(black_box(bytes));
            }
        }
    };
    let (fill, _) = timed(&mut feed);
    let (roll, _) = timed(feed);
    let lines = screen.total_scrollback_rows();
    let live = rss_kib();
    let mut steps = 0;
    let (compress, _) = timed(|| {
        if idle {
            loop {
                steps += 1;
                if !screen.compress_idle() {
                    break;
                }
            }
        }
    });
    let settled = rss_kib();
    let (resume, _) = timed(|| {
        screen.process_bytes(b"ready");
        black_box(screen.render_snapshot());
    });
    let (wake, first) = timed(|| {
        screen.set_scrollback(lines);
        screen.render_snapshot()
    });
    let mut views = DefaultHasher::new();
    first.text.hash(&mut views);
    let (scroll, _) = timed(|| {
        for i in 1..=250 {
            screen.set_scrollback(lines.saturating_sub(i * 3));
            screen.render_snapshot().text.hash(&mut views);
        }
    });
    let awake = rss_kib();
    screen.set_scrollback(0);
    let (frames, _) = timed(|| {
        for i in 0..250 {
            screen.process_bytes(if i % 2 == 0 { b"\r>" } else { b"\r-" });
            black_box(screen.render_snapshot());
        }
    });
    let (export, text) = timed(|| screen.export_text(0, screen.total_text_lines()));
    let output = digest(&text);
    drop(text);
    let read = rss_kib();
    let (replay, bytes) = timed(|| screen.export_replay_bytes());
    let saved = bytes.len();
    let wire = digest(&bytes);
    let (restore, restored) = timed(|| {
        let mut dest = TerminalScreen::with_engine(engine, ROWS, COLS, history);
        dest.process_bytes(&bytes);
        dest
    });
    let restored_text = digest(restored.export_text(0, restored.total_text_lines()));
    drop(restored);
    drop(bytes);
    let (resize, _) = timed(|| {
        screen.resize(ROWS, 90);
        screen.resize(ROWS, COLS);
    });
    let resized = screen.total_scrollback_rows();
    let resized_text = digest(screen.export_text(0, screen.total_text_lines()));
    let view = views.finish();
    println!(
        "{id} chunk={} history={history} lines={lines} input={input} initial={initial} live={live} \
         settled={settled} awake={awake} read={read} fill={fill} roll={roll} steps={steps} \
         compress={compress} resume={resume} wake={wake} scroll={scroll} frames={frames} \
         export={export} replay={replay} saved={saved} restore={restore} resize={resize} \
         resized={resized} view={view:016x} output={output:016x} wire={wire:016x} \
         restored={restored_text:016x} reflow={resized_text:016x}",
        read_size.map_or_else(|| "batch".to_string(), |n| n.to_string())
    );
}

fn main() {
    let filter = env::args()
        .skip(1)
        .find(|arg| !arg.starts_with('-'))
        .unwrap_or_default();
    let full = env::args().any(|arg| arg == "--bench") && !env::args().any(|arg| arg == "--test");
    let child = env::args().any(|arg| arg == "--measure");
    for case in [
        "build",
        "short",
        "full",
        "unicode",
        "entropy",
        "dense",
        "dense-counter",
        "wide",
        "wide-distinct",
        "accents",
        "clusters",
        "emoji",
        "cyrillic",
        "clustered-latin",
        "simple-emoji",
    ] {
        for &(engine, name) in ENGINES {
            for mode in ["active", "idle"] {
                let id = format!("{name}/{case}/{mode}");
                if !id.contains(&filter) {
                    continue;
                }
                if child {
                    measure(
                        &id,
                        engine,
                        case,
                        mode == "idle",
                        if full { 50_000 } else { 1_000 },
                    );
                } else {
                    // A fresh process prevents arena reuse across engines and cases.
                    let mut cmd = Command::new(env::current_exe().unwrap());
                    cmd.args(["--measure", &id]);
                    if let Some(size) = env::args().find(|arg| arg.starts_with("--chunk=")) {
                        cmd.arg(size);
                    }
                    if full {
                        cmd.arg("--bench");
                    }
                    assert!(cmd.status().unwrap().success(), "{id} failed");
                }
            }
        }
    }
}
