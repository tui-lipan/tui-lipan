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

// Each batch has a fixed record count. Random-looking printable bytes
// exercise compression when adjacent pages have little repeated content.
fn corpus(case: &str) -> Vec<u8> {
    use std::fmt::Write;
    let mut random = 0xf231_8947_u32;
    let mut chunk = String::new();
    for i in 0..128 {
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
            "dense" => {
                for j in 0..COLS {
                    write!(chunk, "\x1b[3{}mx", j % 7).unwrap();
                }
                write!(chunk, "\x1b[m")
            }
            "entropy" => {
                for _ in 0..84 {
                    random ^= random << 13;
                    random ^= random >> 17;
                    random ^= random << 5;
                    chunk.push(char::from(b'!' + (random % 94) as u8));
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
    let chunk = corpus(case);
    let batches = (history + usize::from(ROWS)).div_ceil(128);
    let initial = rss_kib();
    let mut feed = || {
        for _ in 0..batches {
            screen.process_bytes(black_box(&chunk));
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
    let input = chunk.len() * batches;
    let view = views.finish();
    println!(
        "{id} history={history} lines={lines} input={input} initial={initial} live={live} \
         settled={settled} awake={awake} read={read} fill={fill} roll={roll} steps={steps} \
         compress={compress} resume={resume} wake={wake} scroll={scroll} frames={frames} \
         export={export} replay={replay} saved={saved} restore={restore} resize={resize} \
         resized={resized} view={view:016x} output={output:016x} wire={wire:016x} \
         restored={restored_text:016x} reflow={resized_text:016x}"
    );
}

fn main() {
    let filter = env::args()
        .skip(1)
        .find(|arg| !arg.starts_with('-'))
        .unwrap_or_default();
    let full = env::args().any(|arg| arg == "--bench") && !env::args().any(|arg| arg == "--test");
    let child = env::args().any(|arg| arg == "--measure");
    for case in ["build", "short", "full", "unicode", "entropy", "dense"] {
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
                    if full {
                        cmd.arg("--bench");
                    }
                    assert!(cmd.status().unwrap().success(), "{id} failed");
                }
            }
        }
    }
}
