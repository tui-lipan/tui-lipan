//! Input that only a host has: text that is no key's, and scrolling by parts of a notch.

use std::cell::RefCell;
use std::rc::Rc;

use super::HostedApp;
use crate::clipboard::PasteOrigin;
#[cfg(feature = "terminal")]
use crate::core::event::MouseKind;
use crate::host::{
    HostEvent, HostPointer, HostPointerKind, HostProfile, HostScroll, PixelSize, PresentOutcome,
    ScrollDelta, Wait,
};
use crate::prelude::*;
use crate::widgets::{TextAreaPasteEvent, TextAreaVimMode};

#[cfg(all(unix, feature = "native-pane", feature = "terminal"))]
mod drops;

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

    #[cfg(all(unix, feature = "native-pane", feature = "terminal"))]
    fn on_host_drag_and_drop(
        &mut self,
        event: crate::dnd::HostEvent,
        _: &mut Context<Self>,
    ) -> Update {
        use crate::dnd::TerminalEvent;
        self.log.borrow_mut().push(match event.event {
            TerminalEvent::DragOver {
                mimes: Some(mimes), ..
            } => format!("over {}", mimes[0]),
            TerminalEvent::DragLeave => "leave".into(),
            other => format!("{other:?}"),
        });
        Update::none()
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
fn composing_text_reveals_pointer_focus_before_commit() {
    use crate::core::event::MouseButton;
    use crate::host::Preedit;

    let (mut app, _) = host(|ctx, _| {
        Button::new(if ctx.has_visible_focus_within() {
            "shown"
        } else {
            "hidden"
        })
        .into()
    });
    for kind in [
        HostPointerKind::Down(MouseButton::Left),
        HostPointerKind::Up(MouseButton::Left),
    ] {
        app.dispatch(HostEvent::Pointer(HostPointer::new(kind, 1, 0)));
    }
    settle(&mut app);
    app.dispatch(HostEvent::Preedit(Preedit::default()));
    assert!(settle(&mut app).contains("hidden"));
    app.dispatch(HostEvent::Preedit(Preedit::new("ka", Some((2, 2)))));
    assert!(settle(&mut app).contains("shown"));
    app.dispatch(HostEvent::Preedit(Preedit::default()));
    settle(&mut app);
    assert!(app.runner.core.ctx.has_visible_focus_within());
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

#[cfg(feature = "terminal")]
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

#[cfg(feature = "terminal")]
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

#[cfg(feature = "terminal")]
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

#[cfg(feature = "terminal")]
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
    app.dispatch(HostEvent::Focus(false));
    app.dispatch(HostEvent::Focus(true));
    assert!(!settle(&mut app).contains('か'));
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

#[cfg(all(feature = "native-pane", feature = "terminal"))]
fn pane_host(view: View) -> HostedApp<Shown> {
    let mut profile = HostProfile::new(20, 4, CELL);
    profile.max_surfaces = 4;
    HostedApp::new(
        App::new().focus_policy(crate::FocusPolicy::Auto),
        Shown {
            view,
            log: Log::default(),
        },
        (),
        profile,
        (),
    )
    .unwrap()
}

#[cfg(all(feature = "native-pane", feature = "terminal"))]
fn child_frame() -> std::sync::Arc<crate::host::PaneFrame> {
    let mut child = pane_host(Rc::new(|_, _| Text::new("app").into()));
    assert_eq!(child.advance().unwrap(), Wait::Now);
    std::sync::Arc::new(crate::host::PaneFrame::capture(&child.frame().unwrap().unwrap()).unwrap())
}

#[cfg(all(feature = "native-pane", feature = "terminal"))]
#[test]
fn connected_terminal_defers_to_the_local_ime_then_restores_the_app() {
    use crate::widgets::{TerminalInputEvent, TerminalScreen};

    let native = child_frame();
    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    screen.borrow_mut().process_bytes(b"$ ");
    let mut parent = pane_host(Rc::new(move |_, log| {
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .scrollbar(false)
            .h_scrollbar(false)
            .pane_frame(native.clone())
            .on_input(log_to(log, |input: TerminalInputEvent| {
                String::from_utf8_lossy(&input.bytes).into_owned()
            }))
            .into()
    }));
    assert_eq!(parent.advance().unwrap(), Wait::Now);
    let frame = parent.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces.len(), 2);
    let generation = frame.generation;
    parent.presented(generation, PresentOutcome::Presented);
    parent.dispatch(HostEvent::Preedit(crate::host::Preedit::new(
        "ka",
        Some((2, 2)),
    )));
    assert_eq!(parent.advance().unwrap(), Wait::Now);
    let frame = parent.frame().unwrap().unwrap();
    assert_eq!(frame.surfaces.len(), 1);
    let line: String = frame.surfaces[0].cells.row(0).map(|c| c.symbol()).collect();
    assert!(line.starts_with("$ ka"));
    let generation = frame.generation;
    parent.presented(generation, PresentOutcome::Presented);
    parent.dispatch(HostEvent::Preedit(crate::host::Preedit::default()));
    assert_eq!(parent.advance().unwrap(), Wait::Now);
    assert_eq!(parent.frame().unwrap().unwrap().surfaces.len(), 2);
}

#[cfg(all(unix, feature = "native-pane", feature = "terminal"))]
#[test]
fn connected_terminal_routes_pointer_scroll_and_ime_once_then_falls_back() {
    use crate::core::event::MouseButton;
    use crate::host::{PaneFrameHandle, PaneInput, Preedit};
    use crate::widgets::{TerminalInputEvent, TerminalScreen};
    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    screen.borrow_mut().process_bytes(b"\x1b[?1003h\x1b[?1006h");
    let received = Rc::new(RefCell::new(Vec::new()));
    let record = {
        let received = received.clone();
        move |input: PaneInput| {
            let mut bytes = Vec::new();
            input.write_to(&mut bytes).unwrap();
            received
                .borrow_mut()
                .push(PaneInput::read_from(&bytes[..]).unwrap());
            true
        }
    };
    let native = PaneFrameHandle::new(child_frame()).on_input(record.clone());
    let drop_target = native.clone();
    let files = [std::path::PathBuf::from("/tmp/draft 01.txt")];
    assert!(!drop_target.drop_files(&files));
    let pty = Log::default();
    let mut parent = pane_host(Rc::new({
        let pty = pty.clone();
        move |ctx, _| {
            let route = if ctx.state.is_empty() {
                native.clone()
            } else {
                let record = record.clone();
                native
                    .clone()
                    .on_input(move |input| !input.is_activation() && record(input))
            };
            Terminal::new()
                .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
                .scrollbar(false)
                .h_scrollbar(false)
                .pane_frame(route)
                .on_mouse_forward(log_to(&pty, |bytes: Vec<u8>| {
                    String::from_utf8_lossy(&bytes).into_owned()
                }))
                .on_input(log_to(&pty, |input: TerminalInputEvent| {
                    String::from_utf8_lossy(&input.bytes).into_owned()
                }))
                .into()
        }
    }));
    settle(&mut parent);
    assert!(!drop_target.drop_files(&["relative".into()]));
    assert!(!drop_target.drop_files(&vec![files[0].clone(); 65]));
    assert!(drop_target.drop_files(&files));
    assert!(
        matches!(received.borrow_mut().pop(), Some(HostEvent::FilesDropped(paths)) if paths==files)
    );
    assert!(pty.borrow().is_empty());
    let point = |kind, col| {
        let mut p = HostPointer::new(kind, col, 1);
        if matches!(kind, HostPointerKind::Down(_) | HostPointerKind::Drag(_)) {
            p.set_text_hit(col == 3);
            p.row = 2;
        }
        p.sub_cell = Some((4, 9));
        HostEvent::Pointer(p)
    };
    let mut scroll = HostScroll::new(ScrollDelta::Pixels { x: -1.25, y: 2.5 }, 3, 1);
    scroll.sub_cell = Some((1, 5));
    let events = [
        point(HostPointerKind::Moved, 2),
        point(HostPointerKind::Down(MouseButton::Left), 2),
        point(HostPointerKind::Drag(MouseButton::Left), 3),
        point(HostPointerKind::Up(MouseButton::Left), 3),
        HostEvent::Scroll(scroll),
        HostEvent::Preedit(Preedit::new("ka", Some((2, 2)))),
        HostEvent::Text("か".into()),
    ];
    for event in &events {
        parent.dispatch(event.clone());
        settle(&mut parent);
    }
    assert_eq!(*received.borrow(), events);
    assert!(pty.borrow().is_empty());
    // A window can report a release after leaving its content area.
    received.borrow_mut().clear();
    let down = point(HostPointerKind::Down(MouseButton::Left), 3);
    let mut up = HostPointer::new(HostPointerKind::Up(MouseButton::Left), 19, 3);
    up.sub_cell = Some((9, 19));
    up.outside = true;
    let drag = HostEvent::Pointer(HostPointer {
        kind: HostPointerKind::Drag(MouseButton::Left),
        ..up
    });
    for event in [down.clone(), drag.clone(), HostEvent::Pointer(up)] {
        if event == drag {
            parent
                .runner
                .core
                .ctx
                .env()
                .set_command_chord(Some("ctrl-x".parse().unwrap()), true);
        }
        parent.dispatch(event);
        settle(&mut parent);
    }
    assert_eq!(
        *received.borrow(),
        [down, drag, HostEvent::Pointer(up), HostEvent::PointerLeft]
    );
    assert!(!parent.runner.core.ctx.command_chord_pending());
    // The host can switch to PTY input without replacing the connection.
    parent.runner.core.ctx.link().send("synchronized".into());
    settle(&mut parent);
    assert_eq!(parent.runner.core.ctx.state, "synchronized");
    received.borrow_mut().clear();
    let preview = HostEvent::Preedit(Preedit::new("kai", None));
    parent.dispatch(preview.clone());
    parent.dispatch(HostEvent::Text("改".into()));
    settle(&mut parent);
    assert_eq!(*pty.borrow(), ["改"]);
    assert_eq!(
        *received.borrow(),
        [preview, HostEvent::Preedit(Preedit::default())]
    );
}

#[test]
fn slider_and_progress_use_pixels_within_a_cell_on_press_and_drag() {
    use crate::core::event::MouseButton::Left;
    use HostPointerKind::{Down, Drag, Up};

    // Each label and its gap occupy ten columns, leaving ten for each track.
    let (mut app, log) = host(|_, log| {
        VStack::new()
            .child(
                Slider::new(0.0)
                    .label("Intensity")
                    .show_value(false)
                    .on_change(log_to(log, |value: f64| format!("slider {value}"))),
            )
            .child(
                ProgressBar::new(0.0)
                    .label("Remaining")
                    .label_position(ProgressTextPosition::Left)
                    .height(Length::Px(1))
                    .inverted(true)
                    .draggable(true)
                    .on_change(log_to(log, |event: ProgressEvent| {
                        format!("progress {:.0}", event.progress * 100.0)
                    })),
            )
            .into()
    });

    for row in [0, 1] {
        for (kind, offset) in [
            (Down(Left), Some(1)),
            (Drag(Left), Some(9)),
            (Up(Left), Some(9)),
            (Down(Left), None),
            (Up(Left), None),
        ] {
            let mut p = HostPointer::new(kind, 14, row);
            p.sub_cell = offset.map(|x| (x, 5));
            app.dispatch(HostEvent::Pointer(p));
            settle(&mut app);
        }
    }
    // Slider spans center to center, progress spans edge to edge. Reports
    // without pixels keep the existing cell-based values.
    assert_eq!(
        *log.borrow(),
        [
            "slider 40",
            "slider 49",
            "slider 44",
            "progress 59",
            "progress 51",
            "progress 60"
        ]
    );
}

#[cfg(all(feature = "native-pane", feature = "terminal"))]
#[test]
fn connected_terminal_shares_only_the_presented_accessibility_outline() {
    use crate::automation::SemanticRole;
    use crate::host::{PaneFrame, PaneFrameHandle};
    use crate::widgets::{TerminalInputEvent, TerminalScreen};
    use std::sync::Arc;
    let mut editor = pane_host(Rc::new(|_, _| {
        TextArea::new("first\nsecond\nthird\nfourth\nfifth\nprivate draft")
            .cursor(0)
            .into()
    }));
    editor.advance().unwrap();
    let mut page = PaneFrame::capture(&editor.frame().unwrap().unwrap()).unwrap();
    let tree = editor.semantics();
    assert!(tree.nodes().any(|node| {
        node.value
            .as_ref()
            .and_then(|v| v.text.as_deref())
            .is_some_and(|s| s.contains("private draft"))
    }));
    assert!(page.include_semantics(&tree));
    let mut wire = Vec::new();
    page.write_to(&mut wire).unwrap();
    assert!(!String::from_utf8_lossy(&wire).contains("private draft"));

    let mut child = pane_host(Rc::new(|_, _| {
        Element::from(Input::new("hidden password").mask(Some('*'))).semantic_name("Passphrase")
    }));
    child.advance().unwrap();
    let mut snapshot = PaneFrame::capture(&child.frame().unwrap().unwrap()).unwrap();
    assert!(snapshot.include_semantics(&child.semantics()));
    let mut bytes = Vec::new();
    snapshot.write_to(&mut bytes).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("hidden password"));
    let frame = Arc::new(PaneFrame::read_from(bytes.as_slice()).unwrap());
    let handle = PaneFrameHandle::new(frame).accessibility(true);
    let route = handle.clone();
    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    let mut parent = pane_host(Rc::new(move |_, log| {
        Terminal::new()
            .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
            .scrollbar(false)
            .h_scrollbar(false)
            .pane_frame(route.clone())
            .on_input(log_to(log, |_: TerminalInputEvent| String::new()))
            .into()
    }));
    parent.advance().unwrap();
    let generation = parent.frame().unwrap().unwrap().generation;
    parent.presented(generation, PresentOutcome::Presented);
    let tree = parent.semantics();
    let terminal = tree
        .nodes()
        .find(|n| n.role == SemanticRole::Terminal)
        .unwrap();
    let input = terminal
        .children
        .iter()
        .find(|n| n.role == SemanticRole::TextBox)
        .unwrap();
    assert_eq!(input.name.as_deref(), Some("Passphrase"));
    assert!(input.focused && !terminal.focused);
    let redacted = input.value.as_ref().expect("retain the password role");
    assert_eq!(
        redacted.sensitivity,
        crate::automation::ValueSensitivity::Masked
    );
    assert!(redacted.text.is_none() && input.text.is_none() && input.actions.is_empty());
    assert_ne!(input.id, terminal.id);
    handle.set(child_frame());
    assert_eq!(
        parent.semantics_with_windowed_tables().node(input.id),
        Some(input)
    );
    parent.request_redraw();
    parent.advance().unwrap();
    let _frame = parent.frame().unwrap().unwrap();
    assert!(parent.semantics().node(input.id).is_none());
}

