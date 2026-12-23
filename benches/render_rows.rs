//! Hosted row workloads. Run with --verify for untimed cell and damage checks.
use std::hint::black_box;
use std::time::{Duration, Instant};

use tui_lipan::host::{Damage, HostEvent, HostProfile, HostedApp, PixelSize, PresentOutcome, Wait};
use tui_lipan::prelude::*;
use tui_lipan::{ClockMode, TextSource};

const WIDTH: u16 = 160;
const HEIGHT: u16 = 50;
const FRAMES: usize = 512;
const WARMUP: usize = 32;

struct Rows {
    live: TextSource,
    all: bool,
    values: Vec<Span>,
}

impl Rows {
    fn new(case: &str, all: bool) -> Self {
        let w = usize::from(WIDTH);
        let letters = |letters: &str, len| {
            letters
                .chars()
                .map(|c| Span::new(c.to_string().repeat(len)))
                .collect::<Vec<_>>()
        };
        let values = match case {
            "unchanged" => letters("a", w),
            "ab" => letters("ab", w),
            "abc" => letters("abc", w),
            "counter" => (0..=FRAMES + WARMUP)
                .map(|i| Span::new(format!("{i:08}").repeat(w / 8)))
                .collect(),
            "sparse" => ["a", "b", "c"]
                .map(|s| {
                    let mut row = ".".repeat(w);
                    row.replace_range(w / 2..w / 2 + 1, s);
                    Span::new(row)
                })
                .into(),
            "style" => [Color::Red, Color::Green, Color::Blue]
                .map(|fg| Span::new("x".repeat(w)).fg(fg).bold())
                .into(),
            "mixed" => ["a界b", "c語d", "e東f"]
                .map(|s| Span::new(s.repeat(w / 4)))
                .into(),
            "mixed_static" => vec![Span::new("a界b".repeat(w / 4))],
            "mixed_sparse" => ["a界b", "a語b", "a東b"]
                .map(|mid| Span::new(format!("{}{mid}{}", "a界b".repeat(20), "a界b".repeat(19))))
                .into(),
            "mostly_ascii" => ["界", "語", "東"]
                .map(|mid| Span::new(format!("{}{mid}{}", "x".repeat(79), "y".repeat(79))))
                .into(),
            "wide" => ["界", "語", "東"]
                .map(|s| Span::new(s.repeat(w / 2)))
                .into(),
            "combining" => ["aé界", "cé語", "dé東"]
                .map(|s| Span::new(s.repeat(w / 4)))
                .into(),
            "emoji" => ["a👩‍💻b", "c👩‍💻d", "e👩‍💻f"]
                .map(|s| Span::new(s.repeat(w / 4)))
                .into(),
            "status" => ["🚀 café build 1", "🚀 café build 2", "🚀 café build 3"]
                .map(Span::new)
                .into(),
            "short_ab" => letters("ab", 64),
            "short_abc" => letters("abc", 64),
            "padded_ab" => letters("ab", w / 2),
            "padded_abc" => letters("abc", w / 2),
            _ => unreachable!(),
        };
        Self {
            live: TextSource::new([values[0].clone()]),
            all,
            values,
        }
    }
}

impl Component for Rows {
    type Properties = ();
    type State = usize;
    type Message = ();
    fn create_state(&self, _: &()) -> usize {
        0
    }
    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state = (ctx.state + 1) % self.values.len();
        self.live.set([self.values[ctx.state].clone()]);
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
                    TextSource::new([self.values[0].clone()])
                };
                Text::from_source(source).into()
            }))
            .into()
    }
}

