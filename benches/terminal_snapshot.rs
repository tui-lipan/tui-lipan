use std::cell::RefCell;
use std::hint::black_box;
use std::rc::Rc;
use tui_lipan::TerminalScreenHandle;
use tui_lipan::TestBackend;
use tui_lipan::prelude::*;

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use tui_lipan::TerminalEngineKind;
use tui_lipan::prelude::TerminalScreen;

const HISTORY: usize = 5_000;
const COLS: u16 = 253;
const ROWS: u16 = 64;

fn corpus(kind: &str, lines: usize) -> Vec<u8> {
    let line = match kind {
        "tails" => "short log record\r\n".to_owned(),
        "shell" => "東京 e\u{301} 🦀 log record\r\n".to_owned(),
        "alias_tail" => {
            let mut text = String::from("\x1b[31ma\x1b[38;5;1m");
            text.extend((1..COLS).map(|col| char::from(b'a' + (col % 26) as u8)));
            text.push_str("\r\n");
            text
        }
        "alternating" => {
            let mut text = String::new();
            for col in 0..COLS {
                if col % 2 == 0 {
                    text.push_str("\x1b[31m");
                } else {
                    text.push_str("\x1b[32m");
                }
                text.push(char::from(b'a' + (col % 26) as u8));
            }
            text.push_str("\r\n");
            text
        }
        _ => unreachable!(),
    };
    line.repeat(lines).into_bytes()
}

/// The engines to measure, each with a prefix for its benchmark IDs. The default engine keeps
/// unprefixed IDs, so saved baselines from before the Ghostty engine still compare.
fn engines() -> Vec<(TerminalEngineKind, &'static str)> {
    let mut engines = vec![(TerminalEngineKind::Alacritty, "")];
    #[cfg(feature = "terminal-ghostty")]
    engines.push((TerminalEngineKind::Ghostty, "ghostty/"));
    #[cfg(feature = "terminal-native")]
    engines.push((TerminalEngineKind::Native, "native/"));
    engines
}

fn populated(engine: TerminalEngineKind, kind: &str) -> TerminalScreen {
    let mut screen = TerminalScreen::with_engine(engine, ROWS, COLS, HISTORY);
    screen.process_bytes(&corpus(kind, HISTORY + usize::from(ROWS) + 1));
    screen
}

fn ingest(c: &mut Criterion) {
    let mut group = c.benchmark_group("terminal_ingest_lines");
    for kind in ["tails", "shell", "alternating"] {
        let bytes = corpus(kind, HISTORY);
        group.throughput(Throughput::Bytes(bytes.len() as u64));
        for (engine, prefix) in engines() {
            group.bench_function(
                BenchmarkId::from_parameter(format!("{prefix}{kind}")),
                |b| {
                    b.iter_batched_ref(
                        || TerminalScreen::with_engine(engine, ROWS, COLS, HISTORY),
                        |screen| screen.process_bytes(black_box(&bytes)),
                        BatchSize::PerIteration,
                    );
                },
            );
        }
    }
    group.finish();
}

fn ingest_programs(c: &mut Criterion) {
    let mut group = c.benchmark_group("terminal_ingest_program");
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/terminal-corpus");
    for name in [
        "git-log",
        "cargo-error",
        "nvim-edit",
        "btop-sample",
        "less-page",
        "man-demo",
        "python-repl",
        "long-lines",
        "unicode-text",
    ] {
        let bytes = std::fs::read(fixtures.join(format!("{name}.vt"))).expect("terminal recording");
        group.throughput(Throughput::Bytes(bytes.len() as u64));
        for (engine, prefix) in engines() {
            group.bench_function(format!("{prefix}{name}"), |b| {
                b.iter_batched_ref(
                    || TerminalScreen::with_engine(engine, 24, 80, 10_000),
                    |screen| screen.process_bytes(black_box(&bytes)),
                    BatchSize::PerIteration,
                );
            });
        }
    }
    group.finish();
}

fn snapshots(c: &mut Criterion) {
    let mut group = c.benchmark_group("terminal_snapshot");
    for (engine, prefix) in engines() {
        for kind in ["tails", "shell", "alias_tail", "alternating"] {
            group.bench_function(
                BenchmarkId::from_parameter(format!("{prefix}{kind}")),
                |b| {
                    b.iter_batched_ref(
                        || populated(engine, kind),
                        |screen| black_box(screen.render_snapshot()),
                        BatchSize::PerIteration,
                    );
                },
            );
        }
    }
    group.finish();
}

