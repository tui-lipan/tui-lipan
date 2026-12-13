//! Input that only a host has: text that is no key's, and scrolling by parts of a notch.

use std::cell::RefCell;
use std::rc::Rc;

use super::HostedApp;
use crate::clipboard::PasteOrigin;
#[cfg(feature = "terminal-core")]
use crate::core::event::MouseKind;
use crate::host::{
    HostEvent, HostPointer, HostPointerKind, HostProfile, HostScroll, PixelSize, PresentOutcome,
    ScrollDelta, Wait,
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
        App::new()
            .focus_policy(crate::FocusPolicy::Auto)
            .scroll_wheel_multiplier(3),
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
    HostEvent::Key(KeyEvent::new(KeyCode::Char(ch), KeyMods::NONE))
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

#[cfg(feature = "terminal-core")]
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

#[cfg(feature = "terminal-core")]
#[test]
fn releases_and_modifiers_reach_only_a_pane_that_asked_for_them() {
    use crate::widgets::{TerminalInputEvent, TerminalScreen};

    let typed = |flags: &str| {
        let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
        screen.borrow_mut().process_bytes(flags.as_bytes());
        let (mut app, log) = host(move |_, log| {
            Terminal::new()
                .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
                .on_input(log_to(log, |input: TerminalInputEvent| {
                    input.bytes.escape_ascii().to_string()
                }))
                .into()
        });
        let a = KeyEvent::new(KeyCode::Char('a'), KeyMods::NONE)
            .with_text(crate::KeyText::from_char('a'));
        let shift = KeyEvent::new(
            KeyCode::Modifier(crate::ModifierKey::LeftShift),
            KeyMods::SHIFT,
        );
        // The release of a press the pane never got, as one focus traversal took, is not told.
        let b = KeyEvent::new(KeyCode::Char('b'), KeyMods::NONE);
        for key in [
            shift,
            a,
            a.with_kind(crate::KeyEventKind::Release),
            b.with_kind(crate::KeyEventKind::Release),
            shift.with_kind(crate::KeyEventKind::Release),
        ] {
            app.dispatch(HostEvent::Key(key));
            settle(&mut app);
        }
        log.take()
    };
    assert_eq!(typed(""), ["a"]);
    assert_eq!(typed("\x1b[>3u"), ["a", "\\x1b[97;1:3u"]);
    assert_eq!(
        typed("\x1b[>11u"),
        [
            "\\x1b[57441;2u",
            "\\x1b[97u",
            "\\x1b[97;1:3u",
            "\\x1b[57441;2:3u"
        ]
    );
}

#[cfg(feature = "terminal-core")]
#[test]
fn a_pane_shows_preedit_at_its_programs_cursor_and_never_sends_it() {
    use crate::widgets::{TerminalInputEvent, TerminalScreen};

    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    screen.borrow_mut().process_bytes(b"$ ");
    let (mut app, log) = host(move |_, log| {
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .on_input(log_to(log, |input: TerminalInputEvent| {
                String::from_utf8_lossy(&input.bytes).into_owned()
            }))
            .into()
    });
    app.dispatch(HostEvent::Preedit(crate::host::Preedit::new(
        "ka",
        Some((2, 2)),
    )));
    let shown = settle(&mut app);
    assert!(shown.starts_with("$ ka"), "{shown}");
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    app.dispatch(HostEvent::Preedit(crate::host::Preedit::default()));
    app.dispatch(text("か"));
    let shown = settle(&mut app);
    assert!(!shown.contains("ka"), "{shown}");
    assert_eq!(*log.borrow(), ["か"]);
}

fn scroll(delta: ScrollDelta, row: u16) -> HostEvent {
    HostEvent::Scroll(HostScroll::new(delta, 3, row))
}

fn pixels(y: f64) -> HostEvent {
    scroll(ScrollDelta::Pixels { x: 0.0, y }, 0)
}

fn notches(y: f64) -> HostEvent {
    scroll(ScrollDelta::Notches { x: 0.0, y }, 0)
}

/// A scroll view over 50 rows, above another.
fn scroll_views() -> (HostedApp<Shown>, Log) {
    host(|_, log| {
        let view = |name: &'static str| {
            ScrollView::new()
                .height(Length::Px(2))
                .on_scroll(log_to(log, move |event: ScrollEvent| {
                    format!("{name} {}", event.offset)
                }))
                .children((0..50).map(|row| Text::new(format!("row {row}")).into()))
                .key(name)
        };
        VStack::new()
            .child(view("top"))
            .child(view("bottom"))
            .into()
    })
}

