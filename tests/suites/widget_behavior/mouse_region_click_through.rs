//! `MouseRegion::click_through` routing through `TestBackend`: presses that cross the drag
//! threshold belong to the region, while non-drag clicks reach whatever lies below (including
//! focus, `on_mouse_down`, and `on_click`).

use tui_lipan::TestBackend;
use tui_lipan::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::style::Rect;

fn send(backend: &mut TestBackend<impl Component>, x: u16, y: u16, kind: MouseKind, mods: KeyMods) {
    backend
        .send_mouse(MouseEvent { x, y, kind, mods })
        .expect("mouse event");
}

fn click(backend: &mut TestBackend<impl Component>, x: u16, y: u16) {
    send(
        backend,
        x,
        y,
        MouseKind::Down(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        backend,
        x,
        y,
        MouseKind::Up(MouseButton::Left),
        KeyMods::NONE,
    );
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum OverlayMsg {
    LowerDown,
    LowerContext,
    LowerMiddle,
    LowerHover(bool),
    ButtonClick,
    ButtonFocus,
    OverlayOwnClick,
    OverlayOwnDown,
    OverlayOwnUp,
    OverlayContext,
    DragStart,
    Drag,
    DragEnd,
    TopDragStart,
}

#[derive(Default)]
struct OverlayState {
    events: Vec<OverlayMsg>,
}

struct OverlayApp {
    zstack_passthrough: bool,
    threshold: (u16, u16),
    second_overlay: bool,
    overlay_context_menu: bool,
    overlay_wheel_passthrough: bool,
}

impl Component for OverlayApp {
    type Message = OverlayMsg;
    type Properties = ();
    type State = OverlayState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        OverlayState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.events.push(msg);
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let lower_bg = MouseRegion::new()
            .on_mouse_down(ctx.link().callback(|_| OverlayMsg::LowerDown))
            .on_context_menu(ctx.link().callback(|_| OverlayMsg::LowerContext))
            .on_middle_click(ctx.link().callback(|_| OverlayMsg::LowerMiddle))
            .on_hover_change(ctx.link().callback(OverlayMsg::LowerHover))
            .child(
                HStack::new()
                    .width(Length::Flex(1))
                    .height(Length::Px(3))
                    .child(
                        Button::new("Act")
                            .width(Length::Px(7))
                            .height(Length::Px(1))
                            .on_click(ctx.link().callback(|_| OverlayMsg::ButtonClick))
                            .on_focus(ctx.link().callback(|_| OverlayMsg::ButtonFocus)),
                    )
                    .child(
                        Text::new("title")
                            .width(Length::Flex(1))
                            .height(Length::Px(1)),
                    ),
            );

        let mut overlay = MouseRegion::new()
            .click_through(true)
            .wheel_passthrough(self.overlay_wheel_passthrough)
            .drag_threshold(self.threshold.0, self.threshold.1)
            .on_click(ctx.link().callback(|_| OverlayMsg::OverlayOwnClick))
            .on_mouse_down(ctx.link().callback(|_| OverlayMsg::OverlayOwnDown))
            .on_mouse_up(ctx.link().callback(|_| OverlayMsg::OverlayOwnUp))
            .on_drag_start(ctx.link().callback(|_| OverlayMsg::DragStart))
            .on_drag(ctx.link().callback(|_| OverlayMsg::Drag))
            .on_drag_end(ctx.link().callback(|_| OverlayMsg::DragEnd))
            .child(Text::new("").width(Length::Flex(1)).height(Length::Flex(1)));

        if self.overlay_context_menu {
            overlay = overlay.on_context_menu(ctx.link().callback(|_| OverlayMsg::OverlayContext));
        }

        let mut stack = ZStack::new()
            .passthrough(self.zstack_passthrough)
            .child(lower_bg)
            .child(overlay);

        if self.second_overlay {
            stack = stack.child(
                MouseRegion::new()
                    .click_through(true)
                    .drag_threshold(1, 1)
                    .on_drag_start(ctx.link().callback(|_| OverlayMsg::TopDragStart))
                    .child(Text::new("").width(Length::Flex(1)).height(Length::Flex(1))),
            );
        }

        stack.into()
    }
}

#[test]
fn click_through_overlay_delivers_clicks_and_focus_below_while_owning_drags() {
    for zstack_passthrough in [true, false] {
        let mut backend = TestBackend::new(OverlayApp {
            zstack_passthrough,
            threshold: (1, 1),
            second_overlay: false,
            overlay_context_menu: false,
            overlay_wheel_passthrough: false,
        });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 3,
        });
        backend.render();

        // Click on the button (left side, row 1 where HStack centers the 1-row children):
        // hover enters the lower region, and the button gets focus before on_click; overlay's
        // own click/down/up and drag do not fire.
        click(&mut backend, 2, 1);
        assert_eq!(
            backend.state().events,
            vec![
                OverlayMsg::LowerHover(true),
                OverlayMsg::ButtonFocus,
                OverlayMsg::ButtonClick,
            ],
            "zstack_passthrough={zstack_passthrough}: button click must pass through with focus"
        );

        // Click on the lower MouseRegion area (right side of the row): lower on_mouse_down fires.
        backend.state_mut().events.clear();
        click(&mut backend, 15, 1);
        assert_eq!(
            backend.state().events,
            vec![OverlayMsg::LowerDown],
            "zstack_passthrough={zstack_passthrough}: lower MouseRegion must get on_mouse_down"
        );

        // Drag starting over the button crosses drag_threshold(1, 1): overlay owns the drag and
        // neither button nor lower region sees the press or click.
        backend.state_mut().events.clear();
        send(
            &mut backend,
            2,
            1,
            MouseKind::Down(MouseButton::Left),
            KeyMods::NONE,
        );
        send(
            &mut backend,
            3,
            1,
            MouseKind::Drag(MouseButton::Left),
            KeyMods::NONE,
        );
        send(
            &mut backend,
            3,
            1,
            MouseKind::Up(MouseButton::Left),
            KeyMods::NONE,
        );
        assert_eq!(
            backend.state().events,
            vec![OverlayMsg::DragStart, OverlayMsg::Drag, OverlayMsg::DragEnd,],
            "zstack_passthrough={zstack_passthrough}: drag must stay on the overlay"
        );

        // Secondary buttons without overlay handlers reach the lower region.
        backend.state_mut().events.clear();
        send(
            &mut backend,
            15,
            1,
            MouseKind::Down(MouseButton::Right),
            KeyMods::NONE,
        );
        send(
            &mut backend,
            15,
            1,
            MouseKind::Up(MouseButton::Right),
            KeyMods::NONE,
        );
        send(
            &mut backend,
            15,
            1,
            MouseKind::Down(MouseButton::Middle),
            KeyMods::NONE,
        );
        send(
            &mut backend,
            15,
            1,
            MouseKind::Up(MouseButton::Middle),
            KeyMods::NONE,
        );
        assert_eq!(
            backend.state().events,
            vec![OverlayMsg::LowerContext, OverlayMsg::LowerMiddle],
            "zstack_passthrough={zstack_passthrough}: secondary clicks must pass through"
        );
    }
}

