//! `Scrollbar` scrolls a `ScrollView` that lives elsewhere in the tree.
use tui_lipan::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{ScrollAxis, TestBackend};

const WIDTH: u16 = 12;
const HEIGHT: u16 = 10;

struct View(fn() -> Element);

impl Component for View {
    type Message = ();
    type Properties = ();
    type State = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        (self.0)()
    }
}

fn rows(prefix: &str, count: usize) -> Element {
    let rows = (0..count).map(|row| Text::new(format!("{prefix}{row}")).into());
    ScrollView::new().children(rows).into()
}

fn beside() -> Element {
    HStack::new()
        .child(rows("r", 40).key("log"))
        .child(Scrollbar::new("log"))
        .into()
}

fn backend(view: fn() -> Element) -> TestBackend<View> {
    let mut backend = TestBackend::new(View(view));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: WIDTH,
        h: HEIGHT,
    });
    backend.render();
    backend
}

fn mouse(backend: &mut TestBackend<View>, kind: MouseKind, x: u16, y: u16) {
    backend
        .send_mouse(MouseEvent {
            x,
            y,
            kind,
            mods: KeyMods::default(),
        })
        .unwrap();
    backend.render();
}

/// The text of `row`, without the scrollbar column.
fn text(backend: &mut TestBackend<View>, row: u16) -> String {
    let frame = backend.capture_frame();
    let cells = frame.row(row).iter().take(usize::from(WIDTH) - 1);
    let text: String = cells.map(|cell| cell.symbol.as_str()).collect();
    text.trim_end().to_owned()
}

fn symbol(backend: &mut TestBackend<View>, x: u16, y: u16) -> String {
    backend.capture_frame().row(y)[usize::from(x)]
        .symbol
        .clone()
}

#[test]
fn dragging_scrolls_the_linked_view() {
    let mut backend = backend(beside);
    let x = WIDTH - 1;
    assert_eq!(text(&mut backend, 0), "r0");
    assert_ne!(symbol(&mut backend, x, 0), " ");
    assert_eq!(symbol(&mut backend, x, HEIGHT - 1), " ");

    mouse(&mut backend, MouseKind::Down(MouseButton::Left), x, 0);
    mouse(
        &mut backend,
        MouseKind::Drag(MouseButton::Left),
        x,
        HEIGHT - 1,
    );
    assert_eq!(text(&mut backend, HEIGHT - 1), "r39");
    assert_eq!(symbol(&mut backend, x, 0), " ");
    assert_ne!(symbol(&mut backend, x, HEIGHT - 1), " ");

    mouse(&mut backend, MouseKind::Drag(MouseButton::Left), x, 0);
    mouse(&mut backend, MouseKind::Up(MouseButton::Left), x, 0);
    assert_eq!(text(&mut backend, 0), "r0");
}

#[test]
fn wheel_over_the_scrollbar_scrolls_the_linked_view() {
    let mut backend = backend(beside);
    mouse(&mut backend, MouseKind::ScrollDown, WIDTH - 1, 5);
    assert_ne!(text(&mut backend, 0), "r0");
}

#[test]
fn it_paints_nothing_without_overflow_or_target() {
    fn fits() -> Element {
        HStack::new()
            .child(rows("r", 3).key("log"))
            .child(Scrollbar::new("log"))
            .into()
    }
    fn missing() -> Element {
        HStack::new()
            .child(rows("r", 40).key("other"))
            .child(Scrollbar::new("log"))
            .into()
    }
    for view in [fits as fn() -> Element, missing] {
        let mut backend = backend(view);
        mouse(
            &mut backend,
            MouseKind::Down(MouseButton::Left),
            WIDTH - 1,
            5,
        );
        assert_eq!(text(&mut backend, 0), "r0");
        for row in 0..HEIGHT {
            assert_eq!(symbol(&mut backend, WIDTH - 1, row), " ");
        }
    }
}

#[test]
fn a_shared_key_links_to_the_nearest_view() {
    fn panes() -> Element {
        let pane = |prefix| {
            HStack::new()
                .child(rows(prefix, 40).key("log"))
                .child(Scrollbar::new("log"))
        };
        VStack::new().child(pane("a")).child(pane("b")).into()
    }
    let mut backend = backend(panes);
    mouse(&mut backend, MouseKind::ScrollDown, WIDTH - 1, 7);
    assert_eq!(text(&mut backend, 0), "a0");
    assert_ne!(text(&mut backend, 5), "b0");
}