/// What came of `events`, each handled on its own.
fn scrolled(events: impl IntoIterator<Item = HostEvent>) -> Vec<String> {
    let (mut app, log) = scroll_views();
    for event in events {
        app.dispatch(event);
        settle(&mut app);
    }
    log.take()
}

#[test]
fn pixels_add_up_to_lines_and_parts_of_notches_to_notches() {
    assert_eq!(
        scrolled([pixels(-5.0), pixels(-5.0), pixels(-9.0)]),
        [""; 0]
    );
    let lines = scrolled([pixels(-15.0), pixels(-15.0), pixels(-50.0)]);
    assert_eq!(lines, ["top 1", "top 4"]);
    assert_eq!(scrolled([notches(-0.5), notches(-0.5)]), ["top 3"]);
    let wheel = HostPointer::new(HostPointerKind::ScrollDown, 3, 0);
    assert_eq!(scrolled([HostEvent::Pointer(wheel)]), ["top 3"]);
    assert_eq!(scrolled([pixels(f64::NAN), pixels(-20.0)]), ["top 1"]);
}

#[test]
fn what_is_left_is_dropped_on_turning_back_and_for_another_target() {
    assert_eq!(
        scrolled([pixels(-60.0), pixels(-19.0), pixels(20.0)]),
        ["top 3", "top 2"]
    );
    let below = || scroll(ScrollDelta::Pixels { x: 0.0, y: -15.0 }, 2);
    assert_eq!(scrolled([pixels(-15.0), below(), pixels(-15.0)]), [""; 0]);
    assert_eq!(scrolled([below(), below()]), ["bottom 1"]);
    assert_eq!(
        scrolled([pixels(-15.0), HostEvent::PointerLeft, pixels(-15.0)]),
        [""; 0]
    );
    let notch = || HostEvent::Pointer(HostPointer::new(HostPointerKind::ScrollDown, 3, 0));
    assert_eq!(scrolled([pixels(-15.0), notch(), pixels(-15.0)]), ["top 3"]);
    let mut held = HostScroll::new(ScrollDelta::Pixels { x: 0.0, y: -15.0 }, 3, 0);
    held.modifiers.ctrl = true;
    assert_eq!(scrolled([pixels(-15.0), HostEvent::Scroll(held)]), [""; 0]);
}

#[test]
fn a_run_of_scrolling_is_one_scroll() {
    let (mut app, log) = scroll_views();
    for _ in 0..8 {
        app.dispatch(pixels(-15.0));
    }
    settle(&mut app);
    assert_eq!(*log.borrow(), ["top 6"]);
}

#[test]
fn each_axis_scrolls_its_own() {
    let (mut app, log) = host(|_, log| {
        PanView::new()
            .key_step((8, 4))
            .on_pan(log_to(log, |event: crate::widgets::PanEvent| {
                format!("{} {}", event.x, event.y)
            }))
            .child(VStack::new().children((0..50).map(|_| Text::new("x".repeat(90)).into())))
            .into()
    });
    let both = ScrollDelta::Pixels { x: -15.0, y: -45.0 };
    app.dispatch(scroll(both, 0));
    settle(&mut app);
    assert_eq!(*log.borrow(), ["0 2", "1 2"], "a cell of each, not a step");
}

#[cfg(feature = "terminal-core")]
#[test]
fn a_pane_that_has_the_mouse_is_told_of_a_notch_for_each_line() {
    use crate::widgets::{ForwardedMouseEvent, TerminalScreen};

    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    screen.borrow_mut().process_bytes(b"\x1b[?1000h\x1b[?1006h");
    let (mut app, log) = host(move |_, log| {
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .on_mouse_forward_event(log_to(log, |event: ForwardedMouseEvent| {
                assert_eq!(event.kind, MouseKind::ScrollDown);
                String::from_utf8(event.bytes).expect("a report")
            }))
            .into()
    });
    for y in [-15.0, -30.0] {
        app.dispatch(scroll(ScrollDelta::Pixels { x: -99.0, y }, 0));
        settle(&mut app);
    }
    assert_eq!(*log.borrow(), ["\x1b[<65;4;1M\x1b[<65;4;1M"]);
}