#[test]
fn drag_threshold_decides_whether_click_through_drags_or_clicks() {
    let mut backend = TestBackend::new(OverlayApp {
        zstack_passthrough: true,
        threshold: (4, 4),
        second_overlay: false,
        overlay_context_menu: false,
        overlay_wheel_passthrough: false,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 3,
    });
    backend.render();

    // Travel of 2 cells is below (4, 4) and release stays on the button -> button click fires.
    send(
        &mut backend,
        1,
        1,
        MouseKind::Down(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        3,
        1,
        MouseKind::Drag(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        3,
        1,
        MouseKind::Up(MouseButton::Left),
        KeyMods::NONE,
    );
    assert_eq!(
        backend.state().events,
        vec![
            OverlayMsg::LowerHover(true),
            OverlayMsg::ButtonFocus,
            OverlayMsg::ButtonClick,
        ]
    );

    // Travel of 4 cells reaches the threshold -> drag fires, click does not.
    backend.state_mut().events.clear();
    send(
        &mut backend,
        1,
        1,
        MouseKind::Down(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        5,
        1,
        MouseKind::Drag(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        5,
        1,
        MouseKind::Up(MouseButton::Left),
        KeyMods::NONE,
    );
    assert_eq!(
        backend.state().events,
        vec![OverlayMsg::DragStart, OverlayMsg::Drag, OverlayMsg::DragEnd,]
    );
}

#[test]
fn stacked_click_through_overlays_pass_clicks_to_the_target_below() {
    let mut backend = TestBackend::new(OverlayApp {
        zstack_passthrough: true,
        threshold: (1, 1),
        second_overlay: true,
        overlay_context_menu: false,
        overlay_wheel_passthrough: false,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 3,
    });
    backend.render();

    // Plain click passes through both overlays to the button below.
    click(&mut backend, 2, 1);
    assert_eq!(
        backend.state().events,
        vec![
            OverlayMsg::LowerHover(true),
            OverlayMsg::ButtonFocus,
            OverlayMsg::ButtonClick,
        ]
    );

    // Drag claims the topmost overlay.
    backend.state_mut().events.clear();
    send(
        &mut backend,
        2,
        1,
        MouseKind::Down(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        3,
        1,
        MouseKind::Drag(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        3,
        1,
        MouseKind::Up(MouseButton::Left),
        KeyMods::NONE,
    );
    assert_eq!(backend.state().events, vec![OverlayMsg::TopDragStart]);
}

#[test]
fn capture_click_with_click_through_drags_over_child_and_clicks_child_on_release() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Msg {
        ButtonFocus,
        ButtonClick,
        DragStart,
        DragEnd,
    }

    struct WrapperApp;

    impl Component for WrapperApp {
        type Message = Msg;
        type Properties = ();
        type State = Vec<Msg>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            MouseRegion::new()
                .capture_click(true)
                .click_through(true)
                .drag_threshold(1, 1)
                .on_drag_start(ctx.link().callback(|_| Msg::DragStart))
                .on_drag_end(ctx.link().callback(|_| Msg::DragEnd))
                .child(
                    Button::new("Save")
                        .width(Length::Px(8))
                        .height(Length::Px(1))
                        .on_focus(ctx.link().callback(|_| Msg::ButtonFocus))
                        .on_click(ctx.link().callback(|_| Msg::ButtonClick)),
                )
                .into()
        }
    }

    let mut backend = TestBackend::new(WrapperApp);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 3,
    });
    backend.render();

    // Drag starting on the child button is captured by the wrapper.
    send(
        &mut backend,
        2,
        0,
        MouseKind::Down(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        3,
        0,
        MouseKind::Drag(MouseButton::Left),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        3,
        0,
        MouseKind::Up(MouseButton::Left),
        KeyMods::NONE,
    );
    assert_eq!(*backend.state(), vec![Msg::DragStart, Msg::DragEnd]);

    // Plain click on the child button passes through to the button with focus.
    backend.state_mut().clear();
    click(&mut backend, 2, 0);
    assert_eq!(*backend.state(), vec![Msg::ButtonFocus, Msg::ButtonClick]);
}

#[test]
fn click_through_keeps_explicit_context_menu_and_passes_hover_through() {
    let mut backend = TestBackend::new(OverlayApp {
        zstack_passthrough: false,
        threshold: (1, 1),
        second_overlay: false,
        overlay_context_menu: true,
        overlay_wheel_passthrough: false,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 3,
    });
    backend.render();

    // Hover passes through the drag-only overlay (no hover visuals/callback) to the lower region.
    send(&mut backend, 15, 1, MouseKind::Moved, KeyMods::NONE);
    assert_eq!(backend.state().events, vec![OverlayMsg::LowerHover(true)]);

    // Right click goes to the overlay's own explicit on_context_menu.
    backend.state_mut().events.clear();
    send(
        &mut backend,
        15,
        1,
        MouseKind::Down(MouseButton::Right),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        15,
        1,
        MouseKind::Up(MouseButton::Right),
        KeyMods::NONE,
    );
    assert_eq!(backend.state().events, vec![OverlayMsg::OverlayContext]);

    // Left click still passes through to the button below.
    backend.state_mut().events.clear();
    click(&mut backend, 2, 1);
    assert_eq!(
        backend.state().events,
        vec![OverlayMsg::ButtonFocus, OverlayMsg::ButtonClick]
    );
}

#[test]
fn click_through_with_unmet_drag_mods_passes_entire_gesture_through() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Msg {
        ButtonClick,
        AltDrag,
    }

    struct ModApp;

    impl Component for ModApp {
        type Message = Msg;
        type Properties = ();
        type State = Vec<Msg>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            ZStack::new()
                .passthrough(true)
                .child(
                    Button::new("Press")
                        .width(Length::Px(9))
                        .height(Length::Px(1))
                        .on_click(ctx.link().callback(|_| Msg::ButtonClick)),
                )
                .child(
                    MouseRegion::new()
                        .click_through(true)
                        .drag_requires_mods(KeyMods::ALT)
                        .drag_threshold(1, 1)
                        .on_drag_start(ctx.link().callback(|_| Msg::AltDrag))
                        .child(Text::new("").width(Length::Flex(1)).height(Length::Flex(1))),
                )
                .into()
        }
    }

    let mut backend = TestBackend::new(ModApp);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 3,
    });
    backend.render();

    // Without Alt, the click passes straight through on Down and completes on Up.
    click(&mut backend, 2, 0);
    assert_eq!(*backend.state(), vec![Msg::ButtonClick]);

    // With Alt + drag, the overlay claims the drag.
    backend.state_mut().clear();
    send(
        &mut backend,
        2,
        0,
        MouseKind::Down(MouseButton::Left),
        KeyMods::ALT,
    );
    send(
        &mut backend,
        3,
        0,
        MouseKind::Drag(MouseButton::Left),
        KeyMods::ALT,
    );
    send(
        &mut backend,
        3,
        0,
        MouseKind::Up(MouseButton::Left),
        KeyMods::ALT,
    );
    assert_eq!(*backend.state(), vec![Msg::AltDrag]);
}

