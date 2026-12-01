//! Input that only a host has: text that is no key's.

use std::cell::RefCell;
use std::rc::Rc;

use super::HostedApp;
use crate::clipboard::PasteOrigin;
use crate::host::{
    HostEvent, HostKey, HostKeyCode, HostModifiers, HostProfile, KeyEventKind, PixelSize,
    PresentOutcome, Wait,
};
use crate::prelude::*;
use crate::widgets::{TextAreaPasteEvent, TextAreaVimMode};

const CELL: PixelSize = PixelSize {
    width: 10,
    height: 20,
};

type View = Rc<dyn Fn(&Context<Shown>, &Log) -> Element>;
type Log = Rc<RefCell<Vec<String>>>;

/// Shows what a test says, and writes down what reaches it.
struct Shown {
    view: View,
    log: Log,
}

impl Component for Shown {
    type Message = String;
    type Properties = ();
    type State = String;

    fn create_state(&self, _: &()) -> String {
        String::new()
    }

    fn update(&mut self, value: String, ctx: &mut Context<Self>) -> Update {
        ctx.state = value;
        Update::full()
    }

    fn on_key(&mut self, key: KeyEvent, _: &mut Context<Self>) -> KeyUpdate {
        self.log.borrow_mut().push(format!("key {:?}", key.code));
        KeyUpdate::handled(Update::none())
    }

    fn on_paste(&mut self, text: &str, _: PasteOrigin, _: &mut Context<Self>) -> KeyUpdate {
        self.log.borrow_mut().push(format!("paste {text}"));
        KeyUpdate::handled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        (self.view)(ctx, &self.log)
    }
}

fn host(view: impl Fn(&Context<Shown>, &Log) -> Element + 'static) -> (HostedApp<Shown>, Log) {
    let log = Log::default();
    let mut app = HostedApp::new(
        App::new().focus_policy(crate::FocusPolicy::Auto),
        Shown {
            view: Rc::new(view),
            log: log.clone(),
        },
        (),
        HostProfile::new(20, 4, CELL),
        (),
    )
    .expect("app");
    settle(&mut app);
    (app, log)
}

fn settle(app: &mut HostedApp<Shown>) -> String {
    let mut text = String::new();
    for _ in 0..20 {
        if app.advance().expect("advance") != Wait::Now {
            return text;
        }
        if let Some(frame) = app.frame().expect("frame") {
            let generation = frame.generation;
            let cells = frame.surfaces[0].cells.rows().flatten();
            text = cells.map(|cell| cell.symbol().to_owned()).collect();
            app.presented(generation, PresentOutcome::Presented);
        }
    }
    panic!("the app never settled");
}

fn key(ch: char) -> HostEvent {
    HostEvent::Key(HostKey::new(
        HostKeyCode::Key(KeyCode::Char(ch)),
        KeyEventKind::Press,
        HostModifiers::NONE,
    ))
}

fn text(text: &str) -> HostEvent {
    HostEvent::Text(text.into())
}

fn log_to<T: 'static>(log: &Log, what: impl Fn(T) -> String + 'static) -> Callback<T> {
    let log = log.clone();
    Callback::new(move |event| log.borrow_mut().push(what(event)))
}

#[test]
fn entered_text_is_typed_between_the_keys_around_it_and_fires_no_shortcut() {
    let (mut app, log) = host(|ctx, log| {
        let seen = log.clone();
        Input::new(ctx.state.clone())
            .on_change(
                ctx.link()
                    .callback(|event: InputEvent| event.value.to_string()),
            )
            .key_interceptor(KeyHandler::new(move |key| {
                seen.borrow_mut()
                    .push(format!("intercepted {:?}", key.code));
                false
            }))
            .into()
    });
    let ran = log.clone();
    app.runner.core.ctx.register_command(
        crate::CommandEntry::builder("x")
            .shortcut("x".parse::<crate::KeyBinding>().expect("binding"))
            .handler(Callback::new(move |_| {
                ran.borrow_mut().push("command".into())
            }))
            .build(),
    );
    for event in [key('a'), text("x\u{e9}日本"), key('b')] {
        app.dispatch(event);
    }
    assert_eq!(app.advance().unwrap(), Wait::Now);
    assert_eq!(app.runner.core.ctx.state, "axé日本b");
    settle(&mut app);
    assert!(app.frame().unwrap().is_none());
    assert_eq!(
        *log.borrow(),
        ["intercepted Char('a')", "intercepted Char('b')"]
    );
}

#[test]
fn entered_text_is_not_a_paste_to_a_text_area_and_vim_types_it_only_when_inserting() {
    let (mut app, log) = host(|ctx, log| {
        TextArea::new(ctx.state.clone())
            .on_change(
                ctx.link()
                    .callback(|event: TextAreaEvent| event.value.to_string()),
            )
            .on_text_paste(log_to(log, |event: TextAreaPasteEvent| {
                format!("paste {}", event.text)
            }))
            .vim_motions(true)
            .into()
    });
    app.dispatch(text("dd日"));
    settle(&mut app);
    assert_eq!(app.runner.core.ctx.state, "");
    for event in [key('i'), text("日\n本")] {
        app.dispatch(event);
    }
    settle(&mut app);
    assert_eq!(app.runner.core.ctx.state, "日\n本");
    let modes = app.runner.widgets.text_area_vim_state.values();
    assert!(
        modes
            .into_iter()
            .all(|state| state.mode == TextAreaVimMode::Insert)
    );
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
}

#[test]
fn entered_text_no_widget_takes_goes_nowhere() {
    let (mut app, log) = host(|_, _| Button::new("ok").into());
    app.dispatch(text("\n"));
    app.dispatch(text("q"));
    settle(&mut app);
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
}

#[cfg(feature = "terminal")]
#[test]
fn entered_text_reaches_a_pane_as_it_is() {
    use crate::widgets::{TerminalInputEvent, TerminalInputKind, TerminalScreen};

    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    // Bracketed paste and every Kitty keyboard enhancement.
    screen.borrow_mut().process_bytes(b"\x1b[?2004h\x1b[>31u");
    let (mut app, log) = host(move |_, log| {
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .on_input(log_to(log, |input: TerminalInputEvent| {
                assert_eq!((input.kind, input.key), (TerminalInputKind::Text, None));
                String::from_utf8(input.bytes.to_vec()).expect("text")
            }))
            .into()
    });
    app.dispatch(text("日本x"));
    settle(&mut app);
    assert_eq!(*log.borrow(), ["日本x"]);
}
