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

fn present(app: &mut HostedApp<Screen>) {
    assert!(matches!(app.advance().unwrap(), Wait::Now));
    let frame = app.frame().unwrap().expect("frame due");
    let generation = black_box(&frame).generation;
    app.presented(generation, PresentOutcome::Presented);
}

fn hosted(all: bool) -> impl FnMut() {
    let mut profile = HostProfile::new(
        WIDTH,
        HEIGHT,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.clock = ClockMode::Controlled;
    let mut app = HostedApp::new(App::new(), Screen::new(all), (), profile, ()).unwrap();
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
    for (name, all) in [("hosted/change_row", false), ("hosted/change_all", true)] {
        let mut step = hosted(all);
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
