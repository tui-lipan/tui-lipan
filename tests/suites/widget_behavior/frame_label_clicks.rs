//! Clickable and hoverable `Frame` border labels and segments.

use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::style::Rect;
use tui_lipan::{
    BorderLabels, DecorationPlacement, Edge, EdgeDecoration, FrameLabel, PointerMode, PointerShape,
    TabEdge, TabVariant, TestBackend,
};
use unicode_width::UnicodeWidthStr;

fn find_substring(frame: &tui_lipan::CapturedFrame, needle: &str) -> (u16, u16, u16) {
    let text = frame.plain_text();
    text.lines()
        .enumerate()
        .find_map(|(row, line)| {
            let byte = line.find(needle)?;
            let start = UnicodeWidthStr::width(&line[..byte]) as u16;
            let width = UnicodeWidthStr::width(needle) as u16;
            Some((start, start + width, row as u16))
        })
        .unwrap_or_else(|| panic!("expected `{needle}` in frame:\n{text}"))
}

fn send_click(backend: &mut TestBackend<impl Component>, x: u16, y: u16, mods: KeyMods) {
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend.send_mouse(MouseEvent { x, y, kind, mods }).unwrap();
    }
}

fn send_move(backend: &mut TestBackend<impl Component>, x: u16, y: u16) {
    backend
        .send_mouse(MouseEvent {
            x,
            y,
            kind: MouseKind::Moved,
            mods: KeyMods::NONE,
        })
        .unwrap();
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Event {
    RegionDown,
    RegionClick,
    MarksClick(KeyMods),
    FooterClick,
    TabChange(usize),
}

struct InteractiveFrameApp {
    tab_titles: Vec<&'static str>,
}

impl Component for InteractiveFrameApp {
    type Message = Event;
    type Properties = ();
    type State = Vec<Event>;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        Vec::new()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.set_pointer_mode(PointerMode::Interactive);
        Update::none()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.push(msg);
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let right_label = FrameLabel::empty()
            .push("1 ")
            .push(
                FrameLabel::new("Codex →2")
                    .hover_style(Style::new().underline())
                    .on_click(
                        ctx.link()
                            .callback(|ev: MouseEvent| Event::MarksClick(ev.mods)),
                    ),
            )
            .push(" · REC");

        let mut frame = Frame::new()
            .focus_style(Style::default())
            .titles(
                BorderLabels::new()
                    .left("worker")
                    .right(right_label)
                    .padding(1),
            )
            .footer(
                BorderLabels::new()
                    .center(
                        FrameLabel::new("Center")
                            .hover_style(Style::new().underline())
                            .on_click(ctx.link().callback(|_| Event::FooterClick)),
                    )
                    .padding(1),
            )
            .child(Text::new("body"));

        if !self.tab_titles.is_empty() {
            frame = frame
                .tab_titles(self.tab_titles.iter().copied())
                .active_tab(0)
                .on_tab_change(
                    ctx.link()
                        .callback(|ev: TabsEvent| Event::TabChange(ev.index)),
                );
        }

        MouseRegion::new()
            .bubble_mouse_down(true)
            .on_mouse_down(ctx.link().callback(|_| Event::RegionDown))
            .on_click(ctx.link().callback(|_| Event::RegionClick))
            .child(frame)
            .into()
    }
}