fn present(app: &mut HostedApp<Rows>, check: Option<(&Rows, usize)>) {
    assert!(matches!(app.advance().unwrap(), Wait::Now));
    let Some(frame) = app.frame().unwrap() else {
        if let Some((rows, step)) = check {
            assert!(rows.values.len() == 1 && step > 0, "missing changed frame");
        }
        return;
    };
    if let Some((rows, step)) = check {
        let [surface] = frame.surfaces.as_slice() else {
            panic!("expected one surface")
        };
        assert_eq!(surface.cells.height(), HEIGHT);
        for y in 0..HEIGHT {
            let idx = if rows.all || y == HEIGHT / 2 {
                step % rows.values.len()
            } else {
                0
            };
            let text = &rows.values[idx].content;
            let mut cells = surface.cells.row(y);
            let actual: String = cells.clone().map(|c| c.symbol()).collect();
            assert_eq!(actual.trim_end(), text.as_ref());
            assert_eq!(cells.clone().map(|c| c.width()).sum::<u16>(), WIDTH);
            if rows.values[0].style != Style::default() {
                let color = [Color::Red, Color::Green, Color::Blue][idx];
                assert!(cells.all(|c| c.fg() == color && c.modifiers().bold));
            }
        }
        let count = match surface.damage {
            Damage::Full => usize::from(HEIGHT),
            Damage::Rows(changes) => changes.len(),
        };
        let expected = if step == 0 {
            usize::from(HEIGHT)
        } else if rows.values.len() == 1 {
            0
        } else if rows.all {
            usize::from(HEIGHT)
        } else {
            1
        };
        assert_eq!(count, expected);
    }
    let generation = black_box(&frame).generation;
    app.presented(generation, PresentOutcome::Presented);
}

fn measure(case: &str, all: bool, verify: bool) -> Duration {
    let mut profile = HostProfile::new(
        WIDTH,
        HEIGHT,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.clock = ClockMode::Controlled;
    let check = verify.then(|| Rows::new(case, all));
    let mut app = HostedApp::new(
        App::new().background(ScreenBackground::Transparent),
        Rows::new(case, all),
        (),
        profile,
        (),
    )
    .unwrap();
    present(&mut app, check.as_ref().map(|rows| (rows, 0)));
    let mut step = |i| {
        app.advance_clock(Duration::from_millis(16));
        app.dispatch(HostEvent::Key(KeyEvent::new(
            KeyCode::Char('x'),
            KeyMods::NONE,
        )));
        present(&mut app, check.as_ref().map(|rows| (rows, i)));
    };
    if verify {
        for i in 1..=12 {
            println!("frame\t{case}\t{}\t{i}", if all { "all" } else { "one" });
            step(i);
            println!("end");
        }
        return Duration::ZERO;
    }
    for i in 1..=WARMUP {
        step(i);
    }
    let start = Instant::now();
    for i in WARMUP + 1..=WARMUP + FRAMES {
        step(i);
    }
    start.elapsed()
}

fn main() {
    let verify = std::env::args().any(|a| matches!(a.as_str(), "--verify" | "--test"));
    let mut cases: Vec<_> = [
        "unchanged",
        "ab",
        "abc",
        "counter",
        "sparse",
        "style",
        "mixed",
        "mixed_static",
        "mixed_sparse",
        "mostly_ascii",
        "wide",
        "combining",
        "emoji",
        "status",
        "short_ab",
        "short_abc",
        "padded_ab",
        "padded_abc",
    ]
    .into_iter()
    .flat_map(|case| [(case, false), (case, true)])
    .collect();
    if let Ok(filter) = std::env::var("RENDER_ROWS_CASE") {
        cases.retain(|(case, _)| filter.split(',').any(|name| name == *case));
        assert!(!cases.is_empty(), "unknown RENDER_ROWS_CASE");
    }
    if !verify {
        println!("case\trows\trotation\tframes\ttotal_ns");
    }
    let rotations = if verify { 1 } else { 9 };
    for rotation in 0..rotations {
        for &(case, all) in &cases {
            let elapsed = measure(case, all, verify);
            if !verify {
                println!(
                    "{case}\t{}\t{rotation}\t{FRAMES}\t{}",
                    if all { "all" } else { "one" },
                    elapsed.as_nanos()
                );
            }
        }
        let offset = 5 % cases.len();
        cases.rotate_left(offset);
    }
}
