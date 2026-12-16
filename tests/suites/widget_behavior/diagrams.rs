use std::cell::RefCell;
use std::rc::Rc;
use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, ClassDiagramTheme, ClassRelation,
    ErAttribute, ErDiagramTheme, ErEntity, FlowchartNodeEvent, GanttDate, GanttError, GanttSpec,
    PanEvent, Selector, SemanticLive, SemanticRole, SequenceItemEvent, SequenceItemPath,
    StateDiagramTheme, StateNodeEvent, StateSpec, StateTransition, TestBackend,
};

struct View(Element);

impl Component for View {
    type Message = ();
    type Properties = ();
    type State = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::render()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone()
    }
}

fn recorder<T: 'static>() -> (Rc<RefCell<Vec<T>>>, Callback<T>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let out = events.clone();
    (events, Callback::new(move |e| out.borrow_mut().push(e)))
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyMods::NONE)
}

fn session(view: impl Into<Element>) -> AutomationSession<View> {
    AutomationSession::new(
        View(view.into()),
        AutomationOptions::default().viewport(72, 28),
    )
    .unwrap()
}

fn value(session: &AutomationSession<View>) -> &str {
    session
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.role == SemanticRole::Image)
        .unwrap()
        .value
        .as_ref()
        .unwrap()
        .text
        .as_deref()
        .unwrap()
}

fn flow() -> Flowchart {
    Flowchart::new(FlowDirection::LeftRight)
        .node("a", "Alpha", NodeShape::Rect)
        .node("b", "Beta", NodeShape::Rect)
        .node("c", "Alone", NodeShape::Rect)
        .edge(FlowchartEdge::solid("a", "b").label("submit"))
        .edge(FlowchartEdge::solid("b", "a").label("retry"))
}

#[test]
fn cycles_keep_their_direction_and_disconnected_nodes_are_reachable() {
    let (events, activate) = recorder::<FlowchartNodeEvent>();
    let (moves, focus) = recorder::<FlowchartNodeEvent>();
    let mut app = session(
        flow()
            .on_node_focus(focus)
            .on_node_activate(activate)
            .automation_id("chart")
            .semantic_name("Review"),
    );
    app.execute(AutomationStep::focus(Selector::id("chart")))
        .unwrap();
    let node = app
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.focused)
        .unwrap();
    assert_eq!(node.name.as_deref(), Some("Review"));
    assert_eq!(node.live, SemanticLive::Polite);
    assert!(node.description.as_ref().unwrap().contains("Alone"));
    assert!(value(&app).contains("Beta → Alpha (retry)"));
    for k in [
        KeyCode::Right,
        KeyCode::Enter,
        KeyCode::Right,
        KeyCode::End,
        KeyCode::Char(' '),
    ] {
        app.execute(AutomationStep::key(key(k))).unwrap();
    }
    assert!(value(&app).contains("Alone"));
    assert_eq!(
        moves
            .borrow()
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["b", "a", "c"]
    );
    assert_eq!(
        events
            .borrow()
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["b", "c"]
    );
}

#[test]
fn sequence_steps_include_self_messages_aliases_and_annotations() {
    let (events, activate) = recorder::<SequenceItemEvent>();
    let mut app = session(
        SequenceDiagram::new()
            .participant("Caller")
            .participant_aliased("db", "Store")
            .message(SequenceMessage::sync("Caller", "db", "fetch"))
            .self_msg("db", "refresh")
            .note_over(["db"], "cache note")
            .message(SequenceMessage::reply("db", "Caller", "ok"))
            .on_item_activate(activate)
            .automation_id("trace"),
    );
    app.execute(AutomationStep::focus(Selector::id("trace")))
        .unwrap();
    for (code, expected) in [
        (KeyCode::Right, "Participant Store"),
        (KeyCode::Down, "Caller → Store (fetch)"),
        (KeyCode::Down, "Store → Store (refresh)"),
        (KeyCode::Enter, "refresh"),
        (KeyCode::PageDown, "cache note"),
        (KeyCode::Down, "Store → Caller (ok)"),
        (KeyCode::Up, "refresh"),
        (KeyCode::Up, "fetch"),
    ] {
        app.execute(AutomationStep::key(key(code))).unwrap();
        assert!(value(&app).contains(expected), "{code:?} {}", value(&app));
    }
    assert_eq!(events.borrow()[0].path, SequenceItemPath::SelfMessage(1));
}

