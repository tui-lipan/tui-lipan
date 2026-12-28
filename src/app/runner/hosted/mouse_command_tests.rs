//! App shortcuts on the wheel and mouse buttons, over a pane whose program has the mouse.

use std::cell::RefCell;
use std::rc::Rc;
use std::str::FromStr;

use super::HostedApp;
use super::tests::{key, settle};
use crate::core::event::MouseButton;
use crate::host::{
    HostEvent, HostPointer, HostPointerKind as Kind, HostProfile, HostScroll, PixelSize,
    ScrollDelta,
};
use crate::prelude::*;
use crate::widgets::{ForwardedMouseEvent, TerminalScreen};
use crate::{CommandEntry, TerminalKeyPolicy};

type Log = Rc<RefCell<Vec<String>>>;

/// Runs commands named after their shortcuts, and writes down what its pane's program is sent.
struct Pane {
    log: Log,
    screen: Rc<RefCell<TerminalScreen>>,
    shortcuts: &'static [&'static str],
    records: bool,
}

impl Component for Pane {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        for &shortcut in self.shortcuts {
            let log = self.log.clone();
            ctx.register_command(
                CommandEntry::builder(shortcut)
                    .shortcut(KeyBinding::from_str(shortcut).unwrap())
                    .handler(Callback::new(move |()| {
                        log.borrow_mut().push(shortcut.into())
                    }))
                    .build(),
            );
        }
        Update::none()
    }

    fn update(&mut self, (): (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        let log = self.log.clone();
        if self.records {
            return KeyCapture::new()
                .on_mouse_binding(Callback::new(move |heard: KeyBinding| {
                    log.borrow_mut().push(format!("recorded {heard}"))
                }))
                .into();
        }
        Terminal::new()
            .screen(self.screen.clone())
            .scrollbar(false)
            .on_mouse_forward_event(Callback::new(move |sent: ForwardedMouseEvent| {
                for _ in 0..sent.repeat_count {
                    log.borrow_mut().push(format!("{:?}", sent.kind));
                }
            }))
            .into()
    }
}

struct Lab {
    app: HostedApp<Pane>,
    log: Log,
}

impl Lab {
    fn new(shortcuts: &'static [&'static str]) -> Self {
        Self::with(shortcuts, TerminalKeyPolicy::AppCommandsThenTerminal, false)
    }

    fn with(shortcuts: &'static [&'static str], policy: TerminalKeyPolicy, records: bool) -> Self {
        let log = Log::default();
        let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 0)));
        screen.borrow_mut().process_bytes(b"\x1b[?1002;1006h");
        let mut app = HostedApp::new(
            App::new()
                .focus_policy(crate::FocusPolicy::Auto)
                .terminal_key_policy(policy),
            Pane {
                log: log.clone(),
                screen,
                shortcuts,
                records,
            },
            (),
            HostProfile::new(
                20,
                4,
                PixelSize {
                    width: 10,
                    height: 20,
                },
            ),
            (),
        )
        .expect("app");
        settle(&mut app);
        Self { app, log }
    }

    /// Everything the events led to, handled as one burst.
    fn after(&mut self, events: impl IntoIterator<Item = HostEvent>) -> Vec<String> {
        for event in events {
            self.app.dispatch(event);
        }
        settle(&mut self.app);
        self.log.take()
    }
}

fn pointer(kind: Kind, modifiers: KeyMods) -> HostEvent {
    HostEvent::Pointer(HostPointer {
        modifiers,
        ..HostPointer::new(kind, 3, 1)
    })
}

fn scroll(delta: ScrollDelta) -> HostEvent {
    HostEvent::Scroll(HostScroll {
        modifiers: KeyMods::ALT,
        ..HostScroll::new(delta, 3, 1)
    })
}

#[test]
fn each_notch_of_a_bound_wheel_runs_its_command_and_the_rest_still_scrolls() {
    let mut lab = Lab::new(&["alt-wheelup", "alt-wheelright"]);
    let alt = |kind| pointer(kind, KeyMods::ALT);
    let up = "alt-wheelup";
    assert_eq!(
        lab.after([alt(Kind::ScrollUp), alt(Kind::ScrollUp)]),
        [up, up]
    );
    // Alt is let go within one burst.
    assert_eq!(
        lab.after([alt(Kind::ScrollUp), pointer(Kind::ScrollUp, KeyMods::NONE)]),
        [up, "ScrollUp"]
    );
    assert_eq!(lab.after([alt(Kind::ScrollDown)]), ["ScrollDown"]);
    assert_eq!(
        lab.after([
            alt(Kind::ScrollRight),
            alt(Kind::ScrollLeft),
            alt(Kind::ScrollUp),
            alt(Kind::ScrollRight),
        ]),
        ["alt-wheelright", up, "alt-wheelright"]
    );
}