fn resize_cycles(c: &mut Criterion) {
    let mut group = c.benchmark_group("terminal_resize");
    for (engine, prefix) in engines() {
        for alternate in [false, true] {
            let buffer = format!(
                "{prefix}{}",
                if alternate { "alternate" } else { "primary" }
            );
            for kind in ["unchanged", "width", "height"] {
                group.bench_function(BenchmarkId::new(&buffer, kind), |b| {
                    let mut screen = populated(engine, "shell");
                    if alternate {
                        screen.process_bytes(b"\x1b[?1049h");
                        screen.process_bytes(&corpus("shell", usize::from(ROWS)));
                    }
                    black_box(screen.render_snapshot());
                    let mut step = 0;
                    b.iter(|| {
                        step ^= 1;
                        let rows = ROWS + if kind == "height" { step } else { 0 };
                        let cols = COLS + if kind == "width" { step } else { 0 };
                        screen.resize(black_box(rows), black_box(cols));
                        black_box(screen.render_snapshot())
                    });
                });
            }
        }
    }
    group.finish();
}

/// Dragging a divider with a shell prompt open: the prompt is erased and tracked on every
/// height change, while deep scrollback must stay compact.
fn prompt_height_resize(c: &mut Criterion) {
    const LINES: usize = 50_000;
    const COLS: u16 = 120;
    const ROWS: u16 = 40;
    let mut group = c.benchmark_group("terminal_resize_prompt");
    let mut bytes = Vec::new();
    for i in 0..LINES + usize::from(ROWS) {
        bytes.extend_from_slice(
            format!("\x1b[32mok\x1b[0m {i:06} \x1b[36mtests::hosted::pane_updates\x1b[0m\r\n")
                .as_bytes(),
        );
    }
    for (engine, prefix) in engines() {
        group.bench_function(format!("{prefix}height/50k"), |b| {
            let mut screen = TerminalScreen::with_engine(engine, ROWS, COLS, LINES);
            screen.process_bytes(&bytes);
            screen.process_bytes(b"\x1b]133;A\x07$ \x1b]133;B\x07cargo test");
            black_box(screen.render_snapshot());
            let mut step = 0;
            b.iter(|| {
                step ^= 1;
                screen.resize(black_box(ROWS - 8 * step), COLS);
                // The shell's SIGWINCH redraw, without a new OSC 133;A.
                screen.process_bytes(b"\r$ cargo test");
                black_box(screen.render_snapshot())
            });
        });
    }
    group.finish();
}

struct LivePane(Rc<RefCell<TerminalScreen>>);

impl Component for LivePane {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}
    fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _ctx: &Context<Self>) -> Element {
        Terminal::new()
            .screen(TerminalScreenHandle::new(Rc::clone(&self.0)))
            .into()
    }
}

fn live_ascii_paint(c: &mut Criterion) {
    let mut group = c.benchmark_group("terminal_live_ascii");
    for (engine, prefix) in engines() {
        for (cols, rows) in [(120, 40), (253, 64)] {
            for streaming in [false, true] {
                let screen = Rc::new(RefCell::new(TerminalScreen::with_engine(
                    engine, rows, cols, 0,
                )));
                let line = format!("{}\r\n", "x".repeat(usize::from(cols - 1)));
                screen
                    .borrow_mut()
                    .process_bytes(line.repeat(usize::from(rows)).as_bytes());
                let mut backend = TestBackend::new(LivePane(Rc::clone(&screen)));
                backend.set_viewport(Rect {
                    x: 0,
                    y: 0,
                    w: cols,
                    h: rows,
                });
                backend.render();
                let workload = if streaming { "stream" } else { "repaint" };
                group.bench_function(format!("{prefix}{workload}/{cols}x{rows}"), |b| {
                    b.iter(|| {
                        if streaming {
                            screen
                                .borrow_mut()
                                .process_bytes(black_box(line.as_bytes()));
                            backend.refresh_live_terminals();
                        }
                        black_box(backend.capture_frame());
                    });
                });
            }
        }
    }
    group.finish();
}

criterion_group!(
    benches,
    ingest,
    ingest_programs,
    snapshots,
    resize_cycles,
    prompt_height_resize,
    live_ascii_paint
);
criterion_main!(benches);
