//! Context menus resolve semantic targets without changing primary-click state.
use std::cell::RefCell;
use std::rc::Rc;

use crate::callback::Callback;
use crate::core::component::{Component, Context, Update};
use crate::core::element::Element;
use crate::core::event::{KeyMods, MouseButton, MouseEvent, MouseKind};
use crate::core::node::{NodeKind, WidgetNode};
use crate::style::{Length, ScrollbarConfig, ScrollbarVariant};
use crate::widgets::*;
use crate::{FlowchartItemEvent, TestBackend};

type Captured<T> = Rc<RefCell<Vec<T>>>;
fn capture<T: 'static>() -> (Captured<T>, Callback<T>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let sink = events.clone();
    (
        events,
        Callback::new(move |event| sink.borrow_mut().push(event)),
    )
}

struct View(Element);
impl Component for View {
    type Message = ();
    type Properties = ();
    type State = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone()
    }
}
fn mount(element: impl Into<Element>) -> TestBackend<View> {
    let mut backend = TestBackend::new(View(VStack::new().child(element).into()));
    backend.render();
    backend
}
fn gesture(backend: &mut TestBackend<View>, x: u16, y: u16, button: MouseButton) {
    for kind in [
        MouseKind::Down(button),
        MouseKind::Drag(button),
        MouseKind::Up(button),
    ] {
        backend
            .send_mouse(MouseEvent {
                x,
                y,
                kind,
                mods: KeyMods::CTRL,
            })
            .unwrap();
    }
}
fn right_click(backend: &mut TestBackend<View>, x: u16, y: u16) {
    gesture(backend, x, y, MouseButton::Right);
}

#[test]
fn context_menu_list_gap_is_excluded_from_primary_and_secondary_clicks() {
    let (menus, on_menu) = capture();
    let (selected, on_select) = capture();
    let (menu_ids, on_menu_id) = capture();
    let (ctrl_ids, on_ctrl_id) = capture();
    let (ctrl, on_ctrl) = capture();
    let mut backend = mount(
        List::new()
            .items((0..10usize).map(|i| ListItem::new(format!("item {i}")).id(99 - i)))
            .width(Length::Px(12))
            .height(Length::Px(3))
            .scrollbar(true)
            .scrollbar_config(ScrollbarConfig::new().gap(2))
            .on_select(on_select)
            .on_ctrl_activate_id(on_ctrl_id)
            .on_ctrl_activate(on_ctrl)
            .on_context_menu_id(on_menu_id)
            .on_context_menu(on_menu),
    );
    for x in [9, 10, 11] {
        right_click(&mut backend, x, 1);
        if x < 11 {
            gesture(&mut backend, x, 1, MouseButton::Left);
        }
    }
    assert!(menus.borrow().is_empty());
    assert!(selected.borrow().is_empty());
    right_click(&mut backend, 8, 1);
    assert_eq!(menus.borrow()[0].0.index, 1);
    gesture(&mut backend, 8, 1, MouseButton::Left);
    assert_eq!(selected.borrow()[0].index, 1);
    let menu_ids = menu_ids.borrow();
    assert_eq!(menu_ids.len(), 1);
    assert_eq!(menu_ids[0].0.id, Some(98usize.into()));
    assert_eq!(menu_ids[0].0.index, 1);
    assert_eq!(menu_ids[0].1, menus.borrow()[0].1);
    assert_eq!(ctrl.borrow()[0].index, 1);
    assert_eq!(&*ctrl_ids.borrow(), &[menu_ids[0].0.clone()]);
}

#[test]
fn context_menu_list_keeps_content_width_with_integrated_scrollbar() {
    let (menus, callback) = capture();
    let mut backend = mount(
        List::new()
            .items((0..10).map(|i| ListItem::new(format!("item {i}"))))
            .border(true)
            .width(Length::Px(12))
            .height(Length::Px(5))
            .scrollbar(true)
            .scrollbar_config(
                ScrollbarConfig::new()
                    .variant(ScrollbarVariant::Integrated)
                    .gap(2),
            )
            .on_context_menu(callback),
    );
    right_click(&mut backend, 10, 2);
    assert_eq!(menus.borrow()[0].0.index, 1);
    right_click(&mut backend, 11, 2);
    assert_eq!(menus.borrow().len(), 1);
}

#[test]
fn context_menu_only_list_does_not_request_a_hand_pointer() {
    let (_, callback) = capture::<(ListEvent, MouseEvent)>();
    let backend = mount(
        List::new()
            .item(ListItem::new("item"))
            .on_context_menu(callback),
    );
    let node = backend
        .runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::List(_)))
        .unwrap();
    assert!(node.kind.has_on_click());
    assert_eq!(
        node.kind
            .interactive_pointer_shape_at(node.rect.x, node.rect.y, node.rect),
        None
    );
}

#[test]
fn context_menu_table_resolves_scrolled_multiline_rows_and_excludes_chrome() {
    let (menus, callback) = capture();
    let (selections, on_select) = capture();
    let (identified, on_menu_id) = capture();
    let mut backend = mount(
        Table::new()
            .on_context_menu_id(on_menu_id)
            .header(TableRow::new(["header"]))
            .rows([
                TableRow::new(["first\ncontinuation"]),
                TableRow::new(["second"]).id("second-id"),
                TableRow::new(["third"]),
            ])
            .row_gap(1)
            .selected(Some(0))
            .border(true)
            .width(Length::Px(20))
            .height(Length::Px(8))
            .on_select(on_select)
            .on_context_menu(callback),
    );
    let id = backend
        .runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Table(_)))
        .unwrap()
        .id;
    if let NodeKind::Table(table) = &mut backend.runner.core.tree.node_mut(id).kind {
        table.offset = 1;
        table.scroll_override = Some(1);
    }
    let focus = backend.focused();
    // Header and header gap take two lines. First visible data row is source row 1.
    right_click(&mut backend, 4, 3);
    assert_eq!(menus.borrow()[0].0.index, 1);
    assert_eq!(menus.borrow()[0].1.mods, KeyMods::CTRL);
    assert_eq!(backend.focused(), focus);
    for (x, y) in [(0, 3), (4, 1), (4, 2), (4, 4), (4, 6), (4, 7)] {
        right_click(&mut backend, x, y);
    }
    assert_eq!(menus.borrow().len(), 1);
    assert!(selections.borrow().is_empty());
    let identified = identified.borrow();
    assert_eq!(identified.len(), 1);
    assert_eq!(identified[0].0.id, Some("second-id".into()));
    assert_eq!(identified[0].0.index, 1);
    assert_eq!(identified[0].1, menus.borrow()[0].1);
    let NodeKind::Table(table) = &backend.runner.core.tree.node(id).kind else {
        unreachable!()
    };
    assert_eq!(table.selected, Some(0));
}

#[test]
fn context_menu_table_excludes_scrollbar_gap_and_section_rows() {
    let (menus, callback) = capture();
    let mut backend = mount(
        Table::new()
            .rows((0..12).map(|i| TableRow::new([format!("row {i}")])))
            .width(Length::Px(12))
            .height(Length::Px(3))
            .scrollbar(true)
            .scrollbar_config(ScrollbarConfig::new().gap(2))
            .on_context_menu(callback),
    );
    for x in [9, 10, 11] {
        right_click(&mut backend, x, 1);
    }
    assert!(menus.borrow().is_empty());
    right_click(&mut backend, 8, 1);
    assert_eq!(menus.borrow()[0].0.index, 1);
    let id = backend
        .runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Table(_)))
        .unwrap()
        .id;
    if let NodeKind::Table(table) = &mut backend.runner.core.tree.node_mut(id).kind {
        table.rows = vec![TableRow::section("section"), TableRow::separator()].into();
    }
    right_click(&mut backend, 4, 0);
    right_click(&mut backend, 4, 1);
    assert_eq!(menus.borrow().len(), 1);
}

