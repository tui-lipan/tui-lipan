use std::cell::{Cell, RefCell};
use std::rc::Rc;
use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{
    AccordionExpansion, AccordionExpansionEvent, DraggableTabReorderIdEvent, TabIdEvent,
};
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, Selector, SemanticAction, SemanticRole,
    TestBackend, VisibilityAnimation,
};

struct View(Element);
impl Component for View {
    type State = ();
    type Message = ();
    type Properties = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone()
    }
}

fn session(view: impl Into<Element>) -> AutomationSession<View> {
    AutomationSession::new(
        View(view.into()),
        AutomationOptions::default().viewport(80, 10),
    )
    .unwrap()
}

fn press(session: &mut AutomationSession<View>, code: KeyCode, mods: KeyMods) {
    session
        .execute(AutomationStep::key(KeyEvent::new(code, mods)))
        .unwrap();
}

#[test]
fn actions_and_disabled_documents_never_become_navigation_targets() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let record = |kind| {
        let events = events.clone();
        Callback::new(move |e: TabIdEvent| events.borrow_mut().push((kind, e.id, e.index)))
    };
    let bar = || {
        DraggableTabBar::new()
            .focusable(true)
            .tab(DraggableTab::action("new").id("new"))
            .tab(
                DraggableTab::new("fixed")
                    .id("a")
                    .reorderable(false)
                    .closeable(true),
            )
            .tab(DraggableTab::action("menu").id("menu"))
            .tab(
                DraggableTab::new("locked")
                    .id("b")
                    .disabled(true)
                    .closeable(true),
            )
            .tab(DraggableTab::new("last").id("c"))
            .tab(DraggableTab::action("+").id("plus"))
            .on_select_id(record("select"))
            .on_action_id(record("action"))
            .on_close_id(record("close"))
    };
    let focus = AutomationStep::focus(Selector::role(SemanticRole::TabList));
    let mut s = session(bar().selected_id(None));
    s.execute(focus.clone()).unwrap();
    let nodes = &s.snapshot().semantics;
    let new = nodes
        .nodes()
        .find(|n| n.name.as_deref() == Some("new"))
        .unwrap();
    assert_eq!((new.role, new.selected), (SemanticRole::Button, None));
    assert_eq!(new.actions, [SemanticAction::Click]);
    assert!(nodes.nodes().all(|n| n.selected != Some(true)));
    for code in [KeyCode::Home, KeyCode::Right, KeyCode::Left, KeyCode::End] {
        press(&mut s, code, KeyMods::NONE);
    }
    assert_eq!(
        &*events.borrow(),
        &[
            ("select", "a".into(), 1),
            ("select", "a".into(), 1),
            ("select", "c".into(), 4),
            ("select", "c".into(), 4)
        ]
    );
    events.borrow_mut().clear();
    let mut s = session(bar().selected_id(ItemId::from("a")));
    s.execute(focus.clone()).unwrap();
    press(&mut s, KeyCode::Right, KeyMods::NONE);
    press(&mut s, KeyCode::Char('w'), KeyMods::CTRL);
    press(&mut s, KeyCode::Char('2'), KeyMods::ALT);
    s.execute(AutomationStep::click(
        Selector::role(SemanticRole::Button).name("+"),
    ))
    .unwrap();
    assert_eq!(
        &*events.borrow(),
        &[
            ("select", "c".into(), 4),
            ("close", "a".into(), 1),
            ("action", "menu".into(), 2),
            ("action", "plus".into(), 5)
        ]
    );
    let mut s = session(bar().selected_id(ItemId::from("b")).selected(1));
    let locked = s
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.name.as_deref() == Some("locked"))
        .unwrap();
    assert_eq!(locked.selected, Some(true));
    assert!(!locked.enabled && locked.actions.is_empty());
    s.execute(focus).unwrap();
    press(&mut s, KeyCode::Delete, KeyMods::NONE);
    press(&mut s, KeyCode::Left, KeyMods::NONE);
    assert_eq!(&events.borrow()[4..], &[("select", "a".into(), 1)]);
}