#[test]
fn a_bound_press_keeps_its_drag_and_release() {
    let mut lab = Lab::new(&["wheel-click", "mouse-back"]);
    for (button, ran) in [
        (MouseButton::Middle, "wheel-click"),
        (MouseButton::Back, "mouse-back"),
    ] {
        let gesture = [Kind::Down(button), Kind::Drag(button), Kind::Up(button)]
            .map(|kind| pointer(kind, KeyMods::NONE));
        assert_eq!(lab.after(gesture), [ran]);
    }
    // Both held at once, the first let go first.
    let (middle, back) = (MouseButton::Middle, MouseButton::Back);
    let both = [
        Kind::Down(middle),
        Kind::Down(back),
        Kind::Drag(middle),
        Kind::Up(middle),
        Kind::Up(back),
    ];
    assert_eq!(
        lab.after(both.map(|kind| pointer(kind, KeyMods::NONE))),
        ["wheel-click", "mouse-back"]
    );
    let unbound = MouseButton::Forward;
    let gesture = [Kind::Down(unbound), Kind::Up(unbound)];
    assert_eq!(
        lab.after(gesture.map(|kind| pointer(kind, KeyMods::NONE))),
        ["Down(Forward)", "Up(Forward)"]
    );
}

#[test]
fn mouse_input_starts_and_finishes_chords() {
    let mut lab = Lab::new(&["b wheelup", "mouseback n", "alt-wheelup alt-wheelright"]);
    let wheel = || pointer(Kind::ScrollUp, KeyMods::NONE);
    // Only the notch that finishes the chord is taken, however many arrive together.
    assert_eq!(
        lab.after([key('b'), wheel(), wheel()]),
        ["b wheelup", "ScrollUp"]
    );
    // Scrolling the chord has no use for leaves it waiting.
    assert_eq!(
        lab.after([key('b'), pointer(Kind::ScrollDown, KeyMods::NONE), wheel()]),
        ["ScrollDown", "b wheelup"]
    );
    let back = [Kind::Down(MouseButton::Back), Kind::Up(MouseButton::Back)]
        .map(|kind| pointer(kind, KeyMods::NONE));
    assert_eq!(lab.after(back), Vec::<String>::new());
    assert_eq!(lab.after([key('n')]), ["mouseback n"]);
    // Read in one burst, the first notch has yet to start the chord the second one ends.
    assert_eq!(
        lab.after([Kind::ScrollUp, Kind::ScrollRight].map(|kind| pointer(kind, KeyMods::ALT))),
        ["alt-wheelup alt-wheelright"]
    );
    let notches = HostScroll::new(ScrollDelta::Notches { x: 0.0, y: 3.0 }, 3, 1);
    assert_eq!(
        lab.after([key('b'), HostEvent::Scroll(notches)]),
        ["b wheelup", "ScrollUp", "ScrollUp"]
    );
}

#[test]
fn smooth_scrolling_runs_a_command_per_notch() {
    let mut lab = Lab::new(&["alt-wheelup", "alt-wheelleft"]);
    let eighth = || scroll(ScrollDelta::Notches { x: 0.0, y: 0.125 });
    assert!(lab.after((0..7).map(|_| eighth())).is_empty());
    assert_eq!(lab.after((0..9).map(|_| eighth())).len(), 2);

    // Three lines of 20 pixels are a notch, and drifting sideways counts for nothing.
    let swipe = || scroll(ScrollDelta::Pixels { x: 10.0, y: 15.0 });
    assert_eq!(
        lab.after((0..8).map(|_| swipe())),
        ["alt-wheelup", "alt-wheelup"]
    );
    // Turning back is not bound.
    let back = lab.after([scroll(ScrollDelta::Pixels { x: 0.0, y: -40.0 })]);
    assert_eq!(back, ["ScrollDown", "ScrollDown"]);
    // It also gives up the part of a notch that was scrolled before it.
    let up = |y| scroll(ScrollDelta::Notches { x: 0.0, y });
    assert_eq!(lab.after([up(0.75), up(-1.0), up(0.5)]), ["ScrollDown"]);
}

#[test]
fn a_pane_that_gets_every_key_gets_the_mouse_too() {
    let mut lab = Lab::with(&["alt-wheelup"], TerminalKeyPolicy::TerminalOnly, false);
    lab.after([
        pointer(Kind::Down(MouseButton::Left), KeyMods::NONE),
        pointer(Kind::Up(MouseButton::Left), KeyMods::NONE),
    ]);
    assert_eq!(
        lab.after([pointer(Kind::ScrollUp, KeyMods::ALT)]),
        ["ScrollUp"]
    );
}

#[test]
fn a_recorder_hears_the_mouse_before_the_shortcuts_it_already_has() {
    let policy = TerminalKeyPolicy::AppCommandsThenTerminal;
    let mut lab = Lab::with(&["alt-wheelup"], policy, true);
    assert_eq!(
        lab.after([
            pointer(Kind::ScrollUp, KeyMods::ALT),
            pointer(Kind::ScrollLeft, KeyMods::NONE),
            pointer(Kind::Down(MouseButton::Back), KeyMods::NONE),
            pointer(Kind::Up(MouseButton::Back), KeyMods::NONE),
            pointer(Kind::Down(MouseButton::Left), KeyMods::NONE),
        ]),
        [
            "recorded Alt+WheelUp",
            "recorded WheelLeft",
            "recorded MouseBack"
        ]
    );
}