#[cfg(all(unix, feature = "native-pane", feature = "terminal"))]
#[test]
fn connected_terminal_forwards_only_presented_public_actions() {
    use crate::automation::SemanticAction;
    use crate::host::{
        HostSemanticAction, HostSemanticActionKind as Kind, PaneFrame, PaneFrameHandle, PaneInput,
    };
    use crate::widgets::{TerminalInputEvent, TerminalScreen};

    let log = Log::default();
    let mut child = pane_host(Rc::new({
        let log = log.clone();
        move |ctx, _| {
            VStack::new()
                .child(Button::new("Previous"))
                .child(
                    Button::new("Save")
                        .disabled(ctx.state == "disable")
                        .on_click(log_to(&log, |_| "save".into())),
                )
                .child(Element::from(Input::new("pass").mask(Some('*'))).semantic_name("Locked"))
                .into()
        }
    }));
    child.advance().unwrap();
    let mut snapshot = PaneFrame::capture(&child.frame().unwrap().unwrap()).unwrap();
    assert!(snapshot.set_outline(&child.semantics(), true));
    let mut wire = Vec::new();
    snapshot.write_to(&mut wire).unwrap();
    let received = Rc::new(RefCell::new(Vec::new()));
    let handle = PaneFrameHandle::new(PaneFrame::read_from(wire.as_slice()).unwrap().into())
        .accessibility(true)
        .on_input({
            let received = received.clone();
            move |input: PaneInput| {
                assert!(input.is_accessibility_action());
                let mut wire = Vec::new();
                input.write_to(&mut wire).unwrap();
                received
                    .borrow_mut()
                    .push(PaneInput::read_from(wire.as_slice()).unwrap());
                true
            }
        });
    let screen = Rc::new(RefCell::new(TerminalScreen::new(4, 20, 100)));
    let mut parent = pane_host(Rc::new({
        let handle = handle.clone();
        move |ctx, log| {
            Terminal::new()
                .screen(crate::widgets::TerminalScreenHandle::new(screen.clone()))
                .scrollbar(false)
                .h_scrollbar(false)
                .pane_frame(handle.clone().accessibility_actions(!ctx.state.is_empty()))
                .on_input(log_to(log, |_: TerminalInputEvent| String::new()))
                .into()
        }
    }));
    settle(&mut parent);
    let read_only = parent.semantics();
    let save = read_only
        .nodes()
        .find(|n| n.name.as_deref() == Some("Save"))
        .unwrap();
    assert!(save.actions.is_empty());
    let request = |kind| HostEvent::SemanticAction(HostSemanticAction::new(save.id, kind));
    parent.dispatch(request(Kind::Activate));
    settle(&mut parent);
    assert!(received.borrow().is_empty());

    parent.runner.core.ctx.link().send("enable actions".into());
    settle(&mut parent);
    let tree = parent.semantics();
    let actions = &tree.node(save.id).unwrap().actions;
    assert!(actions.contains(&SemanticAction::Click) && actions.contains(&SemanticAction::Focus));
    assert!(
        tree.nodes()
            .find(|n| n.name.as_deref() == Some("Locked"))
            .unwrap()
            .actions
            .is_empty()
    );
    parent.dispatch(request(Kind::SetTextValue("no".into())));
    parent.dispatch(request(Kind::Focus));
    settle(&mut parent);
    child.dispatch(received.borrow_mut().pop().unwrap());
    settle(&mut child);
    assert!(
        child
            .semantics()
            .nodes()
            .any(|n| n.name.as_deref() == Some("Save") && n.focused)
    );
    assert!(snapshot.set_outline(&child.semantics(), true));
    handle.set(snapshot.into());
    parent.request_redraw();
    settle(&mut parent);
    parent.dispatch(request(Kind::Activate));
    settle(&mut parent);
    let activate = received.borrow_mut().pop().unwrap();
    child.dispatch(activate.clone());
    settle(&mut child);
    // A prefetched activation cannot act on a control reused by a new commit,
    // even if its label, enabled state and semantic ID are unchanged.
    child.runner.core.ctx.link().send("refresh".into());
    settle(&mut child);
    child.dispatch(activate.clone());
    settle(&mut child);
    assert_eq!(*log.borrow(), ["save"]);
    child.runner.core.ctx.link().send("disable".into());
    settle(&mut child);
    child.dispatch(activate);
    settle(&mut child);
    assert_eq!(*log.borrow(), ["save"]);

    handle.set(child_frame());
    parent.dispatch(request(Kind::Activate));
    settle(&mut parent);
    assert!(received.borrow().is_empty());
}
