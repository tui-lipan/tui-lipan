use std::cell::Cell;
use std::rc::Rc;

use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::host::{
    HostEvent, HostProfile, HostSemanticAction, HostSemanticActionKind, HostedApp, PixelSize,
    PresentOutcome, Wait,
};
use tui_lipan::prelude::*;
use tui_lipan::{
    CustomCanvas, CustomWidget, SemanticAction, SemanticChecked, SemanticRole, TestBackend,
    UiWidgetKind, ValueSensitivity,
};

fn viewport(w: u16, h: u16) -> Rect {
    Rect { x: 0, y: 0, w, h }
}

struct Scene<F>(F);

impl<F: Fn() -> Element + 'static> Component for Scene<F> {
    type State = ();
    type Properties = ();
    type Message = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        (self.0)()
    }
}

#[test]
fn intrinsic_rows_reflow_on_first_resize_inside_scroll_view() {
    let mut backend = TestBackend::new(Scene(|| {
        ScrollView::new()
            .border(false)
            .scrollbar(false)
            .child(
                CustomWidget::new(|canvas| {
                    for y in canvas.visible_rows() {
                        canvas.text(0, y, "12345678", Style::new());
                    }
                })
                .measure(|width, _| (8, 8u16.div_ceil(width.unwrap_or(8).max(1))))
                .key("wrap"),
            )
            .child(Text::new("end").key("end"))
            .into()
    }));
    for (width, height) in [(12, 1), (3, 3), (12, 1)] {
        backend.set_viewport(viewport(width, 6));
        backend.render();
        let leaf = backend.rect_of_key(&Key::from("wrap")).unwrap();
        assert_eq!((leaf.w, leaf.h), (width.min(8), height));
        assert_eq!(
            backend.rect_of_key(&Key::from("end")).unwrap().y,
            height as i16
        );
        assert!(
            backend.capture_frame().to_fixed_grid_lines()[usize::from(height)].starts_with("end")
        );
    }
}

#[test]
fn scrolled_clip_keeps_local_origin_and_whole_graphemes() {
    let hit = Rc::new(Cell::new(None));
    let record = hit.clone();
    let mut backend = TestBackend::new(Scene(move || {
        let record = record.clone();
        PanView::new()
            .offset((1, 1))
            .drag_to_pan(false)
            .child(
                CustomWidget::new(|canvas: &mut CustomCanvas<'_>| {
                    assert_eq!((canvas.width(), canvas.height()), (9, 3));
                    assert_eq!(canvas.visible_columns(), 1..6);
                    assert_eq!(canvas.visible_rows(), 1..2);
                    canvas.fill(Style::new().bg(Color::Rgb(3, 6, 9)));
                    canvas.text(0, 0, "hidden", Style::new());
                    canvas.text(0, 1, "界e\u{301}ab界!", Style::new());
                    canvas.cell(u16::MAX, 1, '!', Style::new());
                    canvas.cell(0, u16::MAX, '!', Style::new());
                })
                .on_click(Callback::new(move |event: MouseRegionEvent| {
                    record.set(Some((
                        event.local_x,
                        event.local_y,
                        event.target_w,
                        event.target_h,
                    )));
                }))
                .width(Length::Px(9))
                .height(Length::Px(3)),
            )
            .into()
    }));
    backend.set_viewport(viewport(5, 1));
    backend.render();
    let frame = backend.capture_frame();
    assert_eq!(frame.to_fixed_grid_lines(), [" e\u{301}ab "]);
    assert!(
        frame
            .row(0)
            .iter()
            .all(|cell| cell.bg == Color::Rgb(3, 6, 9))
    );
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                kind,
                x: 1,
                y: 0,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }
    assert_eq!(hit.get(), Some((2, 1, 9, 3)));
}

#[test]
fn keyed_drawings_move_independently_and_repaint_when_the_clip_moves() {
    let swapped = Rc::new(Cell::new(false));
    let offset = Rc::new(Cell::new(0));
    let mut backend = TestBackend::new(Scene({
        let (swapped, offset) = (swapped.clone(), offset.clone());
        move || {
            let item = |label: &'static str| {
                CustomWidget::new(move |canvas| canvas.text(0, 0, label, Style::new()))
                    .measure(move |_, _| (label.len() as u16, 1))
                    .revision(0)
                    .key(label)
            };
            let items = if swapped.get() {
                ["xyz", "abcd"]
            } else {
                ["abcd", "xyz"]
            };
            PanView::new()
                .offset((offset.get(), 0))
                .child(HStack::new().children(items.map(item)))
                .into()
        }
    }));
    backend.set_viewport(viewport(6, 1));
    for (reverse, scroll, expected) in [
        (false, 0, "abcdxy"),
        (false, 1, "bcdxyz"),
        (true, 1, "yzabcd"),
        (true, 0, "xyzabc"),
    ] {
        swapped.set(reverse);
        offset.set(scroll);
        backend.render();
        assert_eq!(backend.capture_frame().plain_text(), expected);
    }
}