#[test]
fn context_menu_tabs_reports_hit_tab_without_switching() {
    let (menus, callback) = capture();
    let (changes, on_change) = capture();
    let (identified, on_menu_id) = capture();
    let mut backend = mount(
        Tabs::new()
            .tabs([Tab::new("one"), Tab::new("two").id("doc")])
            .on_context_menu_id(on_menu_id)
            .width(Length::Px(30))
            .selected(0)
            .on_select(on_change)
            .on_context_menu(callback),
    );
    // Derive a target column through the same public geometry as rendering.
    let (x, y) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::Tabs(tabs) = &node.kind else {
                return None;
            };
            let inner = node.rect.inner(tabs.border, tabs.padding);
            (0..inner.w)
                .find(|x| {
                    Tabs::index_at_col(
                        &tabs.tabs,
                        tabs.divider,
                        tabs.overflow,
                        inner.w as usize,
                        *x as usize,
                    ) == Some(1)
                })
                .map(|x| ((inner.x + x as i16) as u16, inner.y as u16))
        })
        .unwrap();
    right_click(&mut backend, x, y);
    right_click(&mut backend, 29, y);
    // A tab without an ID still has a positional menu. It is not empty strip space.
    right_click(&mut backend, 1, y);
    let identified = identified.borrow();
    assert_eq!(identified.len(), 2);
    let tab = identified[0].0.as_ref().unwrap();
    assert_eq!((tab.id.clone(), tab.index), ("doc".into(), 1));
    assert_eq!(identified[0].1, menus.borrow()[0].1);
    assert!(identified[1].0.is_none());
    assert_eq!(
        menus
            .borrow()
            .iter()
            .map(|event| event.0)
            .collect::<Vec<_>>(),
        [Some(1), None, Some(0)]
    );
    assert!(changes.borrow().is_empty());
}

#[test]
fn context_menu_id_only_tabs_leave_unidentified_and_ambiguous_hits_to_parent() {
    for draggable in [false, true] {
        for duplicate in [false, true] {
            let (menus, on_menu) = capture();
            let (parent, on_parent) = capture();
            let strip: Element = if draggable {
                let mut tab = DraggableTab::new("one");
                if duplicate {
                    tab = tab.id("dup");
                }
                DraggableTabBar::new()
                    .tabs([tab, DraggableTab::new("two").id("dup")])
                    .on_context_menu_id(on_menu)
                    .into()
            } else {
                let mut tab = Tab::new("one");
                if duplicate {
                    tab = tab.id("dup");
                }
                Tabs::new()
                    .tabs([tab, Tab::new("two").id("dup")])
                    .on_context_menu_id(on_menu)
                    .into()
            };
            let mut backend = mount(MouseRegion::new().child(strip).on_context_menu(on_parent));
            right_click(&mut backend, 1, 0);
            right_click(&mut backend, 30, 0);
            assert_eq!(parent.borrow().len(), 1);
            assert_eq!(parent.borrow()[0].x, 1);
            assert_eq!(menus.borrow().len(), 1);
            assert!(menus.borrow()[0].0.is_none());
            assert_eq!(menus.borrow()[0].1.x, 30);
        }
    }
}

#[test]
fn context_menu_multiselect_preserves_checked_and_active_items() {
    let (menus, callback) = capture();
    let (toggles, on_toggle) = capture();
    let (changes, on_change) = capture();
    let mut backend = mount(
        MultiSelect::new()
            .items(["one", "two", "three"])
            .selected_indices([0, 2])
            .highlighted(0)
            .on_toggle(on_toggle)
            .on_change(on_change)
            .on_context_menu(callback),
    );
    let (x, y) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::List(list) = &node.kind else {
                return None;
            };
            let inner = node.rect.inner(list.border, list.padding);
            Some((inner.x as u16, (inner.y + 1) as u16))
        })
        .unwrap();
    right_click(&mut backend, x, y);
    assert_eq!(menus.borrow()[0].0.index, 1);
    assert!(toggles.borrow().is_empty());
    assert!(changes.borrow().is_empty());
    let list = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::List(list) => Some(list),
            _ => None,
        })
        .unwrap();
    assert_eq!(list.selected, Some(0));
}

#[cfg(feature = "markdown")]
#[test]
fn context_menu_document_reports_wrapped_source_line_and_link() {
    let (menus, callback) = capture();
    let mut backend = mount(
        DocumentView::new("[linked words](https://example.com)\nnext line")
            .formatter(MarkdownFormatter::default())
            .wrap(true)
            .width(Length::Px(8))
            .height(Length::Px(6))
            .on_context_menu(callback),
    );
    let node = backend
        .runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::DocumentView(_)))
        .unwrap();
    let rect = node.rect;
    right_click(&mut backend, rect.x as u16 + 1, rect.y as u16 + 1);
    let events = menus.borrow();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].0.source_line, 0);
    assert_eq!(events[0].0.link.as_deref(), Some("https://example.com"));
}

#[test]
fn context_menu_editors_do_not_move_caret_or_selection() {
    let (input_menus, input_callback) = capture();
    let mut backend = mount(
        Input::new("abc def")
            .cursor(3)
            .anchor(Some(0))
            .on_context_menu(input_callback),
    );
    let id = backend
        .runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Input(_)))
        .unwrap()
        .id;
    right_click(&mut backend, 5, 1);
    assert_eq!(input_menus.borrow().len(), 1);
    let NodeKind::Input(input) = &backend.runner.core.tree.node(id).kind else {
        unreachable!()
    };
    assert_eq!((input.cursor, input.anchor), (3, Some(0)));

    let (area_menus, area_callback) = capture();
    let mut backend = mount(
        TextArea::new("abc\ndef")
            .cursor(2)
            .on_context_menu(area_callback),
    );
    let (id, content) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::TextArea(area) = &node.kind else {
                return None;
            };
            Some((node.id, area.content_rect(node.rect)))
        })
        .unwrap();
    right_click(&mut backend, content.x as u16, content.y as u16 + 1);
    assert_eq!(area_menus.borrow().len(), 1);
    let NodeKind::TextArea(area) = &backend.runner.core.tree.node(id).kind else {
        unreachable!()
    };
    assert_eq!(area.cursor, 2);
}

#[test]
fn context_menu_disabled_widgets_bubble_to_the_ancestor() {
    let (menus, callback) = capture();
    let (ancestors, ancestor_callback) = capture();
    let mut backend = mount(
        MouseRegion::new()
            .child(
                List::new()
                    .item(ListItem::new("one"))
                    .disabled(true)
                    .on_context_menu(callback),
            )
            .on_context_menu(ancestor_callback),
    );
    right_click(&mut backend, 0, 0);
    assert!(menus.borrow().is_empty());
    assert_eq!(ancestors.borrow().len(), 1);
}