#[cfg(feature = "terminal-core")]
#[test]
fn a_pane_s_scrollback_follows_lines() {
    use crate::widgets::TerminalScreen;

    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    for row in 0..50 {
        screen
            .borrow_mut()
            .process_bytes(format!("row {row}\r\n").as_bytes());
    }
    let (mut app, log) = host(move |_, log| {
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .on_scroll_to(log_to(log, |offset: usize| offset.to_string()))
            .into()
    });
    for _ in 0..3 {
        app.dispatch(pixels(15.0));
        settle(&mut app);
    }
    assert_eq!(log.borrow().len(), 2, "{:?}", log.borrow());
}

/// A blinking caret stays lit, and wakes nothing, while an input method composes at it: the
/// preedit is drawn from it.
#[test]
fn a_blinking_caret_stays_lit_while_an_input_method_composes() {
    let (mut app, _) = host(|ctx, _| {
        Input::new(ctx.state.clone())
            .caret_blinking(true)
            .on_change(
                ctx.link()
                    .callback(|event: InputEvent| event.value.to_string()),
            )
            .into()
    });
    app.dispatch(HostEvent::Focus(true));
    settle(&mut app);
    app.runner.animation.blink_visible = false;
    assert!(app.runner.caret_blinks() && !app.runner.caret_blink_lit());

    app.dispatch(HostEvent::Preedit(crate::host::Preedit::new(
        "か",
        Some((3, 3)),
    )));
    assert!(settle(&mut app).contains('か'));
    app.runner.animation.blink_visible = false;
    assert!(!app.runner.caret_blinks() && app.runner.caret_blink_lit());
}

fn scroll_views_with(app_config: App, max_surfaces: usize) -> (HostedApp<Shown>, Log) {
    let log = Log::default();
    let mut profile = HostProfile::new(20, 4, CELL);
    profile.max_surfaces = max_surfaces;
    profile.clock = crate::automation::ClockMode::Controlled;
    let mut app = HostedApp::new(
        app_config.focus_policy(crate::FocusPolicy::Auto),
        Shown {
            view: Rc::new(|_, log| {
                let view = |name: &'static str| {
                    ScrollView::new()
                        .height(Length::Px(2))
                        .on_scroll(log_to(log, move |event: ScrollEvent| {
                            format!("{name} {}", event.offset)
                        }))
                        .children((0..50).map(|row| Text::new(format!("row {row}")).into()))
                        .key(name)
                };
                VStack::new()
                    .child(view("top"))
                    .child(view("bottom"))
                    .into()
            }),
            log: log.clone(),
        },
        (),
        profile,
        (),
    )
    .expect("app");
    settle(&mut app);
    (app, log)
}

