//! Exercise ordinary traversal, drag cancellation and activation through the shared runner.
use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{
    DragOverEvent, DragSlotAxis, DropInsertion, SplitterHandleMode, SplitterPaneLimits, TestBackend,
};

fn key<C: Component>(app: &mut TestBackend<C>, code: KeyCode) {
    assert!(
        app.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap(),
        "{code:?}"
    );
}

struct Panes(SplitterHandleMode);

impl Component for Panes {
    type Properties = ();
    type State = Vec<(bool, Vec<f32>)>;
    type Message = (bool, SplitterResizeEvent);
    fn create_state(&self, _: &()) -> Self::State {
        vec![]
    }
    fn update(&mut self, (live, event): Self::Message, ctx: &mut Context<Self>) -> Update {
        assert_eq!(event.split_id.as_deref(), Some("files"));
        ctx.state.push((live, event.weights));
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        Splitter::vertical()
            .split_id("files")
            .handle_mode(self.0)
            .focusable(true)
            .weights(
                ctx.state
                    .last()
                    .map_or_else(|| vec![1., 1., 1.], |(_, w)| w.clone()),
            )
            .pane_limits(vec![
                SplitterPaneLimits::UNBOUNDED,
                SplitterPaneLimits::range(8, 12),
            ])
            .on_resize_live(ctx.link().callback(|ev| (true, ev)))
            .on_resize(ctx.link().callback(|ev| (false, ev)))
            .child(Text::new("123456789X"))
            .child(Text::new("two"))
            .child(Button::new("end").key("end"))
            .key("split")
    }
}

#[test]
fn one_tab_stop_selects_and_clamps_independent_handles_and_resets_despite_weight_feedback() {
    let mut app = TestBackend::new(Panes(SplitterHandleMode::Gutter));
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 32,
        h: 5,
    });
    app.render();
    assert!(app.focus_key(&"split".into()));
    assert!(app.capture_frame().cell(10, 0).modifiers.reverse);
    key(&mut app, KeyCode::Down);
    assert!(app.capture_frame().cell(21, 0).modifiers.reverse);
    assert!(!app.capture_frame().cell(10, 0).modifiers.reverse);
    app.send_key(KeyEvent::new(KeyCode::Right, KeyMods::SHIFT))
        .unwrap();
    let frame = app.capture_frame();
    assert_eq!(frame.cell(10, 0).symbol, "│");
    assert_eq!(frame.cell(23, 0).symbol, "│");
    key(&mut app, KeyCode::Right);
    assert_eq!(
        app.state(),
        &vec![
            (true, vec![10. / 30., 12. / 30., 8. / 30.]),
            (false, vec![10. / 30., 12. / 30., 8. / 30.])
        ]
    );
    key(&mut app, KeyCode::Home);
    assert_eq!(app.capture_frame().cell(21, 0).symbol, "│");
    assert_eq!(app.state().len(), 4);
    key(&mut app, KeyCode::Tab);
    assert!(app.has_focus_within_key("end"));
}

#[test]
fn focused_borderless_seam_preserves_text_and_marks_blank_cells() {
    let mut app = TestBackend::new_with_viewport(
        Panes(SplitterHandleMode::Border),
        Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 5,
        },
    );
    app.render();
    assert!(app.focus_key(&"split".into()));
    let frame = app.capture_frame();
    assert_eq!(frame.cell(9, 0).symbol, "X");
    assert!(frame.cell(9, 0).modifiers.reverse);
    assert!(frame.cell(9, 2).modifiers.reverse);
    key(&mut app, KeyCode::Tab);
    assert!(!app.capture_frame().cell(9, 0).modifiers.reverse);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn hosted_increment_resizes_rows_and_alert_activation_undoes_it() {
    use tui_lipan::host::{
        HostEvent, HostProfile, HostSemanticAction, HostSemanticActionKind, HostedApp, PixelSize,
        PresentOutcome, Wait,
    };
    use tui_lipan::{SemanticAction, SemanticRole};

    struct Rows;
    enum Msg {
        Resize,
        Undo,
    }
    impl Component for Rows {
        type Properties = ();
        type State = u32;
        type Message = Msg;
        fn create_state(&self, _: &()) -> u32 {
            0
        }
        fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
            match msg {
                Msg::Resize => {
                    ctx.toast().push(
                        Toast::new("Undo resize").on_click(ctx.link().callback(|_| Msg::Undo)),
                    );
                }
                Msg::Undo => ctx.state += 1,
            }
            Update::render()
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            Splitter::horizontal()
                .focusable(true)
                .weights([1., 1.])
                .weights_nonce(ctx.state)
                .on_resize(ctx.link().callback(|_| Msg::Resize))
                .child(Spacer::new())
                .child(Spacer::new())
                .into()
        }
    }

    let profile = HostProfile::new(
        60,
        21,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    let mut app = HostedApp::new(App::new(), Rows, (), profile, ()).unwrap();
    let pump = |app: &mut HostedApp<Rows>| {
        while app.advance().unwrap() == Wait::Now {
            if let Some(frame) = app.frame().unwrap() {
                let generation = frame.generation;
                app.presented(generation, PresentOutcome::Presented);
            }
        }
    };
    pump(&mut app);
    let tree = app.semantics();
    let handle = tree
        .nodes()
        .find(|n| n.role == SemanticRole::Separator)
        .unwrap()
        .id;
    app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
        handle,
        HostSemanticActionKind::Increment,
    )));
    pump(&mut app);
    let tree = app.semantics();
    let value = |tree: &tui_lipan::SemanticTree| {
        tree.node(handle)
            .unwrap()
            .value
            .as_ref()
            .unwrap()
            .text
            .clone()
            .unwrap()
    };
    assert_eq!(value(&tree), "Handle 1 of 1, 11 and 9 rows");
    let alert = tree
        .nodes()
        .find(|n| n.role == SemanticRole::Alert)
        .unwrap();
    assert!(alert.actions.contains(&SemanticAction::Click));
    app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
        alert.id,
        HostSemanticActionKind::Activate,
    )));
    pump(&mut app);
    assert_eq!(value(&app.semantics()), "Handle 1 of 1, 10 and 10 rows");
}

