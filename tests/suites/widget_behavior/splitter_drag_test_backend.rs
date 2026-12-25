use tui_lipan::TestBackend;
use tui_lipan::core::event::{MouseButton, MouseEvent, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{PointerMode, PointerShape, SplitterHandleMode, SplitterPaneLimits};

struct BorderSplitter;

struct JunctionSplitters {
    inner_on_right: bool,
}

#[derive(Clone)]
enum Msg {
    Resizing(SplitterResizeEvent),
    Resized(SplitterResizeEvent),
}

#[derive(Default)]
struct ResizeState {
    live_events: usize,
    commits: usize,
}

impl Component for BorderSplitter {
    type State = ResizeState;
    type Message = Msg;
    type Properties = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        ResizeState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Resizing(event) => {
                assert_eq!(event.weights.len(), 2);
                ctx.state.live_events += 1;
            }
            Msg::Resized(event) => {
                assert_eq!(event.weights.len(), 2);
                ctx.state.commits += 1;
            }
        }
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Splitter::vertical()
            .handle_mode(SplitterHandleMode::Border)
            .weights(vec![0.5, 0.5])
            .on_resize_live(ctx.link().callback(Msg::Resizing))
            .on_resize(ctx.link().callback(Msg::Resized))
            .child(Frame::new().border(true).child(Text::new("left")))
            .child(Frame::new().border(true).child(Text::new("right")))
            .into()
    }
}

impl Component for JunctionSplitters {
    type State = ();
    type Message = ();
    type Properties = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}

    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _ctx: &Context<Self>) -> Element {
        let inner: Element = Splitter::horizontal()
            .weights(vec![0.5, 0.5])
            .child(Spacer::new())
            .child(Spacer::new())
            .into();
        let outer = Splitter::vertical().weights(vec![0.5, 0.5]);
        if self.inner_on_right {
            outer.child(Spacer::new()).child(inner).into()
        } else {
            outer.child(inner).child(Spacer::new()).into()
        }
    }
}

fn mouse(x: u16, y: u16, kind: MouseKind) -> MouseEvent {
    MouseEvent {
        x,
        y,
        kind,
        mods: KeyMods::NONE,
    }
}

#[test]
fn border_riding_splitter_drag_works_through_child_hit_and_test_backend() {
    let mut backend = TestBackend::new(BorderSplitter);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 20,
        h: 5,
    });
    backend.render();

    assert!(
        backend
            .send_mouse(mouse(9, 2, MouseKind::Down(MouseButton::Left)))
            .unwrap()
    );
    assert!(
        backend
            .send_mouse(mouse(12, 2, MouseKind::Drag(MouseButton::Left)))
            .unwrap()
    );
    backend.render();

    assert_eq!(backend.state().live_events, 1);
    assert_eq!(backend.state().commits, 0);

    let frame = backend.capture_frame();
    assert_eq!(frame.cell(12, 2).symbol, "│");
    assert!(
        backend
            .send_mouse(mouse(12, 2, MouseKind::Up(MouseButton::Left)))
            .unwrap()
    );
    assert_eq!(backend.state().commits, 1);
}

struct ResponsiveSplit;

impl Component for ResponsiveSplit {
    type State = Vec<f32>;
    type Message = SplitterResizeEvent;
    type Properties = ();

    fn create_state(&self, _: &()) -> Self::State {
        Vec::new()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = msg.weights;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let split = Splitter::vertical()
            .weights(ctx.state.clone())
            .handle_size(2)
            .pane_limits(vec![SplitterPaneLimits::max_size(19)])
            .on_resize_live(ctx.link().callback(|event| event));
        let content = split.pane_rects(ctx.viewport(), 2)[1];
        let size = Breakpoint::for_width(content.w, 22, 26);
        split
            .child(Spacer::new())
            .child(
                Frame::new()
                    .child(Text::new(format!("{size:?}")))
                    .key("content"),
            )
            .into()
    }
}

