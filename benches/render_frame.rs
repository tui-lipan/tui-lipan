//! Exercise a complete hosted paint separately from capture and recording.
use std::hint::black_box;
use std::time::Duration;

use tui_lipan::host::{HostEvent, HostProfile, HostedApp, PixelSize, PresentOutcome, Wait};
use tui_lipan::prelude::*;
use tui_lipan::{CastRecording, ClockMode, TestBackend, TextSource};

const WIDTH: u16 = 160;
const HEIGHT: u16 = 50;

struct Screen {
    live: TextSource,
    all: bool,
    rows: [Span; 2],
}

impl Screen {
    fn new(all: bool) -> Self {
        let rows = ["a", "b"].map(|letter| Span::new(letter.repeat(usize::from(WIDTH))));
        Self {
            live: TextSource::new([rows[0].clone()]),
            all,
            rows,
        }
    }
}

impl Component for Screen {
    type Properties = ();
    type State = bool;
    type Message = ();
    fn create_state(&self, _: &()) -> bool {
        false
    }
    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state = !ctx.state;
        self.live.set([self.rows[usize::from(ctx.state)].clone()]);
        Update::paint()
    }
    fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        KeyUpdate::handled(self.update((), ctx))
    }
    fn view(&self, _: &Context<Self>) -> Element {
        VStack::new()
            .children((0..HEIGHT).map(|row| {
                let source = if self.all || row == HEIGHT / 2 {
                    self.live.clone()
                } else {
                    TextSource::new([self.rows[0].clone()])
                };
                Text::from_source(source).into()
            }))
            .into()
    }
}

fn present<C: Component>(app: &mut HostedApp<C>) {
    assert!(matches!(app.advance().unwrap(), Wait::Now));
    let frame = app.frame().unwrap().expect("frame due");
    let generation = black_box(&frame).generation;
    app.presented(generation, PresentOutcome::Presented);
}

fn hosted(all: bool, background: ScreenBackground) -> impl FnMut() {
    let mut profile = HostProfile::new(
        WIDTH,
        HEIGHT,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.clock = ClockMode::Controlled;
    let mut app = HostedApp::new(
        App::new().background(background),
        Screen::new(all),
        (),
        profile,
        (),
    )
    .unwrap();
    present(&mut app);
    move || {
        app.advance_clock(Duration::from_millis(16));
        app.dispatch(HostEvent::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyMods::NONE,
        )));
        present(&mut app);
    }
}

#[cfg(feature = "terminal")]
#[derive(Clone, Copy)]
enum Feed {
    Alternating,
    Log,
    Prompt,
}

#[cfg(feature = "terminal")]
fn tiled_terminals(active: usize, marker: &str, feed: Feed) -> impl FnMut() {
    use std::{cell::RefCell, rc::Rc};
    use tui_lipan::TerminalScreenHandle;

    let lines = ["parse", "paint"].map(|task| {
        format!("\x1b[32m{marker}\x1b[0m task \x1b[36mtests::hosted::{task}\x1b[0m finished in 23 ms\r\n")
    });
    const HISTORY: usize = 5_000;
    const ROWS: u16 = 32;
    const COLS: u16 = 120;
    let seed = lines
        .concat()
        .repeat((HISTORY + usize::from(ROWS)).div_ceil(lines.len()));
    let screens: [_; 4] = std::array::from_fn(|_| {
        let mut screen = TerminalScreen::new(ROWS, COLS, HISTORY);
        screen.process_bytes(seed.as_bytes());
        Rc::new(RefCell::new(screen))
    });
    let lines = match feed {
        Feed::Alternating => lines.to_vec(),
        Feed::Log => (0..257)
            .map(|i| {
                let path = "src/".repeat(i % 10);
                format!(
                    "\x1b[32m{marker}\x1b[0m [{i:04}] \x1b[36m{path}job_{i}.rs\x1b[0m finished in {} ms\r\n",
                    i * 23
                )
            })
            .collect(),
        Feed::Prompt => ["a", "b", "c"].map(|s| format!("\r$ {s}")).into(),
    };
    let handles = screens.clone().map(TerminalScreenHandle::new);
    let tiles = Mockup::new(move || {
        let pane = |i: usize| {
            Terminal::new()
                .screen(handles[i].clone())
                .cursor_blinking(false)
                .scrollbar(false)
        };
        let row = |i| {
            HStack::new()
                .height(Length::Flex(1))
                .child(pane(i))
                .child(pane(i + 1))
        };
        VStack::new().child(row(0)).child(row(2)).into()
    });
    let mut profile = HostProfile::new(
        COLS * 2,
        ROWS * 2,
        PixelSize {
            width: 9,
            height: 18,
        },
    );
    profile.clock = ClockMode::Controlled;
    let mut app = HostedApp::new(App::new(), tiles, (), profile, ()).unwrap();
    present(&mut app);
    let mut next = 0;
    move || {
        app.advance_clock(Duration::from_millis(32));
        for screen in &screens[..active] {
            screen.borrow_mut().process_bytes(lines[next].as_bytes());
        }
        next = (next + 1) % lines.len();
        present(&mut app);
    }
}