#[cfg(feature = "terminal")]
#[test]
fn context_menu_terminal_preempts_mouse_forwarding_for_the_whole_gesture() {
    let (menus, callback) = capture();
    let (forwarded, forward_callback) = capture();
    let mut terminal = Terminal::new()
        .content("terminal")
        .on_mouse_forward_event(forward_callback)
        .on_context_menu(callback);
    terminal.mouse_mode = MouseModeState {
        mode: MouseMode::AnyEvent,
        encoding: MouseEncoding::Sgr,
        ..Default::default()
    };
    let mut backend = mount(terminal);
    right_click(&mut backend, 1, 0);
    assert_eq!(menus.borrow().len(), 1);
    assert!(forwarded.borrow().is_empty());
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_left_gestures_do_not_forward_partial_reports_across_capture_boundary() {
    let outside_to_inside = terminal_capture_reports(MouseButton::Left, 5, 1, KeyMods::ALT);
    let inside_to_outside = terminal_capture_reports(MouseButton::Left, 1, 5, KeyMods::ALT);
    assert_eq!(
        (outside_to_inside.as_slice(), inside_to_outside.as_slice()),
        (&[][..], &[][..])
    );
    assert_eq!(
        terminal_capture_reports(MouseButton::Left, 5, 1, KeyMods::NONE),
        [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Drag(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ]
    );
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_right_gestures_keep_the_press_owner_across_capture_boundary() {
    assert_eq!(
        terminal_capture_reports(MouseButton::Right, 5, 1, KeyMods::ALT),
        [
            MouseKind::Down(MouseButton::Right),
            MouseKind::Drag(MouseButton::Right),
            MouseKind::Up(MouseButton::Right),
        ]
    );
    assert!(terminal_capture_reports(MouseButton::Right, 1, 5, KeyMods::ALT).is_empty());
}

#[cfg(feature = "terminal")]
fn terminal_capture_reports(
    button: MouseButton,
    press_x: u16,
    release_x: u16,
    mods: KeyMods,
) -> Vec<MouseKind> {
    let (reports, callback) = capture();
    let mut terminal = Terminal::new()
        .content("terminal")
        .width(Length::Px(12))
        .height(Length::Px(3))
        .scrollbar(false)
        .on_mouse_forward_event(callback);
    terminal.mouse_mode = MouseModeState {
        mode: MouseMode::AnyEvent,
        encoding: MouseEncoding::Sgr,
        ..Default::default()
    };
    let mut backend = mount(
        MouseRegion::new()
            .capture_requires_mods(KeyMods::ALT)
            .hit_test(|x, _| x == 1)
            .child(terminal),
    );
    let terminal_id = backend
        .runner
        .core
        .tree
        .iter()
        .find(|node| matches!(node.kind, NodeKind::Terminal(_)))
        .unwrap()
        .id;
    backend.set_focused(terminal_id);

    for (kind, x) in [
        (MouseKind::Down(button), press_x),
        (MouseKind::Drag(button), release_x),
        (MouseKind::Up(button), release_x),
    ] {
        backend
            .send_mouse(MouseEvent {
                x,
                y: 0,
                kind,
                mods,
            })
            .unwrap();
    }
    reports.borrow().iter().map(|report| report.kind).collect()
}

#[cfg(feature = "terminal")]
#[test]
fn right_release_does_not_reach_a_replacement_snapshot_terminal() {
    struct Snapshots {
        original: Callback<ForwardedMouseEvent>,
        replacement: Callback<ForwardedMouseEvent>,
        preserve_target: bool,
    }

    impl Component for Snapshots {
        type Properties = ();
        type State = bool;
        type Message = ();

        fn create_state(&self, _: &()) -> bool {
            false
        }

        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
            ctx.state = true;
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let callback = if ctx.state {
                &self.replacement
            } else {
                &self.original
            };
            let terminal = Terminal::new()
                .snapshot(TerminalRenderSnapshot {
                    mouse_mode: MouseModeState {
                        mode: MouseMode::Normal,
                        encoding: MouseEncoding::Sgr,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .on_mouse_forward_event(callback.clone());
            if self.preserve_target {
                terminal.mouse_input_target("same-pty").into()
            } else {
                terminal.into()
            }
        }
    }

    let terminal_id = |backend: &TestBackend<Snapshots>| {
        backend
            .runner
            .core
            .tree
            .iter()
            .find(|node| matches!(node.kind, NodeKind::Terminal(_)))
            .unwrap()
            .id
    };
    let right = |kind| MouseEvent {
        x: 1,
        y: 1,
        mods: KeyMods::NONE,
        kind,
    };
    for preserve_target in [false, true] {
        let (initial_reports, original) = capture();
        let (replacement_reports, replacement) = capture();
        let mut backend = TestBackend::new(Snapshots {
            original,
            replacement,
            preserve_target,
        });
        backend.render();
        let slot = terminal_id(&backend);
        backend
            .send_mouse(right(MouseKind::Down(MouseButton::Right)))
            .unwrap();
        backend.dispatch(()).unwrap();
        assert_eq!(
            terminal_id(&backend),
            slot,
            "the widget node must be reused"
        );
        backend
            .send_mouse(right(MouseKind::Up(MouseButton::Right)))
            .unwrap();
        assert_eq!(initial_reports.borrow().len(), 1);
        let after = replacement_reports.borrow();
        assert_eq!(after.len(), usize::from(preserve_target));
        if let Some(report) = after.first() {
            assert_eq!(report.kind, MouseKind::Up(MouseButton::Right));
        }
    }
}

#[cfg(feature = "terminal")]
#[test]
fn stable_byte_mouse_callback_keeps_snapshot_gesture_across_press_update() {
    #[derive(Default)]
    struct Snapshot {
        forward: Option<Callback<Vec<u8>>>,
    }

    impl Component for Snapshot {
        type Properties = ();
        type State = Vec<Vec<u8>>;
        type Message = Vec<u8>;

        fn create_state(&self, _: &()) -> Self::State {
            Vec::new()
        }

        fn init(&mut self, ctx: &mut Context<Self>) -> Update {
            self.forward = Some(ctx.link().callback(|report| report));
            Update::render()
        }

        fn update(&mut self, report: Vec<u8>, ctx: &mut Context<Self>) -> Update {
            ctx.state.push(report);
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let terminal = Terminal::new()
                .snapshot(TerminalRenderSnapshot {
                    mouse_mode: MouseModeState {
                        mode: MouseMode::Normal,
                        encoding: MouseEncoding::Sgr,
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .content(ctx.state.len().to_string());
            match &self.forward {
                Some(callback) => terminal.on_mouse_forward(callback.clone()).into(),
                None => terminal.into(),
            }
        }
    }

    let mut backend = TestBackend::new(Snapshot::default());
    backend.render();
    for kind in [
        MouseKind::Down(MouseButton::Right),
        MouseKind::Up(MouseButton::Right),
    ] {
        backend
            .send_mouse(MouseEvent {
                x: 1,
                y: 1,
                mods: KeyMods::NONE,
                kind,
            })
            .unwrap();
    }
    assert_eq!(
        backend.state(),
        &[b"\x1b[<2;2;2M".to_vec(), b"\x1b[<2;2;2m".to_vec()]
    );
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_right_release_with_coarse_input_can_exceed_u16_pixels() {
    let mut screen = TerminalScreen::new(3, 5, 0);
    screen.set_cell_size(TerminalCellSize::new(20_000, 20));
    screen.process_bytes(b"\x1b[?1002;1016h");
    let (reports, callback) = capture();
    let mut backend = mount(
        Terminal::new()
            .screen(Rc::new(RefCell::new(screen)))
            .width(Length::Px(5))
            .height(Length::Px(3))
            .scrollbar(false)
            .on_mouse_forward_event(callback),
    );

    for (kind, x) in [
        (MouseKind::Down(MouseButton::Right), 1),
        (MouseKind::Up(MouseButton::Right), 8),
    ] {
        backend
            .send_mouse(MouseEvent {
                kind,
                x,
                y: 1,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }

    let reports = reports.borrow();
    assert_eq!(reports.len(), 2);
    assert_eq!(reports[1].bytes, b"\x1b[<2;80001;21m");
    assert_eq!(reports[1].pixel, None);
}

#[cfg(feature = "terminal")]
#[test]
fn terminal_right_gesture_clamps_pixels_per_axis() {
    let mut screen = TerminalScreen::new(3, 4, 0);
    screen.set_cell_size(TerminalCellSize::new(10, 20));
    screen.process_bytes(b"\x1b[?1002;1016h");
    let (reports, callback) = capture();
    let mut backend = mount(
        Terminal::new()
            .screen(Rc::new(RefCell::new(screen)))
            .width(Length::Px(6))
            .height(Length::Px(5))
            .padding((1, 1, 1, 1))
            .scrollbar(false)
            .on_mouse_forward_event(callback),
    );

    for (kind, x, y) in [
        (MouseKind::Down(MouseButton::Right), 2, 2),
        (MouseKind::Drag(MouseButton::Right), 9, 2),
        (MouseKind::Up(MouseButton::Right), 2, 0),
    ] {
        backend.runner.mouse.sub_cell.set(Some((3, 7)));
        backend
            .send_mouse(MouseEvent {
                kind,
                x,
                y,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }

    let pixels: Vec<_> = reports.borrow().iter().map(|report| report.pixel).collect();
    assert_eq!(pixels, [Some((13, 27)), Some((39, 27)), Some((13, 0))]);
}

#[test]
fn context_menu_diagrams_report_semantic_items() {
    let (graph_events, graph_callback) = capture();
    let mut backend = mount(
        Graph::new()
            .root(GraphNode::new("root"))
            .on_context_menu(graph_callback),
    );
    let (x, y) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::Graph(graph) = &node.kind else {
                return None;
            };
            let item = graph.output.nodes.first()?;
            let content = node.rect.inner(graph.border, graph.padding);
            Some((
                (content.x + item.rect.x) as u16,
                (content.y + item.rect.y) as u16,
            ))
        })
        .unwrap();
    right_click(&mut backend, x, y);
    assert_eq!(graph_events.borrow()[0].0.label.as_ref(), "root");

    let (flow_events, flow_callback) = capture();
    let mut backend = mount(
        Flowchart::new(FlowDirection::TopDown)
            .node("n", "Node", NodeShape::Rect)
            .on_context_menu(flow_callback),
    );
    let (x, y) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::Flowchart(flow) = &node.kind else {
                return None;
            };
            let item = flow.output.nodes.first()?;
            let content = node.rect.inner(flow.border, flow.padding);
            Some((
                (content.x + item.rect.x) as u16,
                (content.y + item.rect.y) as u16,
            ))
        })
        .unwrap();
    right_click(&mut backend, x, y);
    let events = flow_events.borrow();
    let FlowchartItemEvent::Node(event) = &events[0].0 else {
        panic!("expected node")
    };
    assert_eq!(event.label.as_ref(), "Node");

    let (sequence_events, sequence_callback) = capture();
    let mut backend = mount(
        SequenceDiagram::new()
            .participant("Alice")
            .participant("Bob")
            .message(SequenceMessage::new("Alice", "Bob", "hello"))
            .on_context_menu(sequence_callback),
    );
    let (x, y) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::SequenceDiagram(sequence) = &node.kind else {
                return None;
            };
            let content = sequence.content_rect(node.rect);
            (0..content.h).find_map(|y| {
                (0..content.w).find_map(|x| {
                    let path = sequence.hit_test(x, y)?;
                    let event = sequence.item_event(path)?;
                    (event.label.as_ref() == "hello")
                        .then_some(((content.x + x as i16) as u16, (content.y + y as i16) as u16))
                })
            })
        })
        .unwrap();
    right_click(&mut backend, x, y);
    assert_eq!(sequence_events.borrow()[0].0.label.as_ref(), "hello");
}

#[cfg(feature = "diff-view")]
#[test]
fn context_menu_diff_maps_source_anchors_in_both_backends_and_modes() {
    for backend_kind in [DiffViewBackend::TextArea, DiffViewBackend::DocumentView] {
        for mode in [DiffViewMode::Unified, DiffViewMode::Split] {
            let (menus, callback) = capture();
            let mut backend = mount(
                DiffView::with_content(
                    "alpha\nold beta with enough words to wrap\nomega\n",
                    "alpha\nnew beta with enough words to wrap\nomega\n",
                )
                .backend(backend_kind)
                .mode(mode)
                .wrap(true)
                .width(Length::Px(40))
                .height(Length::Px(20))
                .on_context_menu(callback),
            );
            let targets = backend
                .runner
                .core
                .tree
                .iter()
                .filter_map(|node| match &node.kind {
                    NodeKind::TextArea(area) => {
                        let config = area.diff_line_click.as_ref()?;
                        let lines = area.visual_cache.latest_lines()?;
                        let (visual, line) = lines.iter().enumerate().find(|(_, line)| {
                            config
                                .events_by_source_line
                                .get(line.line_num.saturating_sub(1))
                                .copied()
                                .flatten()
                                .is_some_and(|event| {
                                    event.anchor.new_line == Some(2)
                                        || event.anchor.old_line == Some(2)
                                })
                        })?;
                        let event = config.events_by_source_line[line.line_num.saturating_sub(1)]?;
                        let inner = node.rect.inner(area.border, area.padding);
                        Some((inner.x as u16, inner.y as u16 + visual as u16, event))
                    }
                    NodeKind::DocumentView(doc) => {
                        let config = doc.diff_line_click.as_ref()?;
                        let (visual, source) =
                            doc.visual_cache.source_line_map.iter().enumerate().find(
                                |(_, source)| {
                                    config
                                        .events_by_source_line
                                        .get(**source)
                                        .copied()
                                        .flatten()
                                        .is_some_and(|event| {
                                            event.anchor.new_line == Some(2)
                                                || event.anchor.old_line == Some(2)
                                        })
                                },
                            )?;
                        let event = config.events_by_source_line[*source]?;
                        let inner = node.rect.inner(doc.border, doc.padding);
                        Some((inner.x as u16, inner.y as u16 + visual as u16, event))
                    }
                    _ => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                targets.len(),
                if mode == DiffViewMode::Split { 2 } else { 1 }
            );
            for (x, y, mut expected) in targets {
                right_click(&mut backend, x, y);
                expected.mods = KeyMods::CTRL;
                let events = menus.borrow();
                let (actual, mouse) = events.last().expect("source row emits context menu");
                assert_eq!(*actual, expected, "{backend_kind:?} {mode:?}");
                assert_eq!((mouse.x, mouse.y), (x, y));
            }
        }
    }
}

#[cfg(feature = "terminal")]
#[test]
fn context_menu_managed_terminal_forwards_the_opt_in_callback() {
    let (menus, callback) = capture();
    let mut backend = mount(crate::child(
        ManagedTerminal::new,
        ManagedTerminalProps {
            auto_start: false,
            placeholder: None,
            on_context_menu: Some(callback),
            ..Default::default()
        },
    ));
    right_click(&mut backend, 1, 1);
    assert_eq!(menus.borrow().len(), 1);
}

#[cfg(feature = "diff-view")]
#[test]
fn context_menu_diff_ignores_synthetic_wrap_alignment_rows() {
    for backend_kind in [DiffViewBackend::TextArea, DiffViewBackend::DocumentView] {
        let (menus, callback) = capture();
        let (mut backend, lower) = layered_context_menu(
            DiffView::with_content(
                "old\n",
                "new with many more words that wrap over several visual rows\n",
            )
            .backend(backend_kind)
            .mode(DiffViewMode::Split)
            .wrap(true)
            .width(Length::Px(40))
            .height(Length::Px(20))
            .on_context_menu(callback),
        );
        let target = backend.runner.core.tree.iter().find_map(|node| match &node.kind {
            NodeKind::TextArea(area) => {
                let visual = area.visual_cache.latest_lines()?.iter()
                    .position(|line| line.continuation && line.start == line.end)?;
                let inner = node.rect.inner(area.border, area.padding);
                Some((inner.x as u16, inner.y as u16 + visual as u16))
            }
            NodeKind::DocumentView(doc) => {
                use crate::widgets::document_view::node::VisualLineKind;
                let visual = doc.visual_cache.lines.iter().position(|line|
                    matches!(&line.kind, VisualLineKind::Text { continuation: true, spans, .. } if spans.is_empty()))?;
                let inner = node.rect.inner(doc.border, doc.padding);
                Some((inner.x as u16, inner.y as u16 + visual as u16))
            }
            _ => None,
        }).expect("asymmetric source lines must produce alignment padding");
        right_click(&mut backend, target.0, target.1);
        assert!(
            menus.borrow().is_empty(),
            "{backend_kind:?}: padding has no source target"
        );
        assert_eq!(
            lower.borrow().len(),
            1,
            "padding remains transparent to a lower menu"
        );
    }
}

fn secondary_only_diagram(kind: u8, menus: Rc<std::cell::Cell<usize>>) -> Element {
    fn callback<T: 'static>(menus: Rc<std::cell::Cell<usize>>) -> Callback<(T, MouseEvent)> {
        Callback::new(move |_| menus.set(menus.get() + 1))
    }
    match kind {
        0 => Graph::new()
            .root(GraphNode::new("root"))
            .padding((1, 2))
            .width(Length::Px(40))
            .height(Length::Px(12))
            .on_context_menu(callback(menus))
            .into(),
        1 => Flowchart::new(FlowDirection::TopDown)
            .node("root", "root", NodeShape::Rect)
            .padding((1, 2))
            .width(Length::Px(40))
            .height(Length::Px(12))
            .on_context_menu(callback(menus))
            .into(),
        _ => SequenceDiagram::new()
            .participant("Alice")
            .participant("Bob")
            .message(SequenceMessage::new("Alice", "Bob", "hello"))
            .padding((1, 2))
            .width(Length::Px(40))
            .height(Length::Px(12))
            .on_context_menu(callback(menus))
            .into(),
    }
}

fn diagram_cell(backend: &TestBackend<View>) -> (u16, u16) {
    backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            (node.rect.y..node.rect.y.saturating_add(node.rect.h as i16)).find_map(|y| {
                (node.rect.x..node.rect.x.saturating_add(node.rect.w as i16)).find_map(|x| {
                    let hit = match &node.kind {
                        NodeKind::Graph(graph) => graph
                            .local_content_point(node.rect, x, y)
                            .and_then(|(x, y)| graph.hit_test(x, y))
                            .is_some(),
                        NodeKind::Flowchart(flow) => flow
                            .local_content_point(node.rect, x, y)
                            .and_then(|(x, y)| flow.hit_test(x, y))
                            .is_some(),
                        NodeKind::SequenceDiagram(sequence) => sequence
                            .local_content_point(node.rect, x, y)
                            .and_then(|(x, y)| sequence.hit_test(x, y))
                            .is_some(),
                        _ => false,
                    };
                    hit.then_some((x as u16, y as u16))
                })
            })
        })
        .expect("diagram has a rendered item")
}

#[test]
fn context_menu_only_diagrams_preserve_ancestor_primary_clicks() {
    for kind in 0..3 {
        let menus = Rc::new(std::cell::Cell::new(0));
        let (clicks, on_click) = capture();
        let mut backend = mount(
            MouseRegion::new()
                .child(secondary_only_diagram(kind, menus.clone()))
                .on_click(on_click),
        );
        let (x, y) = diagram_cell(&backend);
        for mouse_kind in [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            backend
                .send_mouse(MouseEvent {
                    x,
                    y,
                    kind: mouse_kind,
                    mods: KeyMods::NONE,
                })
                .unwrap();
        }
        assert_eq!(
            clicks.borrow().len(),
            1,
            "diagram {kind}: parent receives plain left click"
        );
        assert_eq!(menus.get(), 0);
        right_click(&mut backend, x, y);
        assert_eq!(
            menus.get(),
            1,
            "diagram {kind}: right click reaches item menu"
        );
        assert_eq!(clicks.borrow().len(), 1);
    }
}

#[test]
fn context_menu_only_diagrams_do_not_advertise_semantic_click() {
    use crate::automation::{AutomationId, SemanticAction};
    for kind in 0..3 {
        let element = secondary_only_diagram(kind, Default::default()).automation_id("diagram");
        let backend = mount(element);
        let tree = backend.runner.core.semantic_tree(backend.focused());
        let targets = tree.by_id(&AutomationId::new("diagram"));
        assert_eq!(targets.len(), 1);
        assert!(
            !targets[0].actions.contains(&SemanticAction::Click),
            "diagram {kind}: a secondary action is not a semantic Click"
        );
    }
}

#[test]
fn context_menu_only_diagrams_do_not_occlude_primary_targets_in_passthrough_layers() {
    for kind in 0..3 {
        let menus = Rc::new(std::cell::Cell::new(0));
        let (clicks, on_click) = capture();
        let mut backend = mount(
            ZStack::new()
                .passthrough(true)
                .child(
                    Button::new("underlying button")
                        .width(Length::Px(40))
                        .height(Length::Px(12))
                        .on_click(on_click),
                )
                .child(secondary_only_diagram(kind, menus.clone())),
        );
        let (x, y) = diagram_cell(&backend);
        for kind in [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            backend
                .send_mouse(MouseEvent {
                    x,
                    y,
                    kind,
                    mods: KeyMods::NONE,
                })
                .unwrap();
        }
        assert_eq!(
            clicks.borrow().len(),
            1,
            "diagram {kind}: ordinary picking passes through"
        );
        right_click(&mut backend, x, y);
        assert_eq!(
            menus.get(),
            1,
            "diagram {kind}: secondary picking hits the upper layer"
        );
        assert_eq!(clicks.borrow().len(), 1);
    }
}

#[test]
fn context_menu_only_regions_preserve_primary_routing_and_custom_hit_masks() {
    let (clicks, on_click) = capture();
    let (menus, on_context_menu) = capture();
    let (ancestor_menus, on_ancestor_menu) = capture();
    let mut backend = mount(
        MouseRegion::new()
            .on_click(on_click)
            .on_context_menu(on_ancestor_menu)
            .child(
                MouseRegion::new()
                    .hit_test(|x, _| x == 0)
                    .on_context_menu(on_context_menu)
                    .child(Text::new("row").width(Length::Px(4)).height(Length::Px(1))),
            ),
    );
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                x: 0,
                y: 0,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }
    assert_eq!(clicks.borrow().len(), 1);
    right_click(&mut backend, 0, 0);
    assert_eq!(menus.borrow().len(), 1);
    assert!(ancestor_menus.borrow().is_empty());
    right_click(&mut backend, 1, 0);
    assert_eq!(menus.borrow().len(), 1);
    assert_eq!(ancestor_menus.borrow().len(), 1);
}

#[test]
fn context_menu_diagrams_do_not_occlude_lower_middle_click_handlers() {
    for kind in 0..3 {
        let menus = Rc::new(std::cell::Cell::new(0));
        let (middle_clicks, on_middle_click) = capture();
        let mut backend = mount(
            ZStack::new()
                .passthrough(true)
                .child(
                    MouseRegion::new().on_middle_click(on_middle_click).child(
                        Text::new("underlying content")
                            .width(Length::Px(40))
                            .height(Length::Px(12)),
                    ),
                )
                .child(secondary_only_diagram(kind, menus.clone())),
        );
        let (x, y) = diagram_cell(&backend);
        gesture(&mut backend, x, y, MouseButton::Middle);
        assert_eq!(
            middle_clicks.borrow().len(),
            1,
            "diagram {kind}: middle click reaches lower layer"
        );
        assert_eq!(menus.get(), 0);
        right_click(&mut backend, x, y);
        assert_eq!(
            menus.get(),
            1,
            "diagram {kind}: right click still opens its menu"
        );
        assert_eq!(middle_clicks.borrow().len(), 1);
    }
}

#[test]
fn context_menu_regions_only_occlude_the_button_they_handle() {
    for top_button in [MouseButton::Right, MouseButton::Middle] {
        let (lower_right, right_callback) = capture();
        let (lower_middle, middle_callback) = capture();
        let (upper_events, upper_callback) = capture();
        let upper = MouseRegion::new().child(
            Text::new("upper")
                .width(Length::Px(12))
                .height(Length::Px(2)),
        );
        let upper = if top_button == MouseButton::Right {
            upper.on_context_menu(upper_callback)
        } else {
            upper.on_middle_click(upper_callback)
        };
        let mut backend = mount(
            ZStack::new()
                .passthrough(true)
                .child(
                    MouseRegion::new()
                        .on_context_menu(right_callback)
                        .on_middle_click(middle_callback)
                        .child(
                            Text::new("lower")
                                .width(Length::Px(12))
                                .height(Length::Px(2)),
                        ),
                )
                .child(upper),
        );
        let other_button = if top_button == MouseButton::Right {
            MouseButton::Middle
        } else {
            MouseButton::Right
        };
        gesture(&mut backend, 1, 0, other_button);
        assert!(upper_events.borrow().is_empty());
        let (expected_right, expected_middle) = if other_button == MouseButton::Right {
            (1, 0)
        } else {
            (0, 1)
        };
        assert_eq!(lower_right.borrow().len(), expected_right);
        assert_eq!(lower_middle.borrow().len(), expected_middle);
        gesture(&mut backend, 1, 0, top_button);
        assert_eq!(upper_events.borrow().len(), 1);
        assert_eq!(lower_right.borrow().len(), expected_right);
        assert_eq!(lower_middle.borrow().len(), expected_middle);
    }
}

#[test]
fn context_menu_right_drag_regions_do_not_occlude_middle_clicks() {
    let (middle_clicks, middle_callback) = capture();
    let (drags, drag_callback) = capture();
    let mut backend = mount(
        ZStack::new()
            .passthrough(true)
            .child(
                MouseRegion::new().on_middle_click(middle_callback).child(
                    Text::new("lower")
                        .width(Length::Px(12))
                        .height(Length::Px(2)),
                ),
            )
            .child(
                MouseRegion::new()
                    .on_right_drag_start(drag_callback)
                    .drag_threshold(1, 1)
                    .child(
                        Text::new("upper")
                            .width(Length::Px(12))
                            .height(Length::Px(2)),
                    ),
            ),
    );
    gesture(&mut backend, 1, 0, MouseButton::Middle);
    assert_eq!(middle_clicks.borrow().len(), 1);
    assert!(drags.borrow().is_empty());
    for (kind, x) in [
        (MouseKind::Down(MouseButton::Right), 1),
        (MouseKind::Drag(MouseButton::Right), 3),
        (MouseKind::Up(MouseButton::Right), 3),
    ] {
        backend
            .send_mouse(MouseEvent {
                x,
                y: 0,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }
    assert_eq!(drags.borrow().len(), 1);
    assert_eq!(middle_clicks.borrow().len(), 1);
}

struct GatedDragHarness {
    backend: TestBackend<View>,
    menus: Captured<crate::core::event::MouseRegionEvent>,
    drags: Captured<crate::core::event::MouseDragEvent>,
    x: u16,
    y: u16,
}

fn gated_drag_harness(overlay: bool) -> GatedDragHarness {
    let (menus, on_menu) = capture();
    let (drags, on_drag) = capture();
    let lower = MouseRegion::new().on_context_menu(on_menu).child(
        Text::new("lower")
            .width(Length::Px(40))
            .height(Length::Px(12)),
    );
    let upper = MouseRegion::new()
        .on_right_drag_start(on_drag)
        .right_drag_requires_mods(KeyMods::ALT)
        .drag_threshold(1, 1)
        .child(
            Text::new("upper")
                .width(Length::Px(12))
                .height(Length::Px(2)),
        );
    let upper: Element = if overlay {
        Popover::new()
            .open(true)
            .capture_focus(false)
            .capture_pointer(false)
            .anchor(Some((0, 0)))
            .content(upper)
            .into()
    } else {
        upper.into()
    };
    let backend = mount(ZStack::new().passthrough(true).child(lower).child(upper));
    let rect = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| match &node.kind {
            NodeKind::MouseRegion(region)
                if region.right_drag_required_mods == Some(KeyMods::ALT) =>
            {
                Some(node.rect)
            }
            _ => None,
        })
        .expect("gated drag has a realized target");
    GatedDragHarness {
        backend,
        menus,
        drags,
        x: rect.x as u16 + 1,
        y: rect.y as u16,
    }
}

#[test]
fn context_menu_modifier_gated_drags_preserve_layer_and_overlay_passthrough() {
    for overlay in [false, true] {
        let mut probe = gated_drag_harness(overlay);
        for mods in [KeyMods::NONE, KeyMods::CTRL] {
            for kind in [
                MouseKind::Down(MouseButton::Right),
                MouseKind::Up(MouseButton::Right),
            ] {
                probe
                    .backend
                    .send_mouse(MouseEvent {
                        x: probe.x,
                        y: probe.y,
                        kind,
                        mods,
                    })
                    .unwrap();
            }
            assert_eq!(
                probe.menus.borrow().len(),
                if mods == KeyMods::NONE { 1 } else { 2 },
                "overlay={overlay}: an ineligible drag must not hide the lower menu"
            );
            assert!(probe.drags.borrow().is_empty());
        }
        for mods in [
            KeyMods::ALT,
            KeyMods {
                ctrl: true,
                ..KeyMods::ALT
            },
        ] {
            for (kind, x) in [
                (MouseKind::Down(MouseButton::Right), probe.x),
                (MouseKind::Drag(MouseButton::Right), probe.x + 2),
                (MouseKind::Up(MouseButton::Right), probe.x + 2),
            ] {
                probe
                    .backend
                    .send_mouse(MouseEvent {
                        x,
                        y: probe.y,
                        kind,
                        mods,
                    })
                    .unwrap();
            }
        }
        assert_eq!(
            probe.drags.borrow().len(),
            2,
            "overlay={overlay}: Alt and extra modifiers allow the upper drag"
        );
        assert_eq!(probe.menus.borrow().len(), 2);
    }
}

#[test]
fn context_menu_on_a_gated_drag_region_does_not_require_drag_modifiers() {
    let (menus, on_menu) = capture();
    let (drags, on_drag) = capture();
    let mut backend = mount(
        MouseRegion::new()
            .on_context_menu(on_menu)
            .on_right_drag_start(on_drag)
            .right_drag_requires_mods(KeyMods::ALT)
            .child(Text::new("row").width(Length::Px(12)).height(Length::Px(2))),
    );
    for mods in [KeyMods::NONE, KeyMods::ALT] {
        for kind in [
            MouseKind::Down(MouseButton::Right),
            MouseKind::Up(MouseButton::Right),
        ] {
            backend
                .send_mouse(MouseEvent {
                    x: 1,
                    y: 0,
                    kind,
                    mods,
                })
                .unwrap();
        }
    }
    assert_eq!(menus.borrow().len(), 2);
    assert!(drags.borrow().is_empty());
}

fn context_menu_counter<T: 'static>() -> (Rc<std::cell::Cell<usize>>, Callback<T>) {
    let count = Rc::new(std::cell::Cell::new(0));
    let sink = count.clone();
    (count, Callback::new(move |_| sink.set(sink.get() + 1)))
}

fn layered_context_menu(
    upper: impl Into<Element>,
) -> (
    TestBackend<View>,
    Captured<crate::core::event::MouseRegionEvent>,
) {
    let (lower, callback) = capture();
    let backend = mount(
        ZStack::new()
            .passthrough(true)
            .child(
                MouseRegion::new().on_context_menu(callback).child(
                    Text::new("lower")
                        .width(Length::Px(60))
                        .height(Length::Px(24)),
                ),
            )
            .child(VStack::new().child(upper)),
    );
    (backend, lower)
}

#[test]
fn context_menu_list_rejected_points_reach_lower_passthrough_handler() {
    for (overflow, overlay) in [(false, false), (true, false), (true, true)] {
        let (upper, callback) = context_menu_counter();
        let mut items = vec![ListItem::header("section"), ListItem::new("one")];
        if overflow {
            items.extend((0..20).map(|i| ListItem::new(format!("row {i}"))));
        }
        let list = List::new()
            .items(items)
            .focusable(false)
            .scroll_wheel(false)
            .border(true)
            .padding((1, 1))
            .width(Length::Px(20))
            .height(Length::Px(8))
            .scrollbar(true)
            .scrollbar_config(ScrollbarConfig::new().gap(2))
            .on_context_menu(callback);
        let element: Element = if overlay {
            Popover::new()
                .open(true)
                .capture_focus(false)
                .capture_pointer(false)
                .anchor(Some((0, 0)))
                .content(list)
                .into()
        } else {
            list.into()
        };
        let (mut backend, lower) = layered_context_menu(element);
        let (rect, content, inner) = backend
            .runner
            .core
            .tree
            .iter()
            .find_map(|node| {
                let NodeKind::List(list) = &node.kind else {
                    return None;
                };
                Some((
                    node.rect,
                    list.content_rect(node.rect, None),
                    node.rect.inner(list.border, list.padding),
                ))
            })
            .unwrap();
        let row_y = content.y + 1;
        right_click(&mut backend, content.x as u16, row_y as u16);
        assert_eq!(upper.get(), 1);
        assert!(lower.borrow().is_empty());
        let mut rejected = vec![(rect.x, row_y), (rect.x + 1, row_y), (content.x, content.y)];
        if overflow {
            rejected.extend([
                (content.x + content.w as i16, row_y),
                (inner.x + inner.w as i16 - 1, row_y),
            ]);
        } else {
            rejected.push((content.x, content.y + 3));
        }
        for (index, (x, y)) in rejected.into_iter().enumerate() {
            right_click(&mut backend, x as u16, y as u16);
            assert_eq!(
                upper.get(),
                1,
                "overflow={overflow}, overlay={overlay}, rejected ({x},{y})"
            );
            assert_eq!(
                lower.borrow().len(),
                index + 1,
                "overflow={overflow}, overlay={overlay}, transparent ({x},{y})"
            );
        }
    }
}

#[test]
fn context_menu_table_rejected_points_reach_lower_passthrough_handler() {
    let (upper, callback) = context_menu_counter();
    let rows = [
        TableRow::section("section"),
        TableRow::new(["one"]),
        TableRow::separator(),
    ]
    .into_iter()
    .chain((0..20).map(|i| TableRow::new([format!("row {i}")])));
    let (mut backend, lower) = layered_context_menu(
        Table::new()
            .header(TableRow::new(["header"]))
            .rows(rows)
            .row_gap(1)
            .focusable(false)
            .border(true)
            .padding((1, 1))
            .width(Length::Px(20))
            .height(Length::Px(12))
            .scrollbar(true)
            .scrollbar_config(ScrollbarConfig::new().gap(2))
            .on_context_menu(callback),
    );
    let (rect, content, inner) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::Table(table) = &node.kind else {
                return None;
            };
            Some((
                node.rect,
                table.content_rect(node.rect, None),
                node.rect.inner(table.border, table.padding),
            ))
        })
        .unwrap();
    let row_y = content.y + 4;
    right_click(&mut backend, content.x as u16, row_y as u16);
    assert_eq!(upper.get(), 1);
    for (index, (x, y)) in [
        (rect.x, row_y),
        (rect.x + 1, row_y),
        (content.x, content.y),
        (content.x, content.y + 2),
        (content.x, content.y + 6),
        (content.x, content.y + 5),
        (content.x + content.w as i16, row_y),
        (inner.x + inner.w as i16 - 1, row_y),
    ]
    .into_iter()
    .enumerate()
    {
        right_click(&mut backend, x as u16, y as u16);
        assert_eq!(upper.get(), 1, "rejected ({x},{y})");
        assert_eq!(lower.borrow().len(), index + 1, "transparent ({x},{y})");
    }
}

#[test]
fn context_menu_input_chrome_reaches_lower_passthrough_handler() {
    let (upper, callback) = context_menu_counter();
    let (mut backend, lower) = layered_context_menu(
        Input::new("one")
            .focusable(false)
            .border(true)
            .padding((1, 2))
            .width(Length::Px(20))
            .height(Length::Px(5))
            .on_context_menu(callback),
    );
    let (rect, inner) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::Input(input) = &node.kind else {
                return None;
            };
            Some((node.rect, node.rect.inner(input.border, input.padding)))
        })
        .unwrap();
    right_click(&mut backend, inner.x as u16, inner.y as u16);
    assert_eq!(upper.get(), 1);
    for (index, x) in [rect.x, rect.x + 1].into_iter().enumerate() {
        right_click(&mut backend, x as u16, inner.y as u16);
        assert_eq!(upper.get(), 1);
        assert_eq!(lower.borrow().len(), index + 1);
    }
}