#[test]
fn wheel_passthrough_stays_orthogonal_to_click_through() {
    struct ScrollOverlayApp {
        wheel_passthrough: bool,
    }

    impl Component for ScrollOverlayApp {
        type Message = usize;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = msg;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut list = VStack::new().height(Length::Auto);
            for idx in 0..20 {
                list = list.child(Text::new(format!("row {idx}")));
            }
            ZStack::new()
                .passthrough(false)
                .child(
                    ScrollView::new()
                        .scroll_wheel(true)
                        .on_scroll_to(ctx.link().callback(|offset| offset))
                        .child(list),
                )
                .child(
                    MouseRegion::new()
                        .click_through(true)
                        .wheel_passthrough(self.wheel_passthrough)
                        .drag_threshold(1, 1)
                        .on_drag(Callback::new(|_| {}))
                        .child(Text::new("").width(Length::Flex(1)).height(Length::Flex(1))),
                )
                .into()
        }
    }

    let scroll = |wheel_passthrough| {
        let mut backend = TestBackend::new(ScrollOverlayApp { wheel_passthrough });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 5,
        });
        backend.render();
        send(&mut backend, 5, 2, MouseKind::ScrollDown, KeyMods::NONE);
        *backend.state()
    };

    assert_eq!(scroll(false), 0, "click_through alone does not pass wheel");
    assert!(
        scroll(true) > 0,
        "combining wheel_passthrough lets wheel reach the ScrollView below"
    );
}