#[test]
fn pane_breakpoint_follows_limits_live_drags_and_viewport_changes() {
    let mut backend = TestBackend::new(ResponsiveSplit);
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 43,
        h: 5,
    };
    let check = |backend: &mut TestBackend<ResponsiveSplit>, x, w, label| {
        backend.render();
        assert_eq!(
            backend.rect_of_key(&Key::from("content")),
            Some(Rect { x, w, ..viewport })
        );
        assert!(backend.capture_frame().plain_text().contains(label));
    };
    backend.set_viewport(viewport);
    // The sidebar hits its ceiling and the two-column gutter leaves 22 columns.
    check(&mut backend, 21, 22, "Medium");
    backend
        .send_mouse(mouse(19, 2, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    backend
        .send_mouse(mouse(15, 2, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    check(&mut backend, 17, 26, "Large");
    backend
        .send_mouse(mouse(15, 2, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    backend.set_viewport(Rect { w: 33, ..viewport });
    check(&mut backend, 13, 20, "Small");
}

#[test]
fn pane_rects_match_rendered_panes_across_full_reconciliations() {
    struct ThreePanes(Splitter);

    impl Component for ThreePanes {
        type State = ();
        type Message = Option<SplitterResizeEvent>;
        type Properties = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, msg: Self::Message, _: &mut Context<Self>) -> Update {
            if let Some(event) = msg {
                self.0 = self.0.clone().weights(event.weights);
            }
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            self.0
                .clone()
                .on_resize_live(ctx.link().callback(Some))
                .child(Frame::new().key("left"))
                .child(Frame::new().key("center"))
                .child(Frame::new().key("right"))
                .into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 102,
        h: 5,
    };
    let split = Splitter::vertical().weights([1.0, 10.0, 1.0]);
    let preview = split.pane_rects(viewport, 3);
    assert_eq!(preview.iter().map(|r| r.w).collect::<Vec<_>>(), [8, 84, 8]);

    let mut backend = TestBackend::new_with_viewport(ThreePanes(split), viewport);
    let rendered = |backend: &TestBackend<ThreePanes>| {
        ["left", "center", "right"].map(|key| backend.rect_of_key(&Key::from(key)).unwrap())
    };
    assert_eq!(rendered(&backend).as_slice(), preview);
    for pass in 1..=3 {
        assert!(backend.dispatch(None).unwrap());
        assert_eq!(
            rendered(&backend).as_slice(),
            preview,
            "reconciliation {pass}"
        );
    }

    // Only an explicit reset should replace the retained split.
    let reset = Splitter::vertical().weights([6.0, 27.0, 3.0]);
    backend.component_mut().0 = reset.clone();
    backend.dispatch(None).unwrap();
    assert_eq!(rendered(&backend).as_slice(), preview);
    let new_preview = reset.pane_rects(viewport, 3);
    backend.component_mut().0 = reset.weights_nonce(1);
    backend.dispatch(None).unwrap();
    assert_eq!(rendered(&backend).as_slice(), new_preview);

    // Drag to 3:30:3 and feed the normalized callback weights back into the
    // builder. At 102 columns the same rounding tie is visible again.
    backend.set_viewport(Rect { w: 38, ..viewport });
    backend.render();
    for (x, kind) in [
        (6, MouseKind::Down(MouseButton::Left)),
        (3, MouseKind::Drag(MouseButton::Left)),
        (3, MouseKind::Up(MouseButton::Left)),
    ] {
        backend.send_mouse(mouse(x, 2, kind)).unwrap();
    }
    backend.set_viewport(viewport);
    backend.render();
    assert_eq!(rendered(&backend).as_slice(), preview);
    assert_eq!(backend.component().0.pane_rects(viewport, 3), preview);
}

#[test]
fn weight_override_during_drag_applies_once_on_release() {
    struct ControlledSplit;

    impl Component for ControlledSplit {
        type State = Splitter;
        type Message = Splitter;
        type Properties = ();

        fn create_state(&self, _: &()) -> Splitter {
            Splitter::vertical()
        }

        fn update(&mut self, split: Splitter, ctx: &mut Context<Self>) -> Update {
            ctx.state = split;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            ctx.state
                .clone()
                .child(Frame::new().key("left"))
                .child(Frame::new())
                .into()
        }
    }

    let viewport = Rect {
        x: 0,
        y: 0,
        w: 41,
        h: 5,
    };
    let mut backend = TestBackend::new_with_viewport(ControlledSplit, viewport);
    let left =
        |backend: &TestBackend<ControlledSplit>| backend.rect_of_key(&Key::from("left")).unwrap();
    let down = MouseKind::Down(MouseButton::Left);
    let drag = MouseKind::Drag(MouseButton::Left);
    let up = MouseKind::Up(MouseButton::Left);
    backend.send_mouse(mouse(20, 2, down)).unwrap();
    backend.send_mouse(mouse(24, 2, drag)).unwrap();

    let reset = Splitter::vertical().weights([1.0, 3.0]).weights_nonce(1);
    let preview = reset.pane_rects(viewport, 2)[0];
    assert_eq!(preview.w, 10);
    backend.dispatch(reset).unwrap();
    assert_eq!(left(&backend).w, 24);
    backend.send_mouse(mouse(26, 2, drag)).unwrap();
    assert_eq!(left(&backend).w, 26);
    backend.send_mouse(mouse(26, 2, up)).unwrap();
    assert_eq!(left(&backend), preview);

    // Keeping the same nonce must not undo the next drag.
    backend.send_mouse(mouse(10, 2, down)).unwrap();
    backend.send_mouse(mouse(14, 2, drag)).unwrap();
    backend.send_mouse(mouse(14, 2, up)).unwrap();
    assert_eq!(left(&backend).w, 14);
}

/// A sidebar-shaped split: the leading pane is bounded, the trailing one takes
/// whatever is left.
struct LimitedSplitter;

impl Component for LimitedSplitter {
    type State = Vec<f32>;
    type Message = SplitterResizeEvent;
    type Properties = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        Vec::new()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = msg.weights;
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Splitter::vertical()
            .weights(vec![10.0, 29.0])
            .pane_limits(vec![
                SplitterPaneLimits::range(5, 15),
                SplitterPaneLimits::UNBOUNDED,
            ])
            .on_resize(ctx.link().callback(|event| event))
            .child(Spacer::new())
            .child(Spacer::new())
            .into()
    }
}

fn drag_handle(backend: &mut TestBackend<LimitedSplitter>, from: u16, to: u16) {
    assert!(
        backend
            .send_mouse(mouse(from, 2, MouseKind::Down(MouseButton::Left)))
            .unwrap()
    );
    backend
        .send_mouse(mouse(to, 2, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    backend.render();
    backend
        .send_mouse(mouse(to, 2, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    backend.render();
}

/// Dragging a bounded pane past its limits stops at them, and the split still
/// covers the splitter: no gap opens beside the pane that stopped.
#[test]
fn pane_limits_stop_the_drag_at_the_bound() {
    let handle_column = |backend: &TestBackend<LimitedSplitter>| {
        let frame = backend.capture_frame();
        (0..40)
            .find(|x| frame.cell(*x, 2).symbol == "│")
            .expect("splitter handle")
    };

    let mut backend = TestBackend::new(LimitedSplitter);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 5,
    });
    backend.render();
    assert_eq!(handle_column(&backend), 10);

    // Past the ceiling: the handle stops at 15 columns, not at the pointer.
    drag_handle(&mut backend, 10, 30);
    assert_eq!(handle_column(&backend), 15);
    // 39 columns of panes with the handle taking the fortieth.
    assert_eq!(backend.state()[0], 15.0 / 39.0);

    // And past the floor, from the other side.
    drag_handle(&mut backend, 15, 1);
    assert_eq!(handle_column(&backend), 5);
    assert_eq!(backend.state()[0], 5.0 / 39.0);
}

/// The handle follows the pointer on every move, including a move back to where the drag began.
/// Measuring a move against the drag's starting sizes made that one look like no change, so the
/// handle skipped its starting position: a run of single-cell moves came out 1, 1, then 2.
#[test]
fn a_handle_dragged_back_to_where_it_started_follows_the_pointer() {
    let handle_column = |backend: &TestBackend<LimitedSplitter>| {
        let frame = backend.capture_frame();
        (0..40)
            .find(|x| frame.cell(*x, 2).symbol == "│")
            .expect("splitter handle")
    };
    let mut backend = TestBackend::new(LimitedSplitter);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 5,
    });
    backend.render();
    assert_eq!(handle_column(&backend), 10);

    backend
        .send_mouse(mouse(10, 2, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    for column in [12, 11, 10, 9, 10, 11] {
        backend
            .send_mouse(mouse(column, 2, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        backend.render();
        assert_eq!(handle_column(&backend), column, "pointer at {column}");
    }
    // Releasing on the starting column commits that column, not the one before it.
    backend
        .send_mouse(mouse(10, 2, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    backend
        .send_mouse(mouse(10, 2, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    backend.render();
    assert_eq!(handle_column(&backend), 10);
    assert_eq!(backend.state()[0], 10.0 / 39.0);

    // A drag starting at a limit returns to it when the pointer overshoots: the clamped size equals
    // the starting one, and the handle still has to get back there.
    drag_handle(&mut backend, 10, 15);
    assert_eq!(handle_column(&backend), 15);
    backend
        .send_mouse(mouse(15, 2, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    for (pointer, expected) in [(13, 13), (20, 15), (14, 14)] {
        backend
            .send_mouse(mouse(pointer, 2, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        backend.render();
        assert_eq!(handle_column(&backend), expected, "pointer at {pointer}");
    }
    backend
        .send_mouse(mouse(14, 2, MouseKind::Up(MouseButton::Left)))
        .unwrap();
}

#[test]
fn touching_nested_splitters_render_directional_tees() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 21,
        h: 9,
    };

    let mut left = TestBackend::new(JunctionSplitters {
        inner_on_right: false,
    });
    left.set_viewport(viewport);
    left.render();
    assert_eq!(left.capture_frame().cell(10, 4).symbol, "┤");

    let mut right = TestBackend::new(JunctionSplitters {
        inner_on_right: true,
    });
    right.set_viewport(viewport);
    right.render();
    assert_eq!(right.capture_frame().cell(10, 4).symbol, "├");
}

struct FocusSplitter {
    horizontal: bool,
    border: bool,
}

impl Component for FocusSplitter {
    type State = ();
    type Message = ();
    type Properties = ();

    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        let splitter = if self.horizontal {
            Splitter::horizontal()
        } else {
            Splitter::vertical()
        };
        splitter
            .handle_mode(if self.border {
                SplitterHandleMode::Border
            } else {
                SplitterHandleMode::Gutter
            })
            .child(
                Frame::new()
                    .border(self.border)
                    .child(Input::new("first").key("first")),
            )
            .child(
                Frame::new()
                    .border(self.border)
                    .child(Input::new("second").key("second")),
            )
            .into()
    }
}

#[test]
fn splitter_handle_preserves_focus_and_content_clicks_still_focus() {
    for horizontal in [false, true] {
        for border in [false, true] {
            let mut backend = TestBackend::new(FocusSplitter { horizontal, border });
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 21,
                h: 11,
            });
            backend.render();
            backend.focus_next();
            backend.focus_next();
            assert_eq!(backend.focused_key().unwrap().as_ref(), "second");
            let (x, y, to_x, to_y) = if horizontal {
                (10, 5, 10, 7)
            } else {
                (10, 5, 12, 5)
            };
            for (x, y, kind) in [
                (x, y, MouseKind::Down(MouseButton::Left)),
                (to_x, to_y, MouseKind::Drag(MouseButton::Left)),
                (to_x, to_y, MouseKind::Up(MouseButton::Left)),
            ] {
                backend.send_mouse(mouse(x, y, kind)).unwrap();
                assert_eq!(
                    backend.focused_key().unwrap().as_ref(),
                    "second",
                    "horizontal={horizontal}, border={border}, {kind:?}"
                );
            }
            for kind in [
                MouseKind::Down(MouseButton::Left),
                MouseKind::Up(MouseButton::Left),
            ] {
                backend
                    .send_mouse(mouse(2, u16::from(border) + 1, kind))
                    .unwrap();
            }
            assert_eq!(backend.focused_key().unwrap().as_ref(), "first");
        }
    }
}

struct PointerSplitter {
    horizontal: bool,
    border: bool,
    hover: Option<PointerShape>,
    active: Option<PointerShape>,
}

impl Component for PointerSplitter {
    type State = bool;
    type Message = bool;
    type Properties = ();
    fn create_state(&self, _: &()) -> bool {
        true
    }
    fn update(&mut self, visible: bool, ctx: &mut Context<Self>) -> Update {
        ctx.state = visible;
        Update::full()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        if !ctx.state {
            return Text::new("replacement")
                .width(Length::Flex(1))
                .height(Length::Flex(1))
                .pointer_shape(PointerShape::Help);
        }
        let mut splitter = if self.horizontal {
            Splitter::horizontal()
        } else {
            Splitter::vertical()
        };
        splitter = splitter.handle_mode(if self.border {
            SplitterHandleMode::Border
        } else {
            SplitterHandleMode::Gutter
        });
        if let Some(shape) = self.hover {
            splitter = splitter.handle_pointer_shape(shape);
        }
        if let Some(shape) = self.active {
            splitter = splitter.handle_active_pointer_shape(shape);
        }
        let child = || {
            Frame::new().border(self.border).child(
                Text::new("pane")
                    .width(Length::Flex(1))
                    .height(Length::Flex(1))
                    .pointer_shape(PointerShape::Text),
            )
        };
        splitter.child(child()).child(child()).into()
    }
}

fn pointer_backend(
    horizontal: bool,
    border: bool,
    hover: Option<PointerShape>,
    active: Option<PointerShape>,
) -> TestBackend<PointerSplitter> {
    let mut backend = TestBackend::new(PointerSplitter {
        horizontal,
        border,
        hover,
        active,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 21,
        h: 11,
    });
    backend.render();
    backend
}

#[test]
fn splitter_handle_pointers_are_opt_in_and_exclude_child_content() {
    for horizontal in [false, true] {
        for border in [false, true] {
            let shape = if horizontal {
                PointerShape::NsResize
            } else {
                PointerShape::EwResize
            };
            let default = pointer_backend(horizontal, border, None, None);
            assert_eq!(default.pointer_shape_at(10, 5), None);
            let opted_in = pointer_backend(horizontal, border, Some(shape), None);
            assert_eq!(opted_in.pointer_shape_at(10, 5), Some(shape));
            assert_eq!(opted_in.pointer_shape_at(1, 1), Some(PointerShape::Text));
        }
    }
}

#[test]
fn splitter_drag_retains_active_pointer_across_children_and_releases_it() {
    for horizontal in [false, true] {
        for border in [false, true] {
            for active in [None, Some(PointerShape::Grabbing)] {
                let hover = if horizontal {
                    PointerShape::NsResize
                } else {
                    PointerShape::EwResize
                };
                let mut backend = pointer_backend(horizontal, border, Some(hover), active);
                backend.send_mouse(mouse(10, 5, MouseKind::Moved)).unwrap();
                assert_eq!(backend.pointer_shape(), Some(hover));
                backend
                    .send_mouse(mouse(10, 5, MouseKind::Down(MouseButton::Left)))
                    .unwrap();
                backend
                    .send_mouse(mouse(1, 1, MouseKind::Drag(MouseButton::Left)))
                    .unwrap();
                backend.render();
                assert_eq!(backend.pointer_shape(), active.or(Some(hover)));
                backend
                    .send_mouse(mouse(1, 1, MouseKind::Up(MouseButton::Left)))
                    .unwrap();
                assert_eq!(backend.pointer_shape(), Some(PointerShape::Text));
            }
        }
    }
}

/// The pointer outruns the handle between a drag event and the next layout, so it spends those
/// moments over a pane. The pane's pointer must not show through, configured shape or not.
#[test]
fn splitter_drag_does_not_show_the_pointer_of_the_pane_it_crosses() {
    let grabbing = Some(PointerShape::Grabbing);
    let resize = Some(PointerShape::EwResize);
    for (hover, active, held) in [
        (None, None, None),
        (resize, None, resize),
        (None, grabbing, grabbing),
    ] {
        let case = format!("hover {hover:?} active {active:?}");
        let mut backend = pointer_backend(false, false, hover, active);
        backend
            .send_mouse(mouse(10, 5, MouseKind::Down(MouseButton::Left)))
            .unwrap();
        for x in [11, 12, 13, 12, 11, 10, 9, 8] {
            backend
                .send_mouse(mouse(x, 5, MouseKind::Drag(MouseButton::Left)))
                .unwrap();
            assert_eq!(
                backend.pointer_shape(),
                held,
                "{case}: at {x} before layout"
            );
            backend.render();
            assert_eq!(backend.pointer_shape(), held, "{case}: at {x} after layout");
        }
        backend
            .send_mouse(mouse(1, 1, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        backend.render();
        assert_eq!(backend.pointer_shape(), held, "{case}: far over a pane");
        backend
            .send_mouse(mouse(1, 1, MouseKind::Up(MouseButton::Left)))
            .unwrap();
        assert_eq!(
            backend.pointer_shape(),
            Some(PointerShape::Text),
            "{case}: the release returns the pointer to the hovered pane"
        );
    }
}

#[test]
fn splitter_pointer_capture_handles_active_only_focus_loss_and_removal() {
    let mut backend = pointer_backend(false, false, None, Some(PointerShape::Grabbing));
    backend.send_mouse(mouse(10, 5, MouseKind::Moved)).unwrap();
    assert_eq!(backend.pointer_shape(), None);
    backend
        .send_mouse(mouse(10, 5, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    assert_eq!(backend.pointer_shape(), Some(PointerShape::Grabbing));
    backend.set_window_focused(false).unwrap();
    assert_eq!(backend.pointer_shape(), None);

    let mut backend = pointer_backend(
        false,
        false,
        Some(PointerShape::EwResize),
        Some(PointerShape::Grabbing),
    );
    backend
        .send_mouse(mouse(10, 5, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    backend.update_level(false).unwrap();
    backend.render();
    assert_eq!(backend.pointer_shape(), Some(PointerShape::Help));
}

#[test]
fn interactive_splitter_pointers_follow_the_handle_axis_during_hover_and_drag() {
    struct InteractiveSplitter(bool);
    impl Component for InteractiveSplitter {
        type State = ();
        type Message = ();
        type Properties = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            ctx.set_pointer_mode(PointerMode::Interactive);
            Update::none()
        }
        fn view(&self, _ctx: &Context<Self>) -> Element {
            let splitter = if self.0 {
                Splitter::horizontal()
            } else {
                Splitter::vertical()
            };
            splitter
                .child(Text::new("one"))
                .child(Text::new("two"))
                .into()
        }
    }
    for horizontal in [false, true] {
        let expected = if horizontal {
            PointerShape::NsResize
        } else {
            PointerShape::EwResize
        };
        let mut backend = TestBackend::new(InteractiveSplitter(horizontal));
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 21,
            h: 11,
        });
        backend.render();
        backend.send_mouse(mouse(10, 5, MouseKind::Moved)).unwrap();
        assert_eq!(backend.pointer_shape(), Some(expected));
        backend
            .send_mouse(mouse(10, 5, MouseKind::Down(MouseButton::Left)))
            .unwrap();
        backend
            .send_mouse(mouse(1, 1, MouseKind::Drag(MouseButton::Left)))
            .unwrap();
        assert_eq!(backend.pointer_shape(), Some(expected));
        backend
            .send_mouse(mouse(1, 1, MouseKind::Up(MouseButton::Left)))
            .unwrap();
        assert_eq!(backend.pointer_shape(), None);
    }
}

struct MarkedLines;

impl Component for MarkedLines {
    type State = ();
    type Message = ();
    type Properties = ();

    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        Splitter::vertical()
            .weights(vec![0.5, 0.5])
            .child(Spacer::new())
            .child(
                DocumentView::new("context\nabcdefghijklm\nend")
                    .line_bar(|n, _| (n == 1).then_some(Color::Green))
                    .wrap(true)
                    .border(false)
                    .scrollbar(false),
            )
            .into()
    }
}

#[test]
fn line_bar_shares_the_seam_without_moving_text_or_stealing_resize() {
    let mut backend = TestBackend::new(MarkedLines);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 21,
        h: 6,
    });
    backend.render();
    let f = backend.capture_frame();
    assert_eq!(f.cell(10, 0).symbol, "│", "{}", f.plain_text());
    assert_eq!(f.cell(10, 1).symbol, "┃", "{}", f.plain_text());
    assert_eq!(f.cell(11, 1).symbol, "a");
    assert_eq!(f.cell(10, 2).symbol, "┃");
    assert_eq!(f.cell(10, 3).symbol, "│");
    backend.send_mouse(mouse(10, 1, MouseKind::Moved)).unwrap();
    backend.render();
    assert_eq!(backend.capture_frame().cell(10, 1).symbol, "│");
    backend
        .send_mouse(mouse(10, 1, MouseKind::Down(MouseButton::Left)))
        .unwrap();
    backend
        .send_mouse(mouse(6, 1, MouseKind::Drag(MouseButton::Left)))
        .unwrap();
    backend
        .send_mouse(mouse(6, 1, MouseKind::Up(MouseButton::Left)))
        .unwrap();
    backend.send_mouse(mouse(0, 0, MouseKind::Moved)).unwrap();
    backend.render();
    let f = backend.capture_frame();
    assert_eq!(f.cell(6, 1).symbol, "┃", "{}", f.plain_text());
    assert_eq!(f.cell(6, 2).symbol, "│");
    assert_eq!(f.cell(7, 2).symbol, "e");
}