#[test]
fn precision_scroll_multiplier_scales_pixel_steps_and_sub_cell_remainders() {
    // 0.5x: 20px (1 cell height) scales to 10px (-0.5 cell remainder), second 20px commits 1 line.
    let (mut app, log) = scroll_views_with(
        App::new().scroll_multiplier(crate::ScrollMultiplier::new(1.0, 0.5)),
        4,
    );
    app.dispatch(pixels(-20.0));
    settle(&mut app);
    assert!(log.take().is_empty());
    let active = app.runner.active_pixel_scroll().expect("sub-cell offset");
    assert!((active.offset_y - (-0.5)).abs() < 1e-5, "{active:?}");

    app.dispatch(pixels(-20.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 1"]);
    assert!(app.runner.active_pixel_scroll().is_none());

    // 1.0x: default unscaled behavior (10px -> -0.5 cell remainder, second 10px -> 1 line).
    let (mut app, log) = scroll_views_with(
        App::new().scroll_multiplier(crate::ScrollMultiplier::new(1.0, 1.0)),
        4,
    );
    app.dispatch(pixels(-10.0));
    settle(&mut app);
    assert!(log.take().is_empty());
    let active = app.runner.active_pixel_scroll().expect("sub-cell offset");
    assert!((active.offset_y - (-0.5)).abs() < 1e-5, "{active:?}");

    app.dispatch(pixels(-10.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 1"]);
    assert!(app.runner.active_pixel_scroll().is_none());

    // 2.0x: 15px scales to 30px (1 line + -0.5 cell remainder), then 5px scales to 10px (+1 line).
    let (mut app, log) = scroll_views_with(
        App::new().scroll_multiplier(crate::ScrollMultiplier::new(1.0, 2.0)),
        4,
    );
    app.dispatch(pixels(-15.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 1"]);
    let active = app.runner.active_pixel_scroll().expect("sub-cell offset");
    assert!((active.offset_y - (-0.5)).abs() < 1e-5, "{active:?}");

    app.dispatch(pixels(-5.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 2"]);
    assert!(app.runner.active_pixel_scroll().is_none());
}

#[test]
fn discrete_fractional_scroll_multiplier_accumulates_remainders_without_double_scaling() {
    // 0.5x: two notches scroll 1 line; reversing drops the stale remainder.
    let (mut app, log) = scroll_views_with(
        App::new().scroll_multiplier(crate::ScrollMultiplier::new(0.5, 1.0)),
        1,
    );
    app.dispatch(notches(-1.0));
    settle(&mut app);
    assert!(log.take().is_empty());
    app.dispatch(notches(-1.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 1"]);

    // One notch down (0.5 remainder), then reverse upward: takes two upward notches to move 1 line.
    app.dispatch(notches(-1.0));
    settle(&mut app);
    app.dispatch(notches(1.0));
    settle(&mut app);
    assert!(log.take().is_empty());
    app.dispatch(notches(1.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 0"]);

    // Pointer wheel events also honor fractional discrete multipliers.
    let wheel_down = || HostEvent::Pointer(HostPointer::new(HostPointerKind::ScrollDown, 3, 0));
    app.dispatch(wheel_down());
    settle(&mut app);
    assert!(log.take().is_empty());
    app.dispatch(wheel_down());
    settle(&mut app);
    assert_eq!(log.take(), ["top 1"]);

    // 1.5x: two notches scroll 1 + 2 = 3 lines total.
    let (mut app, log) = scroll_views_with(
        App::new().scroll_multiplier(crate::ScrollMultiplier::new(1.5, 1.0)),
        1,
    );
    app.dispatch(notches(-1.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 1"]);
    app.dispatch(notches(-1.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 3"]);

    // Runtime update via Context::set_scroll_multiplier switches cleanly to default 1.0x.
    app.runner
        .core
        .ctx
        .set_scroll_multiplier(crate::ScrollMultiplier::default());
    assert_eq!(
        app.runner.core.ctx.scroll_multiplier(),
        crate::ScrollMultiplier::new(1.0, 1.0)
    );
    app.dispatch(notches(-1.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 4"]);
    app.dispatch(pixels(-20.0));
    settle(&mut app);
    assert_eq!(log.take(), ["top 5"]);

    // Per-widget scroll_wheel_multiplier override still takes precedence over fractional app scale.
    let log = Log::default();
    let mut overridden = HostedApp::new(
        App::new().scroll_multiplier(crate::ScrollMultiplier::new(0.5, 1.0)),
        Shown {
            view: Rc::new(|_, log| {
                ScrollView::new()
                    .height(Length::Px(2))
                    .scroll_wheel_multiplier(4)
                    .on_scroll(log_to(log, |event: ScrollEvent| {
                        format!("ov {}", event.offset)
                    }))
                    .children((0..50).map(|row| Text::new(format!("row {row}")).into()))
                    .into()
            }),
            log: log.clone(),
        },
        (),
        HostProfile::new(20, 4, CELL),
        (),
    )
    .expect("app");
    settle(&mut overridden);
    overridden.dispatch(notches(-1.0));
    settle(&mut overridden);
    assert_eq!(log.take(), ["ov 4"]);
}