#[test]
fn id_only_context_menus_distinguish_actions_blank_space_and_unidentified_rows() {
    let events = Rc::new(RefCell::new(Vec::new()));
    let tabs = events.clone();
    let bar = rsx! {
        DraggableTabBar {
            tab: DraggableTab::action("new").id("create"),
            on_context_menu_id: Callback::new(move |(tab, mouse): (Option<TabIdEvent>, MouseEvent)| {
                tabs.borrow_mut().push((tab.map(|tab| tab.id), mouse.x))
            }),
        }
    };
    let rows = events.clone();
    let view = ui! {
        VStack::new() => {
            bar,
            Table::new()
                .rows([TableRow::new(["one"]), TableRow::new(["two"]).id("two")])
                .on_context_menu_id(
                    Callback::new(move |(row, mouse): (tui_lipan::TableRowEvent, MouseEvent)| {
                        rows.borrow_mut().push((row.id, mouse.x))
                    }),
                ),
        }
    };
    let mut backend = TestBackend::new(View(view));
    backend.render();
    for (x, y) in [(1, 0), (25, 0), (2, 1), (3, 2)] {
        for kind in [
            MouseKind::Down(MouseButton::Right),
            MouseKind::Up(MouseButton::Right),
        ] {
            backend
                .send_mouse(MouseEvent {
                    kind,
                    x,
                    y,
                    mods: KeyMods::NONE,
                })
                .unwrap();
        }
    }
    assert_eq!(
        &*events.borrow(),
        &[
            (Some("create".into()), 1),
            (None, 25),
            (None, 2),
            (Some("two".into()), 3)
        ]
    );
}

#[test]
fn action_only_strip_has_no_implicit_selection() {
    let mut s = session(rsx! {
        DraggableTabBar {
            focusable: true,
            tab: DraggableTab::action("+").id("new"),
            tab: DraggableTab::action("…").disabled(true),
            on_select_id: Callback::new(|_| panic!("action selected by ID")),
            on_select: Callback::new(|_| panic!("action selected")),
            on_action: Callback::new(|_| panic!("disabled action invoked")),
        }
    });
    s.execute(AutomationStep::focus(Selector::role(SemanticRole::TabList)))
        .unwrap();
    press(&mut s, KeyCode::Char('2'), KeyMods::ALT);
    for code in [KeyCode::Left, KeyCode::Right, KeyCode::Home, KeyCode::End] {
        press(&mut s, code, KeyMods::NONE);
    }
    assert!(!s.snapshot().semantics.nodes().any(|n| n.selected.is_some()));
}

#[test]
fn keyboard_reorder_respects_fixed_and_action_barriers() {
    let moves = Rc::new(RefCell::new(Vec::new()));
    let sink = moves.clone();
    let bar = DraggableTabBar::new()
        .focusable(true)
        .tabs([
            DraggableTab::new("pin").id(0usize).reorderable(false),
            DraggableTab::new("A").id(1usize),
            DraggableTab::new("B").id(2usize),
            DraggableTab::action("+"),
        ])
        .selected_id(ItemId::from(1usize))
        .on_reorder_id(Callback::new(move |e: DraggableTabReorderIdEvent| {
            sink.borrow_mut().push((e.id, e.reorder.from, e.reorder.to))
        }));
    let mut backend = TestBackend::new(View(bar.into()));
    backend.render();
    backend.focus_next();
    for code in [KeyCode::Left, KeyCode::Right] {
        backend
            .send_key(KeyEvent::new(code, KeyMods::SHIFT))
            .unwrap();
    }
    assert_eq!(&*moves.borrow(), &[(ItemId::from(1usize), 1, 2)]);
}