#[test]
fn horizontal_scrollbars_scroll_sideways() {
    fn wide() -> Element {
        let view: Element = ScrollView::new()
            .axis(ScrollAxis::Both)
            .child(Text::new("abcdefghijklmnopqrstuvwxyz").width(Length::Px(26)))
            .into();
        VStack::new()
            .child(view.key("wide"))
            .child(Scrollbar::new("wide").orientation(Orientation::Horizontal))
            .into()
    }
    let mut backend = backend(wide);
    assert!(text(&mut backend, 0).starts_with('a'));
    mouse(
        &mut backend,
        MouseKind::Down(MouseButton::Left),
        0,
        HEIGHT - 1,
    );
    mouse(
        &mut backend,
        MouseKind::Drag(MouseButton::Left),
        WIDTH - 1,
        HEIGHT - 1,
    );
    assert_eq!(symbol(&mut backend, WIDTH - 1, 0), "z");
}

#[test]
fn a_sibling_view_is_nearer_than_a_nested_one() {
    fn nested() -> Element {
        VStack::new()
            .child(VStack::new().child(VStack::new().child(rows("a", 40).key("log"))))
            .child(rows("b", 40).key("log"))
            .child(Scrollbar::new("log").height(Length::Px(2)))
            .into()
    }
    let mut backend = backend(nested);
    assert_eq!(text(&mut backend, 4), "b0");
    mouse(&mut backend, MouseKind::ScrollDown, 0, HEIGHT - 2);
    assert_eq!(text(&mut backend, 0), "a0");
    assert_ne!(text(&mut backend, 4), "b0");
}

#[test]
fn it_leaves_an_axis_the_view_does_not_scroll() {
    fn sideways() -> Element {
        let rows = (0..40).map(|row| Text::new(format!("r{row}")).into());
        let view: Element = ScrollView::new()
            .axis(ScrollAxis::Horizontal)
            .children(rows)
            .into();
        HStack::new()
            .child(view.key("log"))
            .child(Scrollbar::new("log"))
            .into()
    }
    let mut backend = backend(sideways);
    let x = WIDTH - 1;
    assert_eq!(symbol(&mut backend, x, 0), " ");
    mouse(&mut backend, MouseKind::Down(MouseButton::Left), x, 0);
    mouse(
        &mut backend,
        MouseKind::Drag(MouseButton::Left),
        x,
        HEIGHT - 1,
    );
    assert_eq!(text(&mut backend, 0), "r0");
}

#[test]
fn an_inactive_scrollbar_lets_pointer_input_through() {
    fn layered() -> Element {
        let below: Element = ScrollView::new()
            .scrollbar(true)
            .children((0..40).map(|row| Text::new(format!("r{row}")).into()))
            .into();
        let bar = HStack::new()
            .child(Spacer::new())
            .child(Scrollbar::new("missing"));
        ZStack::new()
            .passthrough(true)
            .child(below)
            .child(bar)
            .into()
    }
    let x = WIDTH - 1;
    let mut wheeled = backend(layered);
    mouse(&mut wheeled, MouseKind::ScrollDown, x, 5);
    assert_ne!(text(&mut wheeled, 0), "r0");

    let mut dragged = backend(layered);
    mouse(&mut dragged, MouseKind::Down(MouseButton::Left), x, 0);
    mouse(
        &mut dragged,
        MouseKind::Drag(MouseButton::Left),
        x,
        HEIGHT - 1,
    );
    assert_eq!(text(&mut dragged, HEIGHT - 1), "r39");
}

#[test]
fn wheel_over_a_horizontal_scrollbar_scrolls_sideways() {
    fn both() -> Element {
        let rows = (0..40).map(|_| {
            Text::new("abcdefghijklmnopqrstuvwxyz")
                .width(Length::Px(26))
                .into()
        });
        let view: Element = ScrollView::new()
            .axis(ScrollAxis::Both)
            .on_scroll(Callback::new(|_| panic!("scrolled vertically")))
            .children(rows)
            .into();
        VStack::new()
            .child(view.key("wide"))
            .child(Scrollbar::new("wide").orientation(Orientation::Horizontal))
            .into()
    }
    let mut backend = backend(both);
    mouse(&mut backend, MouseKind::ScrollDown, 5, HEIGHT - 1);
    assert!(!text(&mut backend, 0).starts_with('a'));
}

fn with_track(view: impl Into<Element>) -> Element {
    HStack::new()
        .align(Align::Start)
        .child(view.into().key("target"))
        .child(Scrollbar::new("target").height(Length::Px(5)))
        .into()
}