#[test]
fn context_menu_text_area_chrome_reaches_lower_passthrough_handler() {
    let (upper, callback) = context_menu_counter();
    let (mut backend, lower) = layered_context_menu(
        TextArea::new(
            (0..30)
                .map(|_| "a long line with enough words to scroll horizontally")
                .collect::<Vec<_>>()
                .join("\n"),
        )
        .focusable(false)
        .scroll_wheel(false)
        .border(true)
        .padding((1, 1))
        .line_numbers(true)
        .width(Length::Px(24))
        .height(Length::Px(9))
        .wrap(false)
        .h_scrollbar(true)
        .scrollbar(true)
        .scrollbar_config(ScrollbarConfig::new().gap(2))
        .on_context_menu(callback),
    );
    let (rect, content, inner) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::TextArea(area) = &node.kind else {
                return None;
            };
            Some((
                node.rect,
                area.content_rect(node.rect),
                node.rect.inner(area.border, area.padding),
            ))
        })
        .unwrap();
    right_click(&mut backend, content.x as u16, content.y as u16);
    assert_eq!(upper.get(), 1);
    for (index, (x, y)) in [
        (rect.x, content.y),
        (rect.x + 1, content.y),
        (inner.x, content.y),
        (content.x + content.w as i16, content.y),
        (content.x, content.y + content.h as i16),
    ]
    .into_iter()
    .enumerate()
    {
        right_click(&mut backend, x as u16, y as u16);
        assert_eq!(upper.get(), 1, "rejected ({x},{y})");
        assert_eq!(lower.borrow().len(), index + 1, "transparent ({x},{y})");
    }
}