#[test]
fn simple_tabs_keep_id_control_separate_from_indices_and_skip_disabled_hits() {
    let selected = Rc::new(Cell::new(None));
    let sink = selected.clone();
    let base = Tabs::new()
        .focusable(true)
        .on_select(Callback::new(move |e: TabsEvent| sink.set(Some(e.index))))
        .tabs([
            Tab::new("A").id("a"),
            Tab::new("B").disabled(true).id("b"),
            Tab::new("C").id("c"),
        ]);
    let current = |bar| {
        session(bar)
            .snapshot()
            .semantics
            .nodes()
            .find(|n| n.selected == Some(true))
            .and_then(|n| n.name.clone())
    };
    assert_eq!(current(base.clone().selected(2)).as_deref(), Some("C"));
    assert_eq!(current(base.clone().selected(1).selected_id(None)), None);
    assert_eq!(
        current(base.clone().selected_id(ItemId::from("missing"))),
        None
    );
    let controlled = base.clone().selected_id(ItemId::from("c"));
    assert_eq!(current(controlled.clone().tab(Tab::new("D").id("c"))), None);
    assert_eq!(
        current(controlled.tabs([Tab::new("moved").id("c"), Tab::new("A").id("a")])).as_deref(),
        Some("moved")
    );
    let mut b = TestBackend::new(View(base.into()));
    b.render();
    b.focus_next();
    for x in [5, 9] {
        for kind in [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            b.send_mouse(MouseEvent {
                x,
                y: 0,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
        }
        assert_eq!(selected.get(), if x == 5 { None } else { Some(2) });
    }
    selected.set(None);
    b.send_key(KeyEvent::new(KeyCode::Right, KeyMods::NONE))
        .unwrap();
    assert_eq!(selected.get(), Some(2));
}

#[test]
fn draggable_selection_follows_identity_through_reorder_removal_and_resize() {
    let view = |names: &[&str]| {
        DraggableTabBar::new()
            .focusable(true)
            .tabs(names.iter().map(|&name| DraggableTab::new(name).id(name)))
            .selected_id(ItemId::from("editor"))
            .active_style(Style::new().bg(Color::Blue))
            .on_select(Callback::new(|_| panic!("model changes must be silent")))
            .key("documents")
    };
    let mut b = TestBackend::new(View(view(&["editor", "settings"])));
    b.render();
    b.focus_next();
    for (width, labels, expected) in [
        (24, vec!["settings", "logs", "history", "editor"], true),
        (24, vec!["settings", "logs", "history"], false),
        (48, vec!["settings", "editor", "logs"], true),
    ] {
        b.set_viewport(Rect {
            x: 0,
            y: 0,
            w: width,
            h: 2,
        });
        b.component_mut().0 = view(&labels);
        b.render();
        assert_eq!(b.focused_key(), Some(&"documents".into()));
        let frame = b.capture_frame();
        let line = &frame.to_fixed_grid_lines()[0];
        let active: String = (0..width)
            .map(|x| frame.cell(x, 0))
            .filter(|cell| cell.bg == Color::Blue)
            .map(|cell| cell.symbol.as_str())
            .collect();
        assert_eq!(
            active.trim(),
            if expected { "editor" } else { "" },
            "{line}"
        );
    }
}

#[test]
fn exclusive_accordion_renders_first_and_requests_without_committing() {
    let request = Rc::new(Cell::new(None));
    let sink = request.clone();
    let mut s = session(
        Accordion::new()
            .exclusive(true)
            .focusable(true)
            .item(AccordionItem::new("First", Text::new("body one")).expanded(true))
            .item(AccordionItem::new("Second", Button::new("body two")).expanded(true))
            .on_toggle(Callback::new(move |i| sink.set(Some(i)))),
    );
    let frame = s.snapshot().frame.plain_text();
    assert!(frame.contains("body one") && !frame.contains("body two"));
    let second = s
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.expanded == Some(false))
        .unwrap();
    let name = second.name.clone().unwrap();
    s.execute(AutomationStep::focus(
        Selector::role(SemanticRole::Button).name(name),
    ))
    .unwrap();
    press(&mut s, KeyCode::Enter, KeyMods::NONE);
    assert_eq!(request.get(), Some(1));
    assert!(s.snapshot().frame.plain_text().contains("body one"));
}

struct Sections;
impl Component for Sections {
    type Properties = ();
    type Message = AccordionExpansionEvent;
    type State = AccordionExpansion;
    fn create_state(&self, _: &()) -> Self::State {
        AccordionExpansion::Single(Some("a".into()))
    }
    fn update(&mut self, event: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = event.next;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        ui! {
            Accordion::new()
                .focusable(true)
                .expansion(ctx.state.clone())
                .animation(VisibilityAnimation::new())
                .on_expansion(ctx.link().callback(|event| event))
                .item(AccordionItem::new("A", Button::new("old").key("old")).id("a"))
                .item(AccordionItem::new("B", Button::new("new").key("new")).id("b"))
        }
    }
}

#[test]
fn single_expansion_retires_focus_immediately_and_multi_preserves_other_ids() {
    let mut b = TestBackend::new(Sections);
    b.render();
    b.advance_frame(std::time::Duration::from_secs(1));
    assert!(b.focus_key(&"old".into()));
    b.focus_next();
    b.send_key(KeyEvent::new(KeyCode::Enter, KeyMods::NONE))
        .unwrap();
    assert_eq!(b.state(), &AccordionExpansion::Single(Some("b".into())));
    assert!(!b.focus_key(&"old".into()));
    b.advance_frame(std::time::Duration::from_secs(1));
    assert!(b.focus_key(&"new".into()));
    *b.state_mut() = AccordionExpansion::Multi(["b".into(), "filtered".into()].into());
    b.render();
    b.focus_prev();
    b.send_key(KeyEvent::new(KeyCode::Enter, KeyMods::NONE))
        .unwrap();
    assert_eq!(
        b.state(),
        &AccordionExpansion::Multi(["filtered".into()].into())
    );
}