#[test]
fn state_focus_survives_relayout_and_is_independent_of_current_state() {
    let (events, activate) = recorder::<StateNodeEvent>();
    let diagram = StateDiagram::new()
        .state("Idle")
        .state("Busy")
        .start_to("Idle")
        .transition("Idle", "Busy", Some("run".into()))
        .current_state("Idle")
        .emphasize_state("Idle", Style::new().fg(Color::Green))
        .state_focus_style(Style::new().bg(Color::Blue))
        .theme(StateDiagramTheme {
            start: '@',
            ..Default::default()
        })
        .on_state_activate(activate)
        .key("machine");
    let mut app = TestBackend::new(View(diagram));
    app.render();
    assert!(app.focus_key(&"machine".into()));
    assert!(app.send_key(key(KeyCode::Right)).unwrap());
    app.dispatch(()).unwrap();
    app.send_key(key(KeyCode::Enter)).unwrap();
    assert_eq!(events.borrow()[0].id.as_ref(), "Busy");
    let frame = app.capture_frame();
    assert!(frame.plain_text().contains('@'));
    assert!(frame.plain_text().contains('▼'), "{}", frame.plain_text());
    assert!(
        frame
            .cells
            .iter()
            .any(|c| c.symbol == "I" && c.modifiers.bold && c.fg == Color::Green)
    );
    assert!(
        frame
            .cells
            .iter()
            .any(|c| c.symbol == "B" && c.bg == Color::Blue)
    );
}

#[test]
fn state_return_arrow_survives_adjacent_transition_labels() {
    let chart = StateDiagram::new()
        .start_to("Idle")
        .state("Idle")
        .state("Processing")
        .choice("Retry?")
        .transition("Idle", "Processing", Some("submit".into()))
        .transition("Processing", "Retry?", Some("done".into()))
        .transition("Retry?", "Processing", Some("retry".into()))
        .end_from("Retry?");
    let frame = session(chart).snapshot().frame.plain_text();
    let arrows = frame.matches(['▼', '▲', '◀', '▶']).count();
    assert_eq!(arrows, 5, "{frame}");
    assert!(
        frame.contains("submit") && frame.contains("retry"),
        "{frame}"
    );
}

#[test]
fn keyboard_reveals_only_the_nearest_pan_view_and_keeps_hits_aligned() {
    let (pans, pan) = recorder::<PanEvent>();
    let (outer, outer_pan) = recorder::<PanEvent>();
    let (clicks, click) = recorder::<FlowchartNodeEvent>();
    let diagram = flow()
        .layer_gap(20)
        .padding(1)
        .border(true)
        .focusable(true)
        .on_node_click(click)
        .node_focus_style(Style::new().bg(Color::Yellow))
        .key("flow");
    let view = PanView::new().on_pan(outer_pan).child(
        PanView::new()
            .width(Length::Px(14))
            .height(Length::Px(10))
            .on_pan(pan)
            .child(diagram),
    );
    let mut app = TestBackend::new_with_viewport(
        View(view.into()),
        Rect {
            x: 0,
            y: 0,
            w: 14,
            h: 10,
        },
    );
    app.render();
    assert!(app.focus_key(&"flow".into()));
    app.send_key(key(KeyCode::Right)).unwrap();
    assert!(pans.borrow().last().unwrap().x > 0);
    assert!(outer.borrow().is_empty());
    let frame = app.capture_frame();
    let pos = frame
        .cells
        .iter()
        .position(|c| c.symbol == "B" && c.bg == Color::Yellow)
        .unwrap();
    let (x, y) = (pos as u16 % frame.width, pos as u16 / frame.width);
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
    assert_eq!(clicks.borrow()[0].id.as_str(), "b");
}