#[test]
fn revision_reuses_only_paint_and_observes_size_theme_and_input_changes() {
    let draws = Rc::new(Cell::new(0));
    let version = Rc::new(Cell::new(Some(0u64)));
    let color = Rc::new(Cell::new(Color::Rgb(255, 0, 0)));
    let mut backend = TestBackend::new(Scene({
        let (draws, version, color) = (draws.clone(), version.clone(), color.clone());
        move || {
            let draws = draws.clone();
            let revision = version.get();
            let theme = Theme {
                primary: Style::new().fg(color.get()),
                ..Theme::default()
            };
            let leaf = CustomWidget::new(move |canvas| {
                draws.set(draws.get() + 1);
                let ch = if canvas.hovered() {
                    'H'
                } else if canvas.focused() {
                    'F'
                } else if revision == Some(1) {
                    'B'
                } else {
                    'A'
                };
                canvas.cell(canvas.width() - 1, 0, ch, canvas.theme().primary);
            })
            .width(Length::Flex(1))
            .focusable(true);
            let leaf = match revision {
                Some(r) => leaf.revision(r),
                None => leaf,
            };
            ThemeProvider::new(theme).child(leaf.key("leaf")).into()
        }
    }));
    backend.set_viewport(viewport(2, 1));
    backend.render();
    backend.blur();
    let capture = |backend: &mut TestBackend<_>| backend.capture_frame().to_fixed_grid_lines();
    assert_eq!(capture(&mut backend), [" A"]);
    let initial = draws.get();
    backend.render();
    assert_eq!(capture(&mut backend), [" A"]);
    assert_eq!(draws.get(), initial);
    version.set(Some(1));
    backend.render();
    assert_eq!(capture(&mut backend), [" B"]);
    backend.set_viewport(viewport(4, 1));
    backend.render();
    assert_eq!(capture(&mut backend), ["   B"]);
    color.set(Color::Rgb(0, 255, 0));
    backend.render();
    assert_eq!(backend.capture_frame().row(0)[3].fg, color.get());
    assert!(backend.focus_key(&Key::from("leaf")));
    assert_eq!(capture(&mut backend), ["   F"]);
    backend
        .send_mouse(MouseEvent {
            kind: MouseKind::Moved,
            x: 1,
            y: 0,
            mods: KeyMods::NONE,
        })
        .unwrap();
    assert_eq!(capture(&mut backend), ["   H"]);
    version.set(None);
    backend.render();
    capture(&mut backend);
    let initial = draws.get();
    capture(&mut backend);
    assert!(draws.get() > initial);
}

struct Control;
#[derive(Default)]
struct State {
    events: Vec<&'static str>,
    disabled: bool,
}

impl Component for Control {
    type State = State;
    type Message = &'static str;
    type Properties = ();
    fn create_state(&self, _: &()) -> State {
        State::default()
    }
    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.events.push(msg);
        Update::render()
    }
    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.is(KeyCode::Char('b')) {
            ctx.state.events.push("bubble");
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let pressed = ctx.state.events.contains(&"press");
        let clicked = ctx.state.events.contains(&"click");
        let link = ctx.link();
        let leaf = CustomWidget::new(move |canvas| {
            canvas.text(0, 0, if clicked { "Done" } else { "Open" }, Style::new());
            canvas.text(4, 0, "界", Style::new());
        })
        .measure(|_, _| (5, 1))
        .revision(u64::from(clicked))
        .disabled(ctx.state.disabled)
        .on_mouse_move(link.callback(|e: MouseMoveEvent| {
            assert_eq!((e.local_x, e.local_y, e.target_w, e.target_h), (2, 0, 5, 1));
            "move"
        }))
        .on_mouse_down(link.callback(|_| "press"))
        // Separate pointer inputs rebuild the view between down and up. A hosted
        // Activate issues both in a single dispatch before the next view.
        .on_mouse_up(link.callback(move |_| {
            if pressed {
                "release after press"
            } else {
                "release"
            }
        }))
        .on_click(link.callback(|e: MouseRegionEvent| {
            assert_eq!((e.local_x, e.local_y, e.target_w, e.target_h), (2, 0, 5, 1));
            "click"
        }))
        .on_key(link.key_handler(|key| key.is(KeyCode::Enter).then_some("key")))
        .on_focus(link.callback(|_| "focus"))
        .on_blur(link.callback(|_| "blur"))
        .semantic_name("Drawer")
        .semantic_role(SemanticRole::Button)
        .semantic_description("Open the drawer")
        .semantic_expanded(clicked)
        .semantic_value(if clicked { "open" } else { "closed" })
        .key("drawer")
        .automation_id("open");
        HStack::new()
            .align(Align::Start)
            .child(Text::new(">>>"))
            .child(leaf)
            .child(
                CustomWidget::new(|canvas| canvas.cell(0, 0, '|', Style::new()))
                    .semantic_role(SemanticRole::Checkbox)
                    .semantic_checked(SemanticChecked::Mixed)
                    .semantic_name("Other")
                    .semantic_value("private")
                    .sensitive_value(true),
            )
            .child(Button::new("End").key("end"))
            .into()
    }
}