#[test]
fn context_menu_document_blank_rows_reach_lower_passthrough_handler() {
    let (upper, callback) = context_menu_counter();
    let (mut backend, lower) = layered_context_menu(
        DocumentView::new("one\ntwo")
            .focusable(false)
            .scroll_wheel(false)
            .scrollbar(false)
            .h_scrollbar(false)
            .border(true)
            .padding((1, 1))
            .width(Length::Px(20))
            .height(Length::Px(9))
            .on_context_menu(callback),
    );
    let (rect, x, y) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::DocumentView(doc) = &node.kind else {
                return None;
            };
            let layout = doc.content_layout(node.rect.inner(doc.border, doc.padding));
            Some((node.rect, layout.content_x, layout.content_y))
        })
        .unwrap();
    right_click(&mut backend, x as u16, y as u16);
    assert_eq!(upper.get(), 1);
    for (index, (x, y)) in [(rect.x, y), (rect.x + 1, y), (x, y + 3)]
        .into_iter()
        .enumerate()
    {
        right_click(&mut backend, x as u16, y as u16);
        assert_eq!(upper.get(), 1);
        assert_eq!(lower.borrow().len(), index + 1);
    }
}

#[test]
fn context_menu_rows_use_parent_integrated_scrollbar_geometry_when_picking() {
    for table in [false, true] {
        let config = ScrollbarConfig::new()
            .variant(ScrollbarVariant::Integrated)
            .gap(2);
        let (upper, widget): (Rc<std::cell::Cell<usize>>, Element) = if table {
            let (count, callback) = context_menu_counter();
            (
                count,
                Table::new()
                    .rows((0..20).map(|i| TableRow::new([format!("row {i}")])))
                    .border(false)
                    .focusable(false)
                    .scrollbar(true)
                    .scrollbar_config(config)
                    .on_context_menu(callback)
                    .into(),
            )
        } else {
            let (count, callback) = context_menu_counter();
            (
                count,
                List::new()
                    .items((0..20).map(|i| ListItem::new(format!("row {i}"))))
                    .border(false)
                    .focusable(false)
                    .scroll_wheel(false)
                    .scrollbar(true)
                    .scrollbar_config(config)
                    .on_context_menu(callback)
                    .into(),
            )
        };
        let (mut backend, lower) = layered_context_menu(
            Frame::new()
                .width(Length::Px(20))
                .height(Length::Px(8))
                .child(widget),
        );
        let (x, y) = backend
            .runner
            .core
            .tree
            .iter()
            .find_map(|node| {
                if !matches!(node.kind, NodeKind::List(_) | NodeKind::Table(_)) {
                    return None;
                }
                assert!(
                    backend
                        .runner
                        .core
                        .tree
                        .ancestor_frame_integrated_vscrollbar_x(node.parent)
                        .is_some()
                );
                Some((node.rect.x + node.rect.w as i16 - 1, node.rect.y))
            })
            .unwrap();
        right_click(&mut backend, x as u16, y as u16);
        assert_eq!(
            upper.get(),
            1,
            "table={table}: last content column is still a row target"
        );
        assert!(lower.borrow().is_empty());
    }
}