#[test]
fn pan_reveal_respects_bounds_and_is_stable_for_oversized_targets() {
    let viewport = Rect {
        x: 0,
        y: 0,
        w: 8,
        h: 2,
    };
    let mut app = TestBackend::new_with_viewport(
        View(
            PanView::new()
                .child(Text::new("0123456789abcdef").key("line"))
                .reveal_rect(Rect {
                    x: 14,
                    y: 0,
                    w: 2,
                    h: 1,
                })
                .into(),
        ),
        viewport,
    );
    app.render();
    assert_eq!(app.rect_of_key(&"line".into()).unwrap().x, -8);
    assert!(app.capture_frame().plain_text().contains("89abcdef"));
    app.component_mut().0 = PanView::new()
        .child(Text::new("abcdef").key("line"))
        .clamp(false)
        .reveal_rect(Rect {
            x: -2,
            y: 0,
            w: 12,
            h: 2,
        })
        .into();
    for _ in 0..2 {
        app.dispatch(()).unwrap();
        assert_eq!(app.rect_of_key(&"line".into()).unwrap().x, 2);
    }
}

#[test]
fn themes_and_named_relationships_reach_cells_and_semantics() {
    let classes = session(
        ClassDiagram::new()
            .class("Owner")
            .attribute("Dog", ClassVisibility::Private, "name", "String")
            .theme(ClassDiagramTheme {
                private: '!',
                ..Default::default()
            })
            .add_relation(
                ClassRelation::new("Owner", "Dog", ClassRelationKind::Association)
                    .multiplicity_to("0..*")
                    .label("owns"),
            ),
    );
    let class_text = classes.snapshot().frame.plain_text();
    assert!(class_text.contains("!name"));
    assert!(class_text.contains('▼'), "{class_text}");
    assert!(value(&classes).contains("Owner → Dog [0..*] (owns)"));
    let er = session(
        ErDiagram::new()
            .entities([
                ErEntity::new("User"),
                ErEntity::new("Log").attribute(ErAttribute::new("int", "owner").fk()),
            ])
            .theme(ErDiagramTheme {
                fk: "REF",
                ..Default::default()
            })
            .emphasize_entity("Log", Style::new().fg(Color::Yellow))
            .emphasize_attribute("Log", "owner", Style::new().fg(Color::Red))
            .relation(
                "User",
                "Log",
                ErCardinality::ExactlyOne,
                ErCardinality::ZeroOrMore,
                Some("writes".into()),
            ),
    );
    assert!(
        er.snapshot()
            .frame
            .cells
            .iter()
            .any(|c| c.symbol == "L" && c.fg == Color::Yellow)
    );
    assert!(
        er.snapshot()
            .frame
            .cells
            .iter()
            .any(|c| c.symbol == "R" && c.fg == Color::Red)
    );
    let er_text = er.snapshot().frame.plain_text();
    assert!(
        er_text.contains("||") && er_text.contains("}o"),
        "{er_text}"
    );
    assert!(value(&er).contains("exactly one User → zero or more Log (writes)"));
    let states = StateDiagram::new()
        .states([
            StateSpec::new("x").label("Ready"),
            StateSpec::new("y").label("Paid"),
        ])
        .transitions([StateTransition {
            from: "x".into(),
            to: "y".into(),
            label: Some("pay".into()),
            guard: Some("valid".into()),
        }]);
    assert!(value(&session(states.clone())).contains("Ready → Paid (pay [valid])"));
    let sensitive = session(states.focusable(true).sensitive_value(true));
    let node = sensitive
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.role == SemanticRole::Image)
        .unwrap();
    assert!(node.value.as_ref().unwrap().text.is_none());
    assert!(node.description.is_none());
    assert!(
        value(&session(
            Graph::new().root(GraphNode::new("root").child(GraphNode::new("leaf")))
        ))
        .contains("root → leaf")
    );
}