#[test]
fn pointer_local_coordinates_focus_bubbling_and_fresh_callbacks_on_reuse() {
    let mut backend = TestBackend::new_with_viewport(Control, viewport(20, 2));
    backend.render();
    backend.blur();
    backend.pump().unwrap();
    backend.state_mut().events.clear();
    let pointer = |kind| MouseEvent {
        x: 5,
        y: 0,
        kind,
        mods: KeyMods::NONE,
    };
    for kind in [
        MouseKind::Moved,
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend.send_mouse(pointer(kind)).unwrap();
    }
    assert_eq!(backend.focused_key(), Some(&Key::from("drawer")));
    assert!(
        backend
            .capture_frame()
            .plain_text()
            .starts_with(">>>Done |")
    );
    for key in [KeyCode::Enter, KeyCode::Char('b'), KeyCode::Tab] {
        backend.send_key(KeyEvent::new(key, KeyMods::NONE)).unwrap();
    }
    backend.pump().unwrap();
    assert_eq!(backend.focused_key(), Some(&Key::from("end")));
    let events = &backend.state().events;
    assert_eq!(events.iter().filter(|&&e| e == "focus").count(), 1);
    assert_eq!(
        events
            .iter()
            .copied()
            .filter(|&e| e != "focus")
            .collect::<Vec<_>>(),
        [
            "move",
            "press",
            "release after press",
            "click",
            "key",
            "bubble",
            "blur"
        ]
    );
    backend.state_mut().disabled = true;
    backend.render();
    backend.focus_next();
    assert!(!backend.focus_key(&Key::from("drawer")));
    let count = backend.state().events.len();
    backend
        .send_mouse(pointer(MouseKind::Down(MouseButton::Left)))
        .unwrap();
    backend
        .send_mouse(pointer(MouseKind::Up(MouseButton::Left)))
        .unwrap();
    assert_eq!(backend.state().events.len(), count);
    let snapshot = backend.capture_ui_snapshot();
    let other = snapshot
        .widgets
        .iter()
        .find(|w| w.label.as_deref() == Some("Other"))
        .unwrap();
    assert_eq!(other.kind, UiWidgetKind::CustomWidget);
    assert!(other.value_masked && other.value.is_none());
}

#[test]
fn hosted_cells_and_accessible_action_share_the_control() {
    let profile = HostProfile::new(
        20,
        2,
        PixelSize {
            width: 9,
            height: 18,
        },
    );
    let mut app = HostedApp::new(App::new(), Control, (), profile, ()).unwrap();
    let pump = |app: &mut HostedApp<Control>| {
        let mut line = String::new();
        while app.advance().unwrap() == Wait::Now {
            if let Some(frame) = app.frame().unwrap() {
                line = frame.surfaces[0]
                    .cells
                    .row(0)
                    .map(|c| c.symbol().to_owned())
                    .collect();
                let generation = frame.generation;
                app.presented(generation, PresentOutcome::Presented);
            }
        }
        line
    };
    assert!(pump(&mut app).starts_with(">>>Open |"));
    let tree = app.semantics();
    let drawer = tree
        .nodes()
        .find(|n| n.name.as_deref() == Some("Drawer"))
        .unwrap();
    assert_eq!(drawer.role, SemanticRole::Button);
    assert_eq!(drawer.description.as_deref(), Some("Open the drawer"));
    assert_eq!(drawer.expanded, Some(false));
    assert!(drawer.actions.contains(&SemanticAction::Focus));
    assert!(drawer.actions.contains(&SemanticAction::Click));
    let other = tree
        .nodes()
        .find(|n| n.name.as_deref() == Some("Other"))
        .unwrap();
    assert_eq!(other.checked, Some(SemanticChecked::Mixed));
    let value = other.value.as_ref().unwrap();
    assert_eq!(value.sensitivity, ValueSensitivity::Sensitive);
    assert!(value.text.is_none());
    app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
        drawer.id,
        HostSemanticActionKind::Activate,
    )));
    assert!(pump(&mut app).starts_with(">>>Done |"));
    let tree = app.semantics();
    let drawer = tree.node(drawer.id).unwrap();
    assert_eq!(drawer.expanded, Some(true));
    assert_eq!(drawer.value.as_ref().unwrap().text.as_deref(), Some("open"));
}