struct Board;
#[derive(Debug, PartialEq)]
enum Event {
    Start,
    Over(&'static str, DropInsertion),
    Leave(&'static str),
    Drop(&'static str, usize),
    Cancel,
    Disable,
    Close,
}

impl Component for Board {
    type Properties = ();
    type State = Vec<Event>;
    type Message = Event;
    fn create_state(&self, _: &()) -> Self::State {
        vec![]
    }
    fn update(&mut self, msg: Event, ctx: &mut Context<Self>) -> Update {
        ctx.state.push(msg);
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let item = DragSource::new()
            .focusable(true)
            .drag_group("cards")
            .preview_snapshot()
            .child(Text::new("source"))
            .on_drag_start(|_| Some(Box::new(0usize)))
            .on_drag_started(ctx.link().callback(|_| Event::Start))
            .on_drag_cancel(ctx.link().callback(|_| Event::Cancel))
            .key("source");
        let target = |name: &'static str| {
            DropTarget::new()
                .child(Text::new(name))
                .on_drag_over(ctx.link().callback(move |e: DragOverEvent| {
                    Event::Over(name, e.insertion(DragSlotAxis::Vertical))
                }))
                .on_drag_leave(ctx.link().callback(move |_| Event::Leave(name)))
                .on_drop(ctx.link().callback(move |e: DropEvent| {
                    let from = *e.payload.downcast_ref::<usize>().unwrap();
                    Event::Drop(
                        name,
                        e.insertion(DragSlotAxis::Vertical).move_index(from, 2),
                    )
                }))
        };
        ZStack::new()
            .child(target("behind"))
            .child(
                Modal::new()
                    .width(Length::Px(36))
                    .height(Length::Px(12))
                    .on_close(ctx.link().callback(|_| Event::Close))
                    .child(
                        VStack::new()
                            .child(item)
                            .child(target("first"))
                            .child(target("wrong group").accept_group("files"))
                            .child(target("disabled").disabled(true))
                            .child(target("rejected").can_accept_with(|_| false))
                            .child(target("last").disabled(ctx.state.contains(&Event::Disable)))
                            .child(Button::new("Close").key("close")),
                    ),
            )
            .into()
    }
}

fn board() -> TestBackend<Board> {
    let mut app = TestBackend::new(Board);
    app.render();
    assert!(app.has_focus_within_key("source"));
    app
}

#[test]
fn keyboard_drag_reuses_payload_and_callbacks_inside_modal_including_one_row_after() {
    use Event::*;
    let mut app = board();
    key(&mut app, KeyCode::Char(' '));
    app.send_key_repeat(KeyEvent::new(KeyCode::Char(' '), KeyMods::NONE))
        .unwrap();
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::End);
    let frame = app.capture_frame();
    assert!(frame.plain_text().contains("source"));
    assert!(
        frame
            .cells
            .iter()
            .any(|cell| cell.symbol == "l" && cell.modifiers.reverse)
    );
    key(&mut app, KeyCode::Enter);
    assert!(app.has_focus_within_key("source"));
    assert_eq!(
        app.state(),
        &[
            Start,
            Over("first", DropInsertion::Before),
            Leave("first"),
            Over("last", DropInsertion::Before),
            Over("last", DropInsertion::After),
            Drop("last", 2),
            Leave("last")
        ]
    );
}

#[test]
fn drag_escape_precedes_modal_and_tab_cancels_then_traverses() {
    let mut app = board();
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Esc);
    assert!(
        app.state()
            .ends_with(&[Event::Leave("first"), Event::Cancel])
    );
    assert!(!app.state().contains(&Event::Close));
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Tab);
    assert!(app.has_focus_within_key("close"));
    assert_eq!(
        app.state().iter().filter(|e| **e == Event::Cancel).count(),
        2
    );
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.state().last(), Some(&Event::Close));
}