fn screen() -> TestBackend<Screen> {
    let mut app = TestBackend::new(Screen::new(false));
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: WIDTH,
        h: HEIGHT,
    });
    app.render();
    app
}

fn bench(c: &mut criterion::Criterion) {
    for (name, all, background) in [
        ("hosted/change_row", false, ScreenBackground::Transparent),
        ("hosted/change_all", true, ScreenBackground::Transparent),
        ("hosted/change_row_themed", false, ScreenBackground::Theme),
    ] {
        let mut step = hosted(all, background);
        c.bench_function(name, |b| b.iter(&mut step));
    }
    #[cfg(feature = "terminal")]
    for (name, active, marker, feed) in [
        ("hosted/terminal_ascii", 1, "ok", Feed::Alternating),
        ("hosted/terminal_one_busy", 1, "✓", Feed::Alternating),
        ("hosted/terminal_all_busy", 4, "✓", Feed::Alternating),
        ("hosted/terminal_one_log", 1, "✓", Feed::Log),
        ("hosted/terminal_all_log", 4, "✓", Feed::Log),
        ("hosted/terminal_prompt", 1, "", Feed::Prompt),
    ] {
        let mut step = tiled_terminals(active, marker, feed);
        c.bench_function(name, |b| b.iter(&mut step));
    }
    let mut app = screen();
    c.bench_function("capture/frame", |b| {
        b.iter(|| black_box(app.capture_frame()))
    });
    let mut reused = app.capture_frame();
    c.bench_function("capture/reuse", |b| {
        b.iter(|| app.capture_frame_into(black_box(&mut reused)))
    });
    let prev = app.capture_frame();
    app.dispatch(()).unwrap();
    let next = app.capture_frame();
    let changed = prev
        .cells
        .iter()
        .zip(&next.cells)
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(changed, usize::from(WIDTH));
    c.bench_function("capture/ansi_row", |b| {
        b.iter(|| next.to_ansi_diff(Some(black_box(&prev))))
    });
    c.bench_function("capture/record_pair", |b| {
        b.iter_batched_ref(
            || {
                let mut cast = CastRecording::new(WIDTH, HEIGHT);
                cast.push_frame(0.0, &prev);
                cast
            },
            |cast| {
                assert!(cast.push_frame(0.01, &next));
                assert!(cast.push_frame(0.02, &prev));
            },
            criterion::BatchSize::PerIteration,
        )
    });
    c.bench_function("capture/ansi_full", |b| {
        b.iter(|| black_box(&next).to_ansi())
    });
}

criterion::criterion_group!(benches, bench);
criterion::criterion_main!(benches);
