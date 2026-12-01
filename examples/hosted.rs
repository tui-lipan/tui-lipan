//! A host without a window: it runs its own event loop, keeps what it shows up to date from each
//! frame's damage, and prints it.
//!
//! A window does the same with its toolkit's events, and draws cells instead of printing them.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use tui_lipan::host::{
    Damage, HostEvent, HostKey, HostKeyCode, HostModifiers, HostProfile, HostServices, HostedApp,
    KeyEventKind, PixelSize, PresentOutcome, PresentationFrame, ServiceResult, Wait,
};
use tui_lipan::prelude::*;

struct Greeter;

enum Msg {
    Typed(InputEvent),
    Greet,
    Greeted(String),
}

#[derive(Default)]
struct State {
    name: String,
    greeting: String,
}

impl Component for Greeter {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _props: &()) -> State {
        State::default()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Typed(event) => ctx.state.name = event.value.to_string(),
            Msg::Greet => {
                ctx.set_title(format!("Greeting {}", ctx.state.name));
                let name = ctx.state.name.clone();
                // The answer comes from another thread, so the host has to be woken for it.
                return Update::render_with_command(ctx.link().command(move |link| {
                    std::thread::sleep(Duration::from_millis(50));
                    link.send(Msg::Greeted(format!("Hello, {name}!")));
                }));
            }
            Msg::Greeted(greeting) => ctx.state.greeting = greeting,
        }
        Update::full()
    }

    fn on_close_requested(&mut self, ctx: &mut Context<Self>) -> Update {
        println!("the app closes");
        ctx.quit();
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Frame::new()
            .title("hosted")
            .child(
                VStack::new()
                    .child(
                        Input::new(ctx.state.name.clone())
                            .placeholder("Your name")
                            .on_change(ctx.link().callback(Msg::Typed))
                            .on_submit(ctx.link().callback(|_| Msg::Greet)),
                    )
                    .child(Text::new(ctx.state.greeting.clone())),
            )
            .into()
    }
}

/// What this host does besides showing frames.
struct Services;

impl HostServices for Services {
    fn set_title(&mut self, title: &str) -> ServiceResult {
        println!("title: {title}");
        Ok(())
    }
}

/// What the host's loop waits for.
enum Occurrence {
    Event(HostEvent),
    /// The app has something to do.
    Wake,
}

/// The cells on screen, which only what is damaged is drawn over.
struct Screen(Vec<Vec<String>>);

impl Screen {
    fn new(columns: u16, rows: u16) -> Self {
        Self(vec![vec![" ".into(); columns.into()]; rows.into()])
    }

    fn present(&mut self, frame: &PresentationFrame<'_>) -> PresentOutcome {
        for surface in &frame.surfaces {
            let cells = &surface.cells;
            match surface.damage {
                Damage::Full => {
                    for row in 0..cells.height() {
                        self.draw(cells.row(row), row, 0..cells.width());
                    }
                }
                Damage::Rows(rows) => {
                    for damage in rows {
                        self.draw(cells.row(damage.row), damage.row, damage.columns.clone());
                    }
                }
            }
        }
        println!("frame {}", frame.generation);
        for row in &self.0 {
            println!("  {}", row.concat());
        }
        PresentOutcome::Presented
    }

    fn draw<'a>(
        &mut self,
        cells: impl Iterator<Item = tui_lipan::host::CellRef<'a>>,
        row: u16,
        columns: std::ops::Range<u16>,
    ) {
        let shown = &mut self.0[usize::from(row)][usize::from(columns.start)..];
        let damaged = cells
            .skip(columns.start.into())
            .take(columns.len())
            .zip(shown);
        for (cell, shown) in damaged {
            // The rest of a wide glyph is under its first cell.
            *shown = if cell.is_continuation() {
                String::new()
            } else {
                cell.symbol().to_owned()
            };
        }
    }
}

fn main() -> tui_lipan::Result<()> {
    let (columns, rows) = (40, 4);
    let cell = PixelSize {
        width: 10,
        height: 20,
    };
    let profile = HostProfile::new(columns, rows, cell);
    let mut app = HostedApp::new(
        App::new().focus_policy(FocusPolicy::Auto),
        Greeter,
        (),
        profile,
        Services,
    )?;

    let (send, occurrences) = mpsc::channel();
    let wake = send.clone();
    app.set_waker(Arc::new(move || {
        let _ = wake.send(Occurrence::Wake);
    }));
    std::thread::spawn(move || someone_types(&send));

    let mut screen = Screen::new(columns, rows);
    loop {
        let occurrence = match app.advance()? {
            Wait::Exit => return Ok(()),
            Wait::Now => {
                if let Some(frame) = app.frame()? {
                    let generation = frame.generation;
                    let outcome = screen.present(&frame);
                    app.presented(generation, outcome);
                }
                continue;
            }
            Wait::Until(due) => occurrences
                .recv_timeout(due.saturating_duration_since(Instant::now()))
                .ok(),
            Wait::Idle => occurrences.recv().ok(),
        };
        if let Some(Occurrence::Event(event)) = occurrence {
            app.dispatch(event);
        }
    }
}

fn someone_types(host: &mpsc::Sender<Occurrence>) {
    let keys = [
        KeyCode::Char('A'),
        KeyCode::Char('d'),
        KeyCode::Char('a'),
        KeyCode::Enter,
    ];
    for key in keys {
        std::thread::sleep(Duration::from_millis(100));
        let key = HostKey::new(
            HostKeyCode::Key(key),
            KeyEventKind::Press,
            HostModifiers::NONE,
        );
        let _ = host.send(Occurrence::Event(HostEvent::Key(key)));
    }
    std::thread::sleep(Duration::from_millis(300));
    let _ = host.send(Occurrence::Event(HostEvent::CloseRequested));
}