#[cfg(feature = "terminal-core")]
#[test]
fn secondary_clicks_pass_through_click_through_overlay_to_tracking_terminal() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use tui_lipan::{ForwardedMouseEvent, Terminal, TerminalScreen};

    struct TrackingTerminalApp {
        screen: Rc<RefCell<TerminalScreen>>,
        forwarded: Rc<RefCell<Vec<MouseKind>>>,
    }

    impl Component for TrackingTerminalApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let forwarded = Rc::clone(&self.forwarded);
            ZStack::new()
                .passthrough(true)
                .child(
                    Terminal::new()
                        .screen(Rc::clone(&self.screen))
                        .scrollbar(false)
                        .on_mouse_forward_event(Callback::new(move |ev: ForwardedMouseEvent| {
                            forwarded.borrow_mut().push(ev.kind);
                        })),
                )
                .child(
                    MouseRegion::new()
                        .click_through(true)
                        .drag_threshold(1, 1)
                        .on_drag(Callback::new(|_| {}))
                        .child(Text::new("").width(Length::Flex(1)).height(Length::Flex(1))),
                )
                .into()
        }
    }

    let screen = Rc::new(RefCell::new(TerminalScreen::new(6, 20, 0)));
    screen.borrow_mut().process_bytes(b"\x1b[?1002;1006h");
    let forwarded = Rc::new(RefCell::new(Vec::new()));
    let mut backend = TestBackend::new(TrackingTerminalApp {
        screen,
        forwarded: Rc::clone(&forwarded),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 6,
    });
    backend.render();

    // Right click under default MenuFirst policy must reach the tracking terminal below.
    send(
        &mut backend,
        4,
        2,
        MouseKind::Down(MouseButton::Right),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        4,
        2,
        MouseKind::Up(MouseButton::Right),
        KeyMods::NONE,
    );
    assert_eq!(
        *forwarded.borrow(),
        vec![
            MouseKind::Down(MouseButton::Right),
            MouseKind::Up(MouseButton::Right),
        ]
    );

    // Middle press, drag, and release must all reach the tracking terminal below.
    forwarded.borrow_mut().clear();
    send(
        &mut backend,
        4,
        2,
        MouseKind::Down(MouseButton::Middle),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        5,
        2,
        MouseKind::Drag(MouseButton::Middle),
        KeyMods::NONE,
    );
    send(
        &mut backend,
        5,
        2,
        MouseKind::Up(MouseButton::Middle),
        KeyMods::NONE,
    );
    assert_eq!(
        *forwarded.borrow(),
        vec![
            MouseKind::Down(MouseButton::Middle),
            MouseKind::Drag(MouseButton::Middle),
            MouseKind::Up(MouseButton::Middle),
        ]
    );
}

