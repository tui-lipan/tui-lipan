//! The answer to input while other threads keep the app behind.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use super::HostedApp;
use crate::core::key::KeyEventKind;
use crate::host::{HostEvent, HostProfile, PixelSize, PresentOutcome, Wait};
use crate::prelude::*;

const CELL: PixelSize = PixelSize {
    width: 10,
    height: 20,
};

/// What a pane's output costs to take in.
const OUTPUT_COST: Duration = Duration::from_millis(1);

enum Sent {
    Output,
    Typed(char),
}

/// Shows what was typed, and counts the output it took in.
struct Flooded {
    link: Rc<RefCell<Option<mpsc::Receiver<CommandLink<Sent>>>>>,
    output: Rc<Cell<u64>>,
}

impl Component for Flooded {
    type Message = Sent;
    type Properties = ();
    type State = String;

    fn create_state(&self, _: &()) -> String {
        String::new()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        let (send, receive) = mpsc::channel();
        *self.link.borrow_mut() = Some(receive);
        Update::command_only(ctx.link().command(move |link| {
            let _ = send.send(link);
        }))
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if let KeyCode::Char(ch) = key.code {
            ctx.link().send(Sent::Typed(ch));
        }
        KeyUpdate::handled(Update::none())
    }

    fn update(&mut self, sent: Sent, ctx: &mut Context<Self>) -> Update {
        match sent {
            Sent::Output => {
                std::thread::sleep(OUTPUT_COST);
                self.output.set(self.output.get() + 1);
                Update::paint()
            }
            Sent::Typed(ch) => {
                ctx.state.push(ch);
                Update::full()
            }
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(format!("typed:{}", ctx.state)).into()
    }
}

/// An app flooded with output from another thread, and behind on it.
fn flooded() -> (HostedApp<Flooded>, Rc<Cell<u64>>) {
    let link = Rc::default();
    let output = Rc::new(Cell::new(0));
    let mut app = HostedApp::new(
        App::new(),
        Flooded {
            link: Rc::clone(&link),
            output: Rc::clone(&output),
        },
        (),
        HostProfile::new(20, 2, CELL),
        (),
    )
    .expect("app");
    assert_eq!(app.advance().expect("advance"), Wait::Now);
    present(&mut app);
    let receive = link.borrow_mut().take().expect("init ran");
    let sender = receive
        .recv_timeout(Duration::from_secs(5))
        .expect("the command ran");
    for _ in 0..500 {
        sender.send(Sent::Output);
    }
    // Past what it took up before it knew it was behind.
    while output.get() <= super::super::messages::QUEUED as u64 {
        app.advance().expect("advance");
        present(&mut app);
    }
    (app, output)
}

fn present(app: &mut HostedApp<Flooded>) -> Option<String> {
    let frame = app.frame().expect("frame")?;
    let generation = frame.generation;
    let text = frame.surfaces[0]
        .cells
        .rows()
        .flatten()
        .map(|cell| cell.symbol().to_owned())
        .collect();
    app.presented(generation, PresentOutcome::Presented);
    Some(text)
}

/// How much output the app takes in from when `events` are dispatched until a frame shows `typed`.
fn output_before_answer(
    app: &mut HostedApp<Flooded>,
    output: &Cell<u64>,
    events: impl IntoIterator<Item = HostEvent>,
    typed: &str,
) -> u64 {
    let before = output.get();
    for event in events {
        app.dispatch(event);
    }
    loop {
        assert_eq!(app.advance().expect("advance"), Wait::Now, "it is behind");
        if present(app).is_some_and(|text| text.contains(typed)) {
            return output.get() - before;
        }
    }
}

fn key(ch: char, kind: KeyEventKind) -> HostEvent {
    HostEvent::Key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE).with_kind(kind))
}

#[test]
fn a_key_is_answered_after_the_output_queued_before_it_and_none_after() {
    let (mut app, output) = flooded();
    let taken = output_before_answer(
        &mut app,
        &output,
        [key('a', KeyEventKind::Press)],
        "typed:a",
    );
    assert!(
        taken <= super::super::messages::QUEUED_BEHIND as u64,
        "{taken} were taken in first"
    );
}

#[test]
fn a_key_that_comes_up_with_the_next_down_delays_neither() {
    let (mut app, output) = flooded();
    let taken = output_before_answer(
        &mut app,
        &output,
        [
            key('a', KeyEventKind::Press),
            key('a', KeyEventKind::Release),
            key('b', KeyEventKind::Press),
        ],
        "typed:ab",
    );
    assert!(
        taken <= super::super::messages::QUEUED_BEHIND as u64,
        "{taken} were taken in first"
    );
}