#[test]
fn schedule_checks_input_and_revalidates_public_fields_before_paint() {
    assert!(GanttDate::try_new(2000, 2, 29).is_ok());
    assert_eq!(
        GanttDate::try_from("2000-02-29").unwrap(),
        GanttDate::new(2000, 2, 29)
    );
    assert!(matches!(
        GanttDate::try_from("1900-02-29"),
        Err(GanttError::InvalidDate(_))
    ));
    assert!(GanttDate::try_new(1900, 2, 29).is_err());
    assert!(GanttTask::new("x").try_start_date("garbage").is_err());
    let spec = |task| GanttSpec::new().section(GanttSection::new("Team").task(task));
    let task = GanttTask::new("x").try_start_date("2024-02-29").unwrap();
    assert!(spec(task.clone().milestone()).validate().is_ok());
    assert!(matches!(
        spec(task.clone().duration_days(0)).validate(),
        Err(GanttError::InvalidDuration { .. })
    ));
    assert!(matches!(
        spec(task.clone().id(" ")).validate(),
        Err(GanttError::InvalidTaskId(_))
    ));
    assert!(matches!(
        spec(
            task.clone()
                .start_date(GanttDate::new(i32::MAX, 12, 31))
                .duration_days(2)
        )
        .validate(),
        Err(GanttError::DateOverflow(_))
    ));
    let mut date = GanttDate::new(2026, 1, 1);
    date.month = 13;
    let diagram = GanttDiagram::new().spec(spec(task.start_date(date)));
    assert!(matches!(
        diagram.validate(),
        Err(GanttError::InvalidDate(_))
    ));
    let app = session(diagram);
    assert!(app.snapshot().frame.plain_text().contains("2026-13-01"));
    assert!(app.snapshot().semantics.nodes().any(|n| n.invalid));
}

#[test]
fn traversal_skips_passive_and_empty_diagrams_and_recovers_removed_ids() {
    let (events, activate) = recorder::<FlowchartNodeEvent>();
    let screen = |chart: Flowchart| {
        VStack::new()
            .child(Button::new("first").key("before"))
            .child(flow().on_node_click(Callback::new(|_| {})))
            .child(StateDiagram::new().focusable(true))
            .child(
                SequenceDiagram::new()
                    .participant("hidden")
                    .focusable(true)
                    .tab_stop(false)
                    .key("explicit"),
            )
            .child(chart.on_node_activate(activate.clone()).key("active"))
            .child(Button::new("last").key("after"))
            .into()
    };
    let mut app = TestBackend::new_with_viewport(
        View(screen(flow())),
        Rect {
            x: 0,
            y: 0,
            w: 80,
            h: 60,
        },
    );
    app.render();
    assert!(app.focus_key(&"before".into()));
    app.focus_next();
    assert!(app.has_focus_within_key("active"));
    app.send_key(key(KeyCode::End)).unwrap();
    app.component_mut().0 =
        screen(Flowchart::new(FlowDirection::TopDown).node("new", "Replaced", NodeShape::Rect));
    app.dispatch(()).unwrap();
    app.send_key(key(KeyCode::Enter)).unwrap();
    assert_eq!(events.borrow()[0].label.as_ref(), "Replaced");
    app.focus_next();
    assert!(app.has_focus_within_key("after"));
    assert!(app.focus_key(&"explicit".into()));
}

#[test]
fn repeated_message_navigation_reveals_the_label_in_a_short_viewport() {
    let diagram = SequenceDiagram::new()
        .self_msg("A", "first")
        .self_msg("A", "second")
        .self_msg("A", "third")
        .focusable(true)
        .item_focus_style(Style::new().bg(Color::Blue))
        .key("sequence");
    let mut app = TestBackend::new_with_viewport(
        View(PanView::new().child(diagram).into()),
        Rect {
            x: 0,
            y: 0,
            w: 24,
            h: 4,
        },
    );
    app.render();
    assert!(app.focus_key(&"sequence".into()));
    for (code, expected) in [
        (KeyCode::Down, "first"),
        (KeyCode::End, "third"),
        (KeyCode::Up, "second"),
        (KeyCode::Home, "A"),
    ] {
        assert!(app.send_key(key(code)).unwrap());
        let frame = app.capture_frame();
        let focused_text = frame
            .cells
            .iter()
            .filter(|cell| cell.bg == Color::Blue)
            .map(|c| c.symbol.as_str())
            .collect::<String>();
        assert!(
            focused_text.contains(expected),
            "{focused_text} / {}",
            frame.plain_text()
        );
    }
}

