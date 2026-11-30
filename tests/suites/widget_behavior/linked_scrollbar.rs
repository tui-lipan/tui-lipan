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