fn lines() -> String {
    (0..40)
        .map(|i| format!("r{i}"))
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn short_track_uses_target_height_and_survives_resize() {
    fn list() -> Element {
        with_track(
            List::new()
                .items((0..40).map(|i| ListItem::new(format!("r{i}"))))
                .border(false)
                .show_scroll_indicators(false)
                .scrollbar(false),
        )
    }
    fn table() -> Element {
        with_track(
            Table::new()
                .header(["head"])
                .row_gap(1)
                .rows(
                    (0..40).map(|i| {
                        TableRow::new([format!("r{i}")]).height(if i == 38 { 2 } else { 1 })
                    }),
                )
                .border(false)
                .show_scroll_indicators(false)
                .scrollbar(false),
        )
    }
    fn editor() -> Element {
        with_track(
            TextArea::new(lines())
                .height(Length::Flex(1))
                .read_only(true)
                .line_numbers(false)
                .border(false)
                .scrollbar(false),
        )
    }
    fn document() -> Element {
        with_track(
            DocumentView::new(lines())
                .height(Length::Flex(1))
                .line_numbers(false)
                .border(false)
                .scrollbar(false),
        )
    }
    for (view, first_at_end) in [
        (list as fn() -> Element, "r30"),
        (table, "r36"),
        (editor, "r30"),
        (document, "r30"),
    ] {
        let mut ui = backend(view);
        let x = WIDTH - 1;
        let initial = ui.capture_frame().plain_text();
        assert_ne!(symbol(&mut ui, x, 0), " ", "{initial}");
        mouse(&mut ui, MouseKind::ScrollDown, x, 1);
        assert!(!ui.capture_frame().plain_text().contains("r0"), "{initial}");
        mouse(&mut ui, MouseKind::Down(MouseButton::Left), x, 0);
        mouse(&mut ui, MouseKind::Drag(MouseButton::Left), x, 4);
        mouse(&mut ui, MouseKind::Up(MouseButton::Left), x, 4);
        let end = ui.capture_frame().plain_text();
        assert!(
            end.contains("r39") && end.contains(first_at_end),
            "{first_at_end}: {end}"
        );
        assert_ne!(symbol(&mut ui, x, 4), " ");
        assert_eq!(symbol(&mut ui, x, 0), " ");
        ui.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 4,
            h: 2,
        });
        ui.render();
        ui.set_viewport(Rect {
            x: 0,
            y: 0,
            w: WIDTH,
            h: HEIGHT,
        });
        ui.render();
        mouse(&mut ui, MouseKind::Down(MouseButton::Left), x, 0);
        mouse(&mut ui, MouseKind::Up(MouseButton::Left), x, 0);
        assert_eq!(ui.capture_frame().plain_text(), initial);
    }
}

#[test]
fn horizontal_editor_and_document_tracks_pan_without_an_embedded_track() {
    const LINE: &str = "abcdefghijklmnopqrstuvwxyz";
    fn track(view: impl Into<Element>) -> Element {
        VStack::new()
            .child(view.into().key("wide"))
            .child(Scrollbar::new("wide").orientation(Orientation::Horizontal))
            .into()
    }
    fn doc() -> Element {
        track(
            DocumentView::new(LINE)
                .height(Length::Flex(1))
                .wrap(false)
                .line_numbers(false)
                .border(false)
                .scrollbar(false)
                .h_scrollbar(false),
        )
    }
    fn area() -> Element {
        track(
            TextArea::new(LINE)
                .height(Length::Flex(1))
                .read_only(true)
                .wrap(false)
                .line_numbers(false)
                .border(false)
                .scrollbar(false)
                .h_scrollbar(false),
        )
    }
    for view in [area as fn() -> Element, doc] {
        let mut ui = backend(view);
        let y = HEIGHT - 1;
        assert!(text(&mut ui, 0).starts_with('a'));
        mouse(&mut ui, MouseKind::ScrollDown, 1, y);
        assert!(!text(&mut ui, 0).starts_with('a'));
        mouse(&mut ui, MouseKind::Down(MouseButton::Left), 0, y);
        mouse(&mut ui, MouseKind::Drag(MouseButton::Left), WIDTH - 1, y);
        mouse(&mut ui, MouseKind::Up(MouseButton::Left), WIDTH - 1, y);
        assert_eq!(symbol(&mut ui, WIDTH - 1, 0), "z");
        assert_ne!(symbol(&mut ui, WIDTH - 1, y), " ");
    }
}

#[test]
fn tall_detached_track_reaches_the_last_row_of_a_short_table() {
    fn view() -> Element {
        HStack::new()
            .align(Align::Start)
            .child(
                Table::new()
                    .rows((0..40).map(|i| TableRow::new([format!("r{i}")])))
                    .height(Length::Px(4))
                    .border(false)
                    .show_scroll_indicators(false)
                    .scrollbar(false)
                    .key("target"),
            )
            .child(Scrollbar::new("target").height(Length::Px(HEIGHT)))
            .into()
    }
    let mut ui = backend(view);
    let x = WIDTH - 1;
    mouse(&mut ui, MouseKind::Down(MouseButton::Left), x, 0);
    mouse(&mut ui, MouseKind::Drag(MouseButton::Left), x, HEIGHT - 1);
    mouse(&mut ui, MouseKind::Up(MouseButton::Left), x, HEIGHT - 1);
    let frame = ui.capture_frame().plain_text();
    assert!(frame.contains("r39"), "{frame}");
}