#[cfg(feature = "terminal")]
#[test]
fn context_menu_terminal_chrome_reaches_lower_passthrough_handler() {
    let (upper, callback) = context_menu_counter();
    let (mut backend, lower) = layered_context_menu(
        Terminal::new()
            .snapshot(TerminalRenderSnapshot {
                text: "terminal".into(),
                total_scrollback_rows: 20,
                ..Default::default()
            })
            .border(true)
            .padding((1, 1))
            .width(Length::Px(20))
            .height(Length::Px(8))
            .focusable(false)
            .scroll_wheel(false)
            .scrollbar(true)
            .scrollbar_config(ScrollbarConfig::new().gap(2))
            .on_context_menu(callback),
    );
    let (rect, content) = backend
        .runner
        .core
        .tree
        .iter()
        .find_map(|node| {
            let NodeKind::Terminal(term) = &node.kind else {
                return None;
            };
            Some((
                node.rect,
                crate::utils::scrollbar::vertical_scrollbar_content_rect(
                    node.rect.inner(term.border, term.padding),
                    term.scrollbar && term.total_scrollback_rows > 0,
                    term.border,
                    term.scrollbar_variant,
                    term.scrollbar_gap,
                    false,
                ),
            ))
        })
        .unwrap();
    right_click(&mut backend, content.x as u16, content.y as u16);
    assert_eq!(upper.get(), 1);
    for (index, x) in [rect.x, rect.x + 1, content.x + content.w as i16]
        .into_iter()
        .enumerate()
    {
        right_click(&mut backend, x as u16, content.y as u16);
        assert_eq!(upper.get(), 1);
        assert_eq!(lower.borrow().len(), index + 1);
    }
}