#[test]
fn segment_clicks_hover_underline_padding_and_ancestor_fallback() {
    let mut backend = TestBackend::new_with_viewport(
        InteractiveFrameApp {
            tab_titles: Vec::new(),
        },
        Rect {
            x: 0,
            y: 0,
            w: 44,
            h: 6,
        },
    );
    backend.render();

    let frame = backend.capture_frame();
    let (marks_start, marks_end, top_row) = find_substring(&frame, "Codex →2");
    let (title_start, _title_end, _) = find_substring(&frame, "worker");
    let (rec_start, _rec_end, _) = find_substring(&frame, "REC");
    let (center_start, center_end, bottom_row) = find_substring(&frame, "Center");

    // Hovering the interactive segment underlines only that segment and requests hand pointer.
    send_move(&mut backend, marks_start, top_row);
    assert_eq!(backend.pointer_shape(), Some(PointerShape::Pointer));
    let hovered = backend.capture_frame();
    for x in marks_start..marks_end {
        assert!(
            hovered.cell(x, top_row).modifiers.underline.is_some(),
            "hovered mark cell ({x}, {top_row}) should be underlined"
        );
    }
    assert!(
        hovered
            .cell(marks_start - 1, top_row)
            .modifiers
            .underline
            .is_none(),
        "separator before mark must not be underlined"
    );
    assert!(
        hovered
            .cell(marks_end, top_row)
            .modifiers
            .underline
            .is_none(),
        "space after mark must not be underlined"
    );
    assert!(
        hovered
            .cell(title_start, top_row)
            .modifiers
            .underline
            .is_none(),
        "plain left title must not be underlined"
    );

    // Moving off the segment clears underline.
    send_move(&mut backend, title_start, top_row);
    let unhovered = backend.capture_frame();
    assert!(
        unhovered
            .cell(marks_start, top_row)
            .modifiers
            .underline
            .is_none(),
        "leaving interactive segment should clear underline"
    );

    // Clicking first and last cell of the segment fires its callback with mods (and bubbles down
    // to ancestor MouseRegion, without firing ancestor MouseRegion::on_click).
    for hit_x in [marks_start, marks_end - 1] {
        backend.state_mut().clear();
        send_click(&mut backend, hit_x, top_row, KeyMods::SHIFT);
        assert_eq!(
            backend.state().as_slice(),
            &[Event::RegionDown, Event::MarksClick(KeyMods::SHIFT)],
            "clicking mark cell ({hit_x}, {top_row}) should fire segment callback"
        );
    }

    // Clicking plain left title, space before marks, REC after marks, or padding after REC must
    // not trigger MarksClick and should bubble to ancestor MouseRegion.
    for miss_x in [title_start, marks_start - 1, marks_end, rec_start] {
        backend.state_mut().clear();
        send_click(&mut backend, miss_x, top_row, KeyMods::NONE);
        assert_eq!(
            backend.state().as_slice(),
            &[Event::RegionDown, Event::RegionClick],
            "non-interactive cell ({miss_x}, {top_row}) should fall through to MouseRegion"
        );
    }

    // Pressing on the plain title and releasing on the clickable segment must not fire a click.
    backend.state_mut().clear();
    backend
        .send_mouse(MouseEvent {
            x: marks_start - 1,
            y: top_row,
            kind: MouseKind::Down(MouseButton::Left),
            mods: KeyMods::NONE,
        })
        .unwrap();
    backend
        .send_mouse(MouseEvent {
            x: marks_start,
            y: top_row,
            kind: MouseKind::Up(MouseButton::Left),
            mods: KeyMods::NONE,
        })
        .unwrap();
    assert!(
        !backend.state().contains(&Event::MarksClick(KeyMods::NONE)),
        "press outside segment + release inside segment must not fire segment click"
    );

    // Whole centered footer label is clickable and ignores surrounding padding cells.
    backend.state_mut().clear();
    send_click(&mut backend, center_start, bottom_row, KeyMods::NONE);
    assert_eq!(
        backend.state().as_slice(),
        &[Event::RegionDown, Event::FooterClick]
    );
    backend.state_mut().clear();
    send_click(&mut backend, center_start - 1, bottom_row, KeyMods::NONE);
    assert_eq!(
        backend.state().as_slice(),
        &[Event::RegionDown, Event::RegionClick],
        "padding cell before centered footer label must not fire FooterClick"
    );
    backend.state_mut().clear();
    send_click(&mut backend, center_end, bottom_row, KeyMods::NONE);
    assert_eq!(
        backend.state().as_slice(),
        &[Event::RegionDown, Event::RegionClick],
        "padding cell after centered footer label must not fire FooterClick"
    );
}

#[test]
fn truncated_labels_match_visible_cells_and_do_not_fire_hidden_segments() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum TruncMsg {
        LeftHit,
        HiddenHit,
    }

    struct TruncApp;

    impl Component for TruncApp {
        type Message = TruncMsg;
        type Properties = ();
        type State = Vec<TruncMsg>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            ctx.set_pointer_mode(PointerMode::Interactive);
            Update::none()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            // Left label has visible clickable prefix followed by a second segment that gets
            // completely truncated away in a narrow frame.
            let left = FrameLabel::empty()
                .push(
                    FrameLabel::new("AlphaBeta")
                        .on_click(ctx.link().callback(|_| TruncMsg::LeftHit)),
                )
                .push(
                    FrameLabel::new("Hidden")
                        .on_click(ctx.link().callback(|_| TruncMsg::HiddenHit)),
                );
            Frame::new()
                .titles(BorderLabels::new().left(left).right("RightSide").padding(1))
                .child(Text::new("x"))
                .into()
        }
    }

    let mut backend = TestBackend::new_with_viewport(
        TruncApp,
        Rect {
            x: 0,
            y: 0,
            w: 16,
            h: 4,
        },
    );
    backend.render();

    let frame = backend.capture_frame();
    let top_line = frame.to_lines()[0].clone();
    // Available width inside borders is 14 -> left budget is 7, with padding(1): "─Alpha…"
    let (alpha_start, alpha_end, row) = find_substring(&frame, "Alpha…");
    assert_eq!(
        row, 0,
        "expected truncated left label on top border: {top_line}"
    );

    // Clicking the visible prefix and its ellipsis triggers LeftHit, never HiddenHit.
    for x in [alpha_start, alpha_end - 1] {
        backend.state_mut().clear();
        send_click(&mut backend, x, 0, KeyMods::NONE);
        assert_eq!(
            backend.state().as_slice(),
            &[TruncMsg::LeftHit],
            "clicking visible truncated cell ({x}, 0) in `{top_line}` should fire LeftHit"
        );
    }

    // Clicking anywhere on the right label must not fire HiddenHit.
    backend.state_mut().clear();
    let (right_start, _right_end, _) = find_substring(&frame, "Right");
    send_click(&mut backend, right_start, 0, KeyMods::NONE);
    assert!(backend.state().is_empty());
}