#[test]
fn a_destination_disabled_after_pickup_cannot_receive_a_stale_drop() {
    let mut app = board();
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Up);
    app.dispatch(Event::Disable).unwrap();
    key(&mut app, KeyCode::Enter);
    assert!(
        app.state()
            .ends_with(&[Event::Leave("last"), Event::Cancel]),
        "{:?}",
        app.state()
    );
}

struct Dialog(OverlayScope, bool);
impl Component for Dialog {
    type Properties = ();
    type State = usize;
    type Message = ();
    fn create_state(&self, _: &()) -> usize {
        0
    }
    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        ZStack::new()
            .child(Button::new("behind").on_click(ctx.link().callback(|_| ())))
            .child(
                Modal::new()
                    .scope(self.0)
                    .width(Length::Px(20))
                    .height(Length::Px(6))
                    .on_close(ctx.link().callback(|_| ()))
                    .dismiss_on_click_outside(self.1)
                    .child(Text::new("inside")),
            )
            .into()
    }
}

#[test]
fn outside_click_can_be_disabled_in_both_scopes_without_disabling_root_escape() {
    for scope in [OverlayScope::RootPortal, OverlayScope::Local] {
        for allow in [true, false] {
            let mut app = TestBackend::new(Dialog(scope, allow));
            app.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 60,
                h: 16,
            });
            app.render();
            for (x, y) in [(30, 8), (1, 0)] {
                for kind in [
                    MouseKind::Down(MouseButton::Left),
                    MouseKind::Up(MouseButton::Left),
                ] {
                    app.send_mouse(MouseEvent {
                        kind,
                        x,
                        y,
                        mods: KeyMods::NONE,
                    })
                    .unwrap();
                }
                assert_eq!(
                    *app.state(),
                    usize::from(allow && x == 1),
                    "{scope:?} at {x},{y}"
                );
            }
            if scope == OverlayScope::RootPortal {
                key(&mut app, KeyCode::Esc);
                assert_eq!(*app.state(), usize::from(allow) + 1);
            }
        }
    }
}

#[test]
fn switching_input_or_losing_window_focus_cancels_once() {
    for pointer in [true, false] {
        let mut app = board();
        key(&mut app, KeyCode::Char(' '));
        if pointer {
            app.send_mouse(MouseEvent {
                kind: MouseKind::Down(MouseButton::Left),
                x: 0,
                y: 0,
                mods: KeyMods::NONE,
            })
            .unwrap();
        } else {
            app.set_window_focused(false).unwrap();
        }
        app.pump().unwrap();
        assert_eq!(
            app.state().iter().filter(|e| **e == Event::Cancel).count(),
            1
        );
        assert!(app.state().contains(&Event::Leave("first")));
    }
}

struct Links;
impl Component for Links {
    type Properties = ();
    type Message = HyperlinkEvent;
    type State = Vec<HyperlinkEvent>;
    fn create_state(&self, _: &()) -> Self::State {
        vec![]
    }
    fn update(&mut self, e: HyperlinkEvent, ctx: &mut Context<Self>) -> Update {
        ctx.state.push(e);
        Update::none()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .child(Button::new("first").key("first"))
            .child(Hyperlink::new("passive"))
            .child(Hyperlink::new("disabled").focusable(true).disabled(true))
            .child(
                Hyperlink::new("docs")
                    .focusable(true)
                    .href("local:docs")
                    .on_key(KeyHandler::new(|key| key.is(KeyCode::Enter)))
                    .on_activate(ctx.link().callback(|ev| ev))
                    .key("docs"),
            )
            .into()
    }
}

#[test]
fn link_tab_order_custom_precedence_and_exact_modifiers() {
    let mut app = TestBackend::new(Links);
    app.render();
    app.focus_key(&"first".into());
    key(&mut app, KeyCode::Tab);
    assert!(app.has_focus_within_key("docs"));
    key(&mut app, KeyCode::Enter);
    app.send_key(KeyEvent::new(
        KeyCode::Enter,
        KeyMods {
            meta: true,
            ..KeyMods::NONE
        },
    ))
    .unwrap();
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(app.state().len(), 1);
    assert_eq!(app.state()[0].href.as_deref(), Some("local:docs"));
}