#[test]
fn imported_dependency_chains_are_stack_safe_and_overflow_is_reported() {
    let mut section = GanttSection::new("Chain");
    for i in (1..=4096).rev() {
        section.tasks.push(
            GanttTask::new("Step")
                .id(i.to_string())
                .after((i - 1).to_string()),
        );
    }
    section.tasks.push(
        GanttTask::new("First")
            .id("0")
            .start_date(tui_lipan::GanttDate::new(2024, 1, 1)),
    );
    assert!(GanttSpec::new().section(section).validate().is_ok());
    let last = GanttTask::new("Last")
        .id("last")
        .start_date(GanttDate::new(i32::MAX, 12, 31));
    let invalid = GanttSpec::new().section(
        GanttSection::new("Boundary")
            .task(last)
            .task(GanttTask::new("Next").after("last")),
    );
    assert!(
        matches!(invalid.validate(),Err(GanttError::DateOverflow(name)) if name.as_ref()=="Next")
    );
}

#[test]
fn an_arrow_wider_than_the_viewport_reveals_its_label() {
    let diagram = SequenceDiagram::new()
        .participant("A")
        .participant("Long intermediate actor")
        .participant("B")
        .message(SequenceMessage::sync("A", "B", "fetch"))
        .focusable(true)
        .key("trace");
    let mut app = TestBackend::new_with_viewport(
        View(PanView::new().child(diagram).into()),
        Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 6,
        },
    );
    app.render();
    assert!(app.focus_key(&"trace".into()));
    assert!(app.send_key(key(KeyCode::Down)).unwrap());
    assert!(app.capture_frame().plain_text().contains("fetch"));
}

#[test]
fn replacing_a_controlled_cursor_reveals_once_without_refocusing() {
    let (pans, pan) = recorder::<PanEvent>();
    let (focuses, focus) = recorder::<()>();
    let view = |target: &str| {
        PanView::new()
            .on_pan(pan.clone())
            .child(
                flow()
                    .layer_gap(25)
                    .focusable(true)
                    .focus_node(target)
                    .on_focus(focus.clone())
                    .key("chart"),
            )
            .into()
    };
    let mut app = TestBackend::new_with_viewport(
        View(view("a")),
        Rect {
            x: 0,
            y: 0,
            w: 14,
            h: 10,
        },
    );
    app.render();
    assert!(app.focus_key(&"chart".into()));
    pans.borrow_mut().clear();
    app.component_mut().0 = view("b");
    app.dispatch(()).unwrap();
    app.dispatch(()).unwrap();
    assert!(app.capture_frame().plain_text().contains("Beta"));
    assert_eq!(pans.borrow().len(), 1);
    assert_eq!(focuses.borrow().len(), 1);
}

#[test]
fn resizing_the_viewport_reveals_an_unchanged_cursor_without_repeating_focus() {
    let (pans, pan) = recorder::<PanEvent>();
    let (focuses, focus) = recorder::<()>();
    let chart = flow()
        .layer_gap(25)
        .focusable(true)
        .focus_node("b")
        .on_focus(focus)
        .key("chart");
    let view = PanView::new().on_pan(pan).child(chart);
    let wide = Rect {
        x: 0,
        y: 0,
        w: 96,
        h: 12,
    };
    let narrow = Rect { w: 14, ..wide };
    let mut app = TestBackend::new_with_viewport(View(view.clone().into()), wide);
    app.render();
    assert!(app.focus_key(&"chart".into()));
    assert!(app.capture_frame().plain_text().contains("Beta"));
    assert!(pans.borrow().is_empty());

    app.set_viewport(narrow);
    app.render();
    assert!(app.capture_frame().plain_text().contains("Beta"));
    assert_eq!(pans.borrow().len(), 1);
    assert!(pans.borrow()[0].x > 0);

    // An app can still pan to the origin at the same size without a fight.
    app.component_mut().0 = view.offset((0, 0)).into();
    app.dispatch(()).unwrap();
    assert!(!app.capture_frame().plain_text().contains("Beta"));
    assert_eq!(pans.borrow().len(), 1);

    app.set_viewport(wide);
    app.render();
    assert!(app.capture_frame().plain_text().contains("Beta"));
    assert_eq!(focuses.borrow().len(), 1);
}