#[test]
fn border_tabs_and_clickable_right_label_coexist_on_the_same_row() {
    let mut backend = TestBackend::new_with_viewport(
        InteractiveFrameApp {
            tab_titles: vec!["One", "Two"],
        },
        Rect {
            x: 0,
            y: 0,
            w: 44,
            h: 6,
        },
    );
    backend.render();

    let frame = backend.capture_frame();
    let (tab_x, _, row) = find_substring(&frame, "Two");
    let (marks_x, _, _) = find_substring(&frame, "Codex →2");

    send_click(&mut backend, tab_x, row, KeyMods::NONE);
    assert_eq!(
        backend.state().as_slice(),
        &[Event::RegionDown, Event::TabChange(1)]
    );

    backend.state_mut().clear();
    send_click(&mut backend, marks_x, row, KeyMods::NONE);
    assert_eq!(
        backend.state().as_slice(),
        &[Event::RegionDown, Event::MarksClick(KeyMods::NONE)]
    );
}

#[test]
fn joined_frame_border_labels_match_shifted_seam_coordinates() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum JoinMsg {
        TopSeamClick,
        RightSeamClick,
    }

    struct JoinApp;

    impl Component for JoinApp {
        type Message = JoinMsg;
        type Properties = ();
        type State = Vec<JoinMsg>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            ctx.set_pointer_mode(PointerMode::Interactive);
            Update::none()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let left_col = VStack::new()
                .child(
                    Frame::new()
                        .join_frame(true)
                        .title("Top")
                        .child(Text::new("a")),
                )
                .child(
                    Frame::new()
                        .join_frame(true)
                        .titles(
                            BorderLabels::new()
                                .left(
                                    FrameLabel::new("JoinedTop")
                                        .hover_style(Style::new().underline())
                                        .on_click(ctx.link().callback(|_| JoinMsg::TopSeamClick)),
                                )
                                .padding(1),
                        )
                        .child(Text::new("b")),
                );
            let right_col = Frame::new()
                .join_frame(true)
                .titles(
                    BorderLabels::new()
                        .left(
                            FrameLabel::new("JoinedLeft")
                                .hover_style(Style::new().underline())
                                .on_click(ctx.link().callback(|_| JoinMsg::RightSeamClick)),
                        )
                        .padding(1),
                )
                .child(Text::new("c"));

            HStack::new().child(left_col).child(right_col).into()
        }
    }

    let mut backend = TestBackend::new_with_viewport(
        JoinApp,
        Rect {
            x: 0,
            y: 0,
            w: 36,
            h: 8,
        },
    );
    backend.render();

    let frame = backend.capture_frame();
    let (top_start, _, top_row) = find_substring(&frame, "Top");
    let (jt_start, jt_end, jt_row) = find_substring(&frame, "JoinedTop");
    let (jl_start, jl_end, jl_row) = find_substring(&frame, "JoinedLeft");

    // Plain label does not request hand pointer; clickable joined label does.
    send_move(&mut backend, top_start, top_row);
    assert_eq!(backend.pointer_shape(), None);

    // Hover and click on the vertically joined top seam (one row above the bottom frame's rect).
    send_move(&mut backend, jt_start, jt_row);
    assert_eq!(backend.pointer_shape(), Some(PointerShape::Pointer));
    assert!(
        backend
            .capture_frame()
            .cell(jt_start, jt_row)
            .modifiers
            .underline
            .is_some(),
        "joined top-seam label should underline on hover"
    );
    for x in [jt_start, jt_end - 1] {
        backend.state_mut().clear();
        send_click(&mut backend, x, jt_row, KeyMods::NONE);
        assert_eq!(backend.state().as_slice(), &[JoinMsg::TopSeamClick]);
    }

    // Hover and click on the horizontally joined left-shifted header label.
    send_move(&mut backend, jl_start, jl_row);
    assert!(
        backend
            .capture_frame()
            .cell(jl_start, jl_row)
            .modifiers
            .underline
            .is_some(),
        "joined left-seam label should underline on hover"
    );
    for x in [jl_start, jl_end - 1] {
        backend.state_mut().clear();
        send_click(&mut backend, x, jl_row, KeyMods::NONE);
        assert_eq!(backend.state().as_slice(), &[JoinMsg::RightSeamClick]);
    }
}