#[cfg(feature = "terminal-core")]
#[test]
fn modifier_capture_with_click_through_forwards_deferred_clicks_to_wrapped_terminal() {
    use std::cell::RefCell;
    use std::rc::Rc;
    use tui_lipan::{ForwardedMouseEvent, Terminal, TerminalLinkEvent, TerminalScreen};

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Event {
        DragStart,
        Link(String),
        Forwarded(MouseKind, KeyMods),
    }

    struct WrappedTerminalApp {
        screen: Rc<RefCell<TerminalScreen>>,
        events: Rc<RefCell<Vec<Event>>>,
    }

    impl Component for WrappedTerminalApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            let drag_events = Rc::clone(&self.events);
            let link_events = Rc::clone(&self.events);
            let forward_events = Rc::clone(&self.events);
            MouseRegion::new()
                .click_through(true)
                .capture_requires_mods(KeyMods::CTRL)
                .drag_requires_mods(KeyMods::CTRL)
                .drag_threshold(1, 1)
                .on_drag_start(Callback::new(move |_| {
                    drag_events.borrow_mut().push(Event::DragStart);
                }))
                .child(
                    Terminal::new()
                        .screen(Rc::clone(&self.screen))
                        .scrollbar(false)
                        .link_activation_mods(KeyMods::CTRL)
                        .on_link_activate(Callback::new(move |ev: TerminalLinkEvent| {
                            link_events
                                .borrow_mut()
                                .push(Event::Link(ev.uri.to_string()));
                        }))
                        .on_mouse_forward_event(Callback::new(move |ev: ForwardedMouseEvent| {
                            forward_events
                                .borrow_mut()
                                .push(Event::Forwarded(ev.kind, ev.mods));
                        })),
                )
                .into()
        }
    }

    let screen = Rc::new(RefCell::new(TerminalScreen::new(6, 24, 0)));
    screen
        .borrow_mut()
        .process_bytes(b"\x1b[?1002;1006h\x1b]8;;https://example.com\x07open\x1b]8;;\x07   plain");
    let events = Rc::new(RefCell::new(Vec::new()));
    let mut backend = TestBackend::new(WrappedTerminalApp {
        screen,
        events: Rc::clone(&events),
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 6,
    });
    backend.render();

    // Ctrl+click on the hyperlink without dragging must activate the link rather than being
    // blocked by the wrapper's modifier capture.
    send(
        &mut backend,
        1,
        0,
        MouseKind::Down(MouseButton::Left),
        KeyMods::CTRL,
    );
    send(
        &mut backend,
        1,
        0,
        MouseKind::Up(MouseButton::Left),
        KeyMods::CTRL,
    );
    assert_eq!(
        *events.borrow(),
        vec![Event::Link("https://example.com".into())]
    );

    // Ctrl+drag starting on the hyperlink claims the wrapper drag and does not activate the link.
    events.borrow_mut().clear();
    send(
        &mut backend,
        1,
        0,
        MouseKind::Down(MouseButton::Left),
        KeyMods::CTRL,
    );
    send(
        &mut backend,
        2,
        0,
        MouseKind::Drag(MouseButton::Left),
        KeyMods::CTRL,
    );
    send(
        &mut backend,
        2,
        0,
        MouseKind::Up(MouseButton::Left),
        KeyMods::CTRL,
    );
    assert_eq!(*events.borrow(), vec![Event::DragStart]);

    // Ctrl+click on a non-link cell of the now-focused tracking terminal forwards press and
    // release to the child rather than being blocked by the wrapper's modifier capture.
    events.borrow_mut().clear();
    send(
        &mut backend,
        8,
        0,
        MouseKind::Down(MouseButton::Left),
        KeyMods::CTRL,
    );
    send(
        &mut backend,
        8,
        0,
        MouseKind::Up(MouseButton::Left),
        KeyMods::CTRL,
    );
    assert_eq!(
        *events.borrow(),
        vec![
            Event::Forwarded(MouseKind::Down(MouseButton::Left), KeyMods::CTRL),
            Event::Forwarded(MouseKind::Up(MouseButton::Left), KeyMods::CTRL),
        ]
    );
}