#[test]
fn context_menu_yields_modifiers_an_ancestor_captures() {
    let (menus, on_menu) = capture();
    let (drags, on_drag) = capture();
    let (nested_drags, on_nested_drag) = capture();
    let mut backend = mount(
        MouseRegion::new()
            .capture_requires_mods(KeyMods::ALT)
            .right_drag_requires_mods(KeyMods::ALT)
            .drag_threshold(1, 1)
            .on_right_drag_start(on_drag)
            .child(
                MouseRegion::new()
                    .on_right_drag_start(on_nested_drag)
                    .child(
                        MouseRegion::new()
                            .on_context_menu(on_menu)
                            .child(resize_border()),
                    ),
            ),
    );
    for mods in [KeyMods::NONE, KeyMods::ALT] {
        right_drag(&mut backend, 1, 4, mods);
    }
    assert_eq!(
        menus.borrow().len(),
        1,
        "only the plain press opens the menu"
    );
    assert_eq!(
        drags.borrow().len(),
        1,
        "Alt keeps the window's resize drag"
    );
    assert!(nested_drags.borrow().is_empty());
}

#[test]
fn context_menu_modifier_capture_respects_the_ancestor_hit_area() {
    for use_mask in [false, true] {
        let (menus, on_menu) = capture();
        let (drags, on_drag) = capture();
        let wrapper = MouseRegion::new()
            .capture_requires_mods(KeyMods::ALT)
            .right_drag_requires_mods(KeyMods::ALT)
            .drag_threshold(1, 1)
            .on_right_drag_start(on_drag)
            .child(
                MouseRegion::new()
                    .on_context_menu(on_menu)
                    .child(resize_border()),
            );
        let wrapper = if use_mask {
            wrapper.cell_mask(std::sync::Arc::new(crate::CellMask {
                origin: (1, 0),
                w: 1,
                h: 1,
                bits: [1].into(),
            }))
        } else {
            wrapper.hit_test(|x, y| x == 1 && y == 0)
        };
        let mut backend = mount(wrapper);

        right_drag(&mut backend, 4, 1, KeyMods::ALT);
        assert_eq!(menus.borrow().len(), 1, "use_mask={use_mask}");
        assert!(drags.borrow().is_empty(), "use_mask={use_mask}");

        right_drag(&mut backend, 1, 4, KeyMods::ALT);
        assert_eq!(menus.borrow().len(), 1, "use_mask={use_mask}");
        assert_eq!(drags.borrow().len(), 1, "use_mask={use_mask}");
    }
}

#[test]
fn context_menu_right_drag_fallback_respects_ancestor_hit_test() {
    let (drags, on_drag) = capture();
    let mut backend = mount(
        MouseRegion::new()
            .hit_test(|x, _| x == 1)
            .on_right_drag_start(on_drag)
            .child(
                MouseRegion::new()
                    .on_click(Callback::new(|_| {}))
                    .child(resize_border()),
            ),
    );

    right_drag(&mut backend, 4, 1, KeyMods::ALT);
    assert!(drags.borrow().is_empty());

    right_drag(&mut backend, 1, 4, KeyMods::ALT);
    assert_eq!(drags.borrow().len(), 1);
}

fn resize_border() -> Text {
    Text::new("border")
        .width(Length::Px(12))
        .height(Length::Px(2))
}

fn right_drag(backend: &mut TestBackend<View>, from_x: u16, to_x: u16, mods: KeyMods) {
    for (kind, x) in [
        (MouseKind::Down(MouseButton::Right), from_x),
        (MouseKind::Drag(MouseButton::Right), to_x),
        (MouseKind::Up(MouseButton::Right), to_x),
    ] {
        backend
            .send_mouse(MouseEvent {
                x,
                y: 0,
                kind,
                mods,
            })
            .unwrap();
    }
}