#[test]
fn compact_frame_bottom_edge_tabs_do_not_intercept_visible_labels() {
    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Msg {
        Action,
        Close,
        CompactTab(usize),
        DecoratedLabel,
        DecoratedTab(usize),
    }

    struct App;

    impl Component for App {
        type Message = Msg;
        type Properties = ();
        type State = Vec<Msg>;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            Vec::new()
        }

        fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(msg);
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let compact = Frame::new()
                .compact(true)
                .height(Length::Px(1))
                .tab_edge(TabEdge::Bottom)
                .tab_titles(["Alpha", "Beta", "GammaLong"])
                .active_tab(1)
                .tab_variant(TabVariant::Minimal)
                .on_tab_change(
                    ctx.link()
                        .callback(|ev: TabsEvent| Msg::CompactTab(ev.index)),
                )
                .titles(
                    BorderLabels::new()
                        .left(
                            FrameLabel::new("Action")
                                .on_click(ctx.link().callback(|_| Msg::Action)),
                        )
                        .padding(1),
                )
                .footer(
                    BorderLabels::new()
                        .right(
                            FrameLabel::new("Close").on_click(ctx.link().callback(|_| Msg::Close)),
                        )
                        .padding(1),
                );

            let decorated = Frame::new()
                .height(Length::Px(5))
                .decoration(
                    EdgeDecoration::new(Edge::Top)
                        .placement(DecorationPlacement::Outside)
                        .thickness(1),
                )
                .decoration(
                    EdgeDecoration::new(Edge::Left)
                        .placement(DecorationPlacement::Outside)
                        .thickness(2),
                )
                .tab_titles(["First", "Second"])
                .tab_variant(TabVariant::Minimal)
                .on_tab_change(
                    ctx.link()
                        .callback(|ev: TabsEvent| Msg::DecoratedTab(ev.index)),
                )
                .titles(
                    BorderLabels::new()
                        .left(
                            FrameLabel::new("Info")
                                .on_click(ctx.link().callback(|_| Msg::DecoratedLabel)),
                        )
                        .padding(1),
                )
                .child(Text::new("body"));

            VStack::new().child(compact).child(decorated).into()
        }
    }

    let mut backend = TestBackend::new_with_viewport(
        App,
        Rect {
            x: 0,
            y: 0,
            w: 32,
            h: 6,
        },
    );
    backend.render();

    let frame = backend.capture_frame();
    let (action_x, _, compact_row) = find_substring(&frame, "Action");
    let (alpha_x, _, alpha_row) = find_substring(&frame, "Alpha");
    let (close_x, _, close_row) = find_substring(&frame, "Close");
    assert_eq!(alpha_row, compact_row);
    assert_eq!(close_row, compact_row);

    // Compact frame with TabEdge::Bottom renders tabs alongside header labels and overlays
    // footer.right; clicking visible labels must fire their callbacks rather than a tab.
    send_click(&mut backend, action_x, compact_row, KeyMods::NONE);
    assert_eq!(backend.state().as_slice(), &[Msg::Action]);

    backend.state_mut().clear();
    send_click(&mut backend, alpha_x, compact_row, KeyMods::NONE);
    assert_eq!(backend.state().as_slice(), &[Msg::CompactTab(0)]);

    backend.state_mut().clear();
    send_click(&mut backend, close_x, compact_row, KeyMods::NONE);
    assert_eq!(backend.state().as_slice(), &[Msg::Close]);

    // Outside decorations shift frame_rect away from node.rect; border tabs and interactive
    // labels must both hit-test at their rendered positions.
    let (info_x, _, dec_row) = find_substring(&frame, "Info");
    let (second_x, _, second_row) = find_substring(&frame, "Second");
    assert_eq!(second_row, dec_row);

    backend.state_mut().clear();
    send_click(&mut backend, info_x, dec_row, KeyMods::NONE);
    assert_eq!(backend.state().as_slice(), &[Msg::DecoratedLabel]);

    backend.state_mut().clear();
    send_click(&mut backend, second_x, dec_row, KeyMods::NONE);
    assert_eq!(backend.state().as_slice(), &[Msg::DecoratedTab(1)]);
}
