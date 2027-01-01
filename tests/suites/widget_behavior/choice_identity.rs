//! Selection is application-owned. These cases distinguish a committed value,
//! a proposed pick, and a cursor in a different ordering of the same source.
use std::cell::RefCell;
use std::rc::Rc;
use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::host::{
    HostEvent, HostProfile, HostSemanticAction, HostSemanticActionKind, HostedApp, PixelSize,
    PresentOutcome, Wait,
};
use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationSession, Choice, ChoiceEvent, ComboBoxCustomValue, Mockup, SemanticChecked,
    SemanticRole, TestBackend, TreeEvent, UiWidgetKind,
};

fn choices() -> [Choice; 4] {
    [
        Choice::new("one", "Café").description("Paris"),
        Choice::new("locked", "Café").disabled(true),
        Choice::new("two", "Café").description("Zürich"),
        Choice::new(4_u64, "ŁÓDŹ"),
    ]
}

fn capture<T: 'static>() -> (Callback<T>, Rc<RefCell<Vec<T>>>) {
    let events = Rc::new(RefCell::new(Vec::new()));
    let out = events.clone();
    (
        Callback::new(move |event| out.borrow_mut().push(event)),
        events,
    )
}

fn screen(element: Element) -> TestBackend<impl Component> {
    let mut backend = TestBackend::new_with_viewport(
        Mockup::new(move || element.clone()),
        Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        },
    );
    backend.render();
    if backend.focused().is_none() {
        backend.focus_next();
        backend.render();
    }
    backend
}

fn press(backend: &mut TestBackend<impl Component>, code: KeyCode) {
    backend
        .send_key(KeyEvent::new(code, KeyMods::NONE))
        .unwrap();
    backend.pump().unwrap();
    backend.render();
}

fn click(backend: &mut TestBackend<impl Component>, x: u16, y: u16) {
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                kind,
                x,
                y,
                mods: KeyMods::NONE,
            })
            .unwrap();
        backend.pump().unwrap();
        backend.render();
    }
}

fn popup(backend: &TestBackend<impl Component>) -> Rect {
    backend
        .capture_ui_snapshot()
        .widgets
        .into_iter()
        .find(|w| w.kind == UiWidgetKind::List)
        .unwrap()
        .rect
}

#[test]
fn checked_disabled_and_highlighted_are_independent_in_cells_and_automation() {
    let session = AutomationSession::new(
        Mockup::new(|| {
            MultiSelect::new()
                .choices(choices())
                .selected_ids(["locked".into()])
                .selected_indices([0])
                .highlighted(0)
                .highlighted_id(ItemId::from("two"))
                .selection_symbol(Some("> "))
                .into()
        }),
        Default::default(),
    )
    .unwrap();
    let snap = session.snapshot();
    let rows: Vec<_> = snap
        .semantics
        .nodes()
        .filter(|n| n.role == SemanticRole::ListItem)
        .collect();
    assert_eq!(rows[0].checked, Some(SemanticChecked::False));
    assert_eq!(rows[1].checked, Some(SemanticChecked::True));
    assert!(!rows[1].enabled && !rows[1].actionable);
    assert_eq!(rows[1].selected, Some(false));
    assert_eq!(rows[2].checked, Some(SemanticChecked::False));
    assert_eq!(rows[2].selected, Some(true));
    assert_eq!(rows[2].description.as_deref(), Some("Zürich"));
    let text = snap.frame.plain_text();
    assert!(text.contains("[x] Café"), "{text}");
    assert!(text.contains("> Café"), "{text}");
}

#[test]
fn multi_click_and_space_keep_filtered_checks_and_enforce_the_same_limit() {
    let (change, changes) = capture();
    let build = |limit| {
        MultiSelect::new()
            .choices(choices())
            .selected_ids(["outside".into()])
            .highlighted_id(ItemId::from("two"))
            .max_selected(limit)
            .on_change(change.clone())
            .into()
    };
    let mut app = screen(build(1));
    click(&mut app, 5, 2);
    press(&mut app, KeyCode::Char(' '));
    assert!(changes.borrow().is_empty());
    let mut app = screen(build(2));
    click(&mut app, 5, 1);
    assert!(changes.borrow().is_empty());
    click(&mut app, 5, 2);
    press(&mut app, KeyCode::Char(' '));
    let changes = changes.borrow();
    assert_eq!(changes.len(), 2);
    assert_eq!(changes[0], changes[1]);
    assert_eq!(changes[0].selected_indices, [2]);
    assert_eq!(
        changes[0].selected_ids,
        ["outside".into(), "two".into()].into()
    );
}

#[test]
fn disabled_selection_is_visible_but_enter_and_click_cannot_activate_a_neighbor() {
    for mode in ["plain", "composed", "rendered"] {
        let (activate, activated) = capture();
        let (select, moves) = capture::<ChoiceEvent>();
        let mut row = ListItem::new("locked").id("locked").disabled(true);
        if mode == "composed" {
            row = row.content(Text::new("locked"));
        }
        let list = List::new()
            .items([
                ListItem::new("first").id("a"),
                row,
                ListItem::new("last").id("b"),
            ])
            .selected_id(ItemId::from("locked"))
            .selected(0)
            .selection_symbol(Some("> "))
            .on_activate_id(activate)
            .on_select_id(select);
        let element = if mode == "rendered" {
            list.render_rows(|row| {
                let prefix = if row.selected { "> " } else { "  " };
                HStack::new()
                    .child(Text::new(prefix))
                    .child(Text::from_spans(row.label().iter().cloned()))
                    .into()
            })
        } else {
            list.into()
        };
        let mut app = screen(element);
        if mode != "composed" {
            assert!(
                app.capture_frame().plain_text().contains("> locked"),
                "{mode}"
            );
        }
        press(&mut app, KeyCode::Enter);
        click(&mut app, 2, 1);
        assert!(
            activated.borrow().is_empty() && moves.borrow().is_empty(),
            "{mode}"
        );
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Up);
        let moves = moves.borrow();
        assert_eq!(moves.len(), 2, "{mode}");
        assert_eq!(
            (moves[0].id.clone(), moves[0].index),
            (Some("b".into()), 2),
            "{mode}"
        );
        assert_eq!(
            (moves[1].id.clone(), moves[1].index),
            (Some("a".into()), 0),
            "{mode}"
        );
    }
}

#[test]
fn explicit_empty_missing_or_ambiguous_never_seed_a_pick() {
    for id in [None, Some("absent".into()), Some("dup".into())] {
        let (cb, picks) = capture();
        let mut app = screen(
            Select::new()
                .choices([
                    Choice::new("dup", "A"),
                    Choice::new("dup", "B"),
                    Choice::new("ok", "C"),
                ])
                .selected_id(id)
                .selected(0)
                .placeholder("Choose")
                .on_select(cb)
                .into(),
        );
        assert!(app.capture_frame().plain_text().contains("Choose"));
        assert!(picks.borrow().is_empty());
        press(&mut app, KeyCode::Home);
        assert_eq!(picks.borrow()[0].id, Some("ok".into()));
    }
    // ID metadata alone leaves duplicate labels and index control usable.
    let (cb, picks) = capture();
    let mut app = screen(
        Select::new()
            .choices(choices())
            .selected(0)
            .on_select(cb)
            .into(),
    );
    press(&mut app, KeyCode::Down);
    assert_eq!(picks.borrow()[0].id, Some("two".into()));
    assert_eq!(picks.borrow()[0].index, 2);
}

#[test]
fn radio_skips_disabled_rows_and_keeps_a_single_focus_target() {
    let (cb, events) = capture();
    let mut app = screen(
        Radio::choices(choices())
            .selected(0)
            .selected_id(ItemId::from("locked"))
            .focus_key("coffee")
            .on_select(cb)
            .into(),
    );
    assert_eq!(app.focused_key(), Some(&Key::from("coffee")));
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::End);
    click(&mut app, 1, 1);
    click(&mut app, 1, 2);
    assert_eq!(
        events.borrow().iter().map(|e| e.index).collect::<Vec<_>>(),
        [2, 0, 3, 2]
    );
    assert_eq!(events.borrow()[0].id, Some("two".into()));
}

#[test]
fn combo_exposes_commit_separately_from_query_and_active_suggestion() {
    for open in [true, false] {
        let mut session = AutomationSession::new(
            Mockup::new(move || {
                ComboBox::new()
                    .choices(choices())
                    .placeholder("Town")
                    .selected_id(ItemId::from("locked"))
                    .query("cafe")
                    .highlighted_id(ItemId::from("two"))
                    .open(open)
                    .automation_id("town")
            }),
            Default::default(),
        )
        .unwrap();
        session.execute_script("focus:#town").unwrap();
        let tree = &session.snapshot().semantics;
        let combo = tree
            .nodes()
            .find(|n| n.role == SemanticRole::ComboBox)
            .unwrap();
        assert_eq!(
            combo.automation_id.as_ref().map(AsRef::as_ref),
            Some("town")
        );
        assert!(combo.focused);
        assert_eq!(combo.expanded, Some(open));
        assert_eq!(combo.value.as_ref().unwrap().text.as_deref(), Some("Café"));
        assert!(combo.description.is_some());
        let input = tree
            .nodes()
            .find(|n| n.role == SemanticRole::TextBox)
            .unwrap();
        assert_eq!(input.value.as_ref().unwrap().text.as_deref(), Some("cafe"));
        let active = tree
            .nodes()
            .find(|n| n.role == SemanticRole::ListItem && n.selected == Some(true));
        assert_eq!(
            active.and_then(|n| n.description.as_deref()),
            open.then_some("Zürich")
        );
    }
}

#[test]
fn combo_unicode_external_ranking_and_enter_policy_use_source_identity() {
    let (cb, commits) = capture();
    let combo = || {
        ComboBox::new()
            .choices(choices())
            .open(true)
            .on_commit(cb.clone())
    };
    let mut app = screen(combo().query("łódź").key("input"));
    press(&mut app, KeyCode::Enter);
    assert_eq!(commits.borrow()[0].id, Some(4_u64.into()));
    let mut app = screen(
        combo()
            .query("CAFE")
            .highlighted_id(ItemId::from("two"))
            .key("input"),
    );
    press(&mut app, KeyCode::Enter);
    assert_eq!(commits.borrow()[1].index, Some(2));
    let mut app = screen(
        combo()
            .query("CAFE")
            .custom_value_policy(ComboBoxCustomValue::PreferQuery)
            .key("input"),
    );
    press(&mut app, KeyCode::Enter);
    assert!(commits.borrow()[2].from_custom_value);
    assert_eq!(commits.borrow()[2].value.as_ref(), "CAFE");
    let mut app = screen(
        combo()
            .query("remote")
            .external_results("remote", ["locked".into(), "two".into(), "one".into()])
            .key("input"),
    );
    let rect = popup(&app);
    click(&mut app, rect.x as u16 + 2, rect.y as u16 + 1);
    assert_eq!(commits.borrow().len(), 3);
    click(&mut app, rect.x as u16 + 2, rect.y as u16 + 2);
    assert_eq!(commits.borrow()[3].id, Some("two".into()));
    assert_eq!(commits.borrow()[3].index, Some(2));
    let mut app = screen(
        combo()
            .query("CAFE")
            .highlighted_id(ItemId::from(4_u64))
            .key("input"),
    );
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Esc);
    assert_eq!(commits.borrow().len(), 4);
}

struct MovingTree(bool);

impl Component for MovingTree {
    type Message = Option<TreeEvent>;
    type Properties = ();
    type State = (usize, Vec<TreeEvent>);
    fn create_state(&self, _: &()) -> Self::State {
        Default::default()
    }
    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        if let Some(event) = msg {
            ctx.state.1.push(event);
        } else {
            ctx.state.0 += 1;
        }
        Update::full()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut leaf = TreeNode::new("same").id("track");
        if self.0 {
            leaf = leaf.content(Text::new("same"));
        }
        let other = TreeNode::new("same").id("other");
        let roots = match ctx.state.0 {
            0 => vec![leaf, other],
            1 => vec![
                other,
                TreeNode::new("parent")
                    .gap_before(1)
                    .expanded(true)
                    .child(leaf),
            ],
            2 => vec![other, TreeNode::new("parent").child(leaf)],
            _ => vec![other, leaf],
        };
        Tree::forest(roots)
            .controlled_expansion(true)
            .selected(0)
            .selected_id(ItemId::from("track"))
            .focus_key("tree")
            .on_activate(ctx.link().callback(Some))
            .into()
    }
}

#[test]
fn tree_tracks_moves_gaps_and_collapse_with_current_visible_paths() {
    for composed in [false, true] {
        let mut app = TestBackend::new(MovingTree(composed));
        app.render();
        assert!(app.focus_key(&Key::from("tree")));
        press(&mut app, KeyCode::Enter);
        for _ in 0..3 {
            app.dispatch(None).unwrap();
            app.render();
            press(&mut app, KeyCode::Enter);
        }
        let events = &app.state().1;
        assert_eq!(events.len(), 3);
        assert!(events.iter().all(|e| e.id == Some("track".into())));
        assert_eq!(
            events
                .iter()
                .map(|e| (e.index, e.path.segments()))
                .collect::<Vec<_>>(),
            [(0, &[0][..]), (2, &[1, 0][..]), (1, &[1][..])]
        );
    }
}

struct Remote;
enum Response {
    Results(&'static str, ItemId),
    Pick(ComboBoxCommitEvent),
}
impl Component for Remote {
    type Message = Response;
    type Properties = ();
    type State = (&'static str, ItemId, Vec<ComboBoxCommitEvent>);

    fn create_state(&self, _: &()) -> Self::State {
        ("new", "two".into(), Vec::new())
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            Response::Results(query, id) => (ctx.state.0, ctx.state.1) = (query, id),
            Response::Pick(event) => ctx.state.2.push(event),
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        ComboBox::new()
            .choices(choices())
            .query("new")
            .open(true)
            .external_results(ctx.state.0, [ctx.state.1.clone()])
            .on_commit(ctx.link().callback(Response::Pick))
            .key("remote")
    }
}

#[test]
fn late_search_response_cannot_commit_a_stale_row() {
    let mut app = TestBackend::new(Remote);
    app.render();
    assert!(app.focus_key(&Key::from("remote")));
    assert!(app.capture_frame().plain_text().contains("Zürich"));
    // Deliver a delayed response for an older query after the current result.
    app.dispatch(Response::Results("old", "one".into()))
        .unwrap();
    app.render();
    assert!(!app.capture_frame().plain_text().contains("Paris"));
    press(&mut app, KeyCode::Enter);
    assert!(app.state().2.is_empty());
    app.dispatch(Response::Results("new", "two".into()))
        .unwrap();
    app.render();
    press(&mut app, KeyCode::Enter);
    assert_eq!(app.state().2[0].id, Some("two".into()));
}

struct OpenSelect;

impl Component for OpenSelect {
    type Message = Option<SelectEvent>;
    type Properties = ();
    type State = (bool, Vec<SelectEvent>);

    fn create_state(&self, _: &()) -> Self::State {
        Default::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        if let Some(pick) = msg {
            ctx.state.1.push(pick);
        } else {
            ctx.state.0 = true;
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut options = choices();
        if ctx.state.0 {
            options.reverse();
        }
        Select::new()
            .choices(options)
            .selected_id(ItemId::from("one"))
            .expanded(true)
            .on_select(ctx.link().callback(Some))
            .into()
    }
}

#[test]
fn popup_typeahead_skips_disabled_matches_and_keeps_identity_after_reorder() {
    let mut app = TestBackend::new(OpenSelect);
    app.render();
    press(&mut app, KeyCode::Char('c'));
    app.dispatch(None).unwrap();
    app.render();
    assert!(app.state().1.is_empty());
    press(&mut app, KeyCode::Enter);
    let picks = &app.state().1;
    assert_eq!(picks.len(), 1);
    assert_eq!(
        (picks[0].id.clone(), picks[0].index),
        (Some("two".into()), 1)
    );
}

#[test]
fn combo_home_end_and_arrows_skip_disabled_external_results_from_empty_cursor() {
    let (cb, moves) = capture();
    let mut app = screen(
        ComboBox::new()
            .choices(choices())
            .open(true)
            .external_results("", ["locked".into(), "two".into(), "one".into()])
            .highlighted_id(None)
            .highlighted(1)
            .on_highlight_id(cb)
            .key("input"),
    );
    for key in [KeyCode::Home, KeyCode::End, KeyCode::Down, KeyCode::Up] {
        press(&mut app, key);
    }
    assert_eq!(
        moves
            .borrow()
            .iter()
            .map(|event| event.index)
            .collect::<Vec<_>>(),
        [2, 0, 2, 0]
    );
}

#[derive(Clone)]
enum RenderedListMsg {
    Select(ChoiceEvent),
    Activate(ChoiceEvent),
    Ctrl(ChoiceEvent),
    Menu((ChoiceEvent, MouseEvent)),
}

struct RenderedListState {
    rows: Vec<ListItem>,
    selected: Option<ItemId>,
    selects: Vec<ChoiceEvent>,
    activations: Vec<ChoiceEvent>,
    ctrl: Vec<ChoiceEvent>,
    menus: Vec<(ChoiceEvent, MouseEvent)>,
}

struct RenderedListApp;

impl Component for RenderedListApp {
    type Message = RenderedListMsg;
    type Properties = ();
    type State = RenderedListState;

    fn create_state(&self, _: &()) -> Self::State {
        RenderedListState {
            rows: vec![
                ListItem::new("Alpha").id("a"),
                ListItem::new("Beta").id("b"),
                ListItem::new("Gamma").id("c"),
            ],
            selected: Some("b".into()),
            selects: Vec::new(),
            activations: Vec::new(),
            ctrl: Vec::new(),
            menus: Vec::new(),
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            RenderedListMsg::Select(event) => {
                ctx.state.selected = event.id.clone();
                ctx.state.selects.push(event);
            }
            RenderedListMsg::Activate(event) => ctx.state.activations.push(event),
            RenderedListMsg::Ctrl(event) => ctx.state.ctrl.push(event),
            RenderedListMsg::Menu(event) => ctx.state.menus.push(event),
        }
        Update::full()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        let rows = match key.code {
            KeyCode::F(5) => vec![
                ListItem::new("Zero").id("z"),
                ListItem::new("Gamma").id("c"),
                ListItem::new("Beta").id("b"),
                ListItem::new("Alpha").id("a"),
            ],
            KeyCode::F(6) => vec![
                ListItem::new("Dup A").id("dup"),
                ListItem::new("Dup B").id("dup"),
                ListItem::new("No ID"),
                ListItem::new("Beta").id("b"),
            ],
            _ => return KeyUpdate::unhandled(Update::none()),
        };
        ctx.state.rows = rows;
        KeyUpdate::handled(Update::full())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        List::new()
            .items(ctx.state.rows.iter().cloned())
            .selected(0)
            .selected_id(ctx.state.selected.clone())
            .on_select_id(ctx.link().callback(RenderedListMsg::Select))
            .on_activate_id(ctx.link().callback(RenderedListMsg::Activate))
            .on_ctrl_activate_id(ctx.link().callback(RenderedListMsg::Ctrl))
            .on_context_menu_id(ctx.link().callback(RenderedListMsg::Menu))
            .render_rows(|row| {
                let prefix = if row.selected {
                    "> "
                } else if row.disabled() {
                    "x "
                } else {
                    "  "
                };
                HStack::new()
                    .child(Text::new(prefix))
                    .child(Text::from_spans(row.label().iter().cloned()).style(row.style))
                    .into()
            })
    }
}

#[test]
fn render_rows_tracks_selection_focus_and_callbacks_across_data_updates() {
    let mut app = TestBackend::new_with_viewport(
        RenderedListApp,
        Rect {
            x: 0,
            y: 0,
            w: 30,
            h: 8,
        },
    );
    app.render();
    app.focus_next();
    app.render();
    let focused_id = app.focused().expect("rendered list focuses");

    let text = app.capture_frame().plain_text();
    assert!(text.contains("> Beta"), "{text}");
    assert!(!text.contains("> Alpha"), "{text}");

    // Real data update: prepend and reorder rows while keeping "b" selected.
    press(&mut app, KeyCode::F(5));
    assert_eq!(app.focused(), Some(focused_id));
    let text = app.capture_frame().plain_text();
    assert!(text.contains("> Beta"), "{text}");
    assert!(!text.contains("> Zero"), "{text}");

    app.send_key(KeyEvent::new(KeyCode::Enter, KeyMods::CTRL))
        .unwrap();
    app.pump().unwrap();
    assert!(app.state().activations.is_empty());
    let ctrl = &app.state().ctrl[0];
    assert_eq!((ctrl.id.clone(), ctrl.index), (Some("b".into()), 2));

    // Keyboard routing moves from "b" (index 2) to "a" (index 3) and activates "a".
    press(&mut app, KeyCode::Down);
    let last_select = app.state().selects.last().expect("select event");
    assert_eq!(
        (last_select.id.clone(), last_select.index),
        (Some("a".into()), 3)
    );
    press(&mut app, KeyCode::Enter);
    let last_activate = app.state().activations.last().expect("activate event");
    assert_eq!(
        (last_activate.id.clone(), last_activate.index),
        (Some("a".into()), 3)
    );

    // Mouse click selects and activates row 0 ("z").
    click(&mut app, 2, 0);
    assert_eq!(app.state().selected, Some("z".into()));
    let last_activate = app.state().activations.last().expect("click activate");
    assert_eq!(
        (last_activate.id.clone(), last_activate.index),
        (Some("z".into()), 0)
    );

    let menu = |app: &mut TestBackend<RenderedListApp>, y| {
        for kind in [
            MouseKind::Down(MouseButton::Right),
            MouseKind::Up(MouseButton::Right),
        ] {
            app.send_mouse(MouseEvent {
                kind,
                x: 2,
                y,
                mods: KeyMods::NONE,
            })
            .unwrap();
            app.pump().unwrap();
            app.render();
        }
    };
    menu(&mut app, 3);
    assert_eq!(app.state().selected, Some("z".into()));

    // Removing the selected item while introducing duplicate and unidentified rows
    // clears selection instead of falling back, and disables ambiguous/unidentified rows.
    let activations_before = app.state().activations.len();
    let selects_before = app.state().selects.len();
    press(&mut app, KeyCode::F(6));
    assert_eq!(app.focused(), Some(focused_id));
    let text = app.capture_frame().plain_text();
    assert!(!text.contains("> "), "{text}");
    assert!(text.contains("x Dup A"), "{text}");
    assert!(text.contains("x Dup B"), "{text}");
    assert!(text.contains("x No ID"), "{text}");

    menu(&mut app, 0);
    menu(&mut app, 3);
    let menus = &app.state().menus;
    assert_eq!(menus.len(), 2);
    assert_eq!(menus[0].0.id, Some("a".into()));
    assert_eq!(menus[1].0.id, Some("b".into()));
    assert!(
        menus
            .iter()
            .all(|(event, mouse)| event.index == 3 && mouse.y == 3)
    );

    // Enter with missing selected ID and clicks on disabled/ambiguous rows do nothing.
    press(&mut app, KeyCode::Enter);
    click(&mut app, 2, 0);
    click(&mut app, 2, 1);
    click(&mut app, 2, 2);
    assert_eq!(app.state().activations.len(), activations_before);
    assert_eq!(app.state().selects.len(), selects_before);

    // Down from empty selection skips disabled duplicate/unidentified rows and lands on "b".
    press(&mut app, KeyCode::Down);
    let last_select = app.state().selects.last().expect("seeded select event");
    assert_eq!(
        (last_select.id.clone(), last_select.index),
        (Some("b".into()), 3)
    );
}

#[test]
fn render_rows_semantics_follow_id_selection_and_reject_ambiguous_rows() {
    let cell = PixelSize {
        width: 10,
        height: 20,
    };
    let app = App::new().focus_policy(FocusPolicy::Auto);
    let mut hosted =
        HostedApp::new(app, RenderedListApp, (), HostProfile::new(30, 8, cell), ()).unwrap();
    let pump = |hosted: &mut HostedApp<RenderedListApp>| {
        while hosted.advance().unwrap() == Wait::Now {
            if let Some(frame) = hosted.frame().unwrap() {
                let generation = frame.generation;
                hosted.presented(generation, PresentOutcome::Presented);
            }
        }
    };
    pump(&mut hosted);

    let find = |hosted: &HostedApp<RenderedListApp>, name: &str| {
        hosted
            .semantics()
            .nodes()
            .find(|node| node.role == SemanticRole::ListItem && node.name.as_deref() == Some(name))
            .unwrap_or_else(|| panic!("missing ListItem {name:?}"))
            .clone()
    };

    let beta_before = find(&hosted, "Beta");
    let gamma_before = find(&hosted, "Gamma");
    assert_eq!(beta_before.selected, Some(true));
    assert_eq!(find(&hosted, "Alpha").selected, Some(false));

    // Reorder rows and verify "Beta" keeps its semantic ID and selected state at its new bounds.
    hosted.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::F(5), KeyMods::NONE)));
    pump(&mut hosted);
    let beta_after = find(&hosted, "Beta");
    assert_eq!(beta_after.id, beta_before.id);
    assert_ne!(beta_after.bounds, beta_before.bounds);
    assert_eq!(beta_after.selected, Some(true));
    assert_eq!(find(&hosted, "Zero").selected, Some(false));

    // Activating "Gamma" via its preserved semantic ID updates the selection.
    let gamma_after = find(&hosted, "Gamma");
    assert_eq!(gamma_after.id, gamma_before.id);
    hosted.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
        gamma_after.id,
        HostSemanticActionKind::Activate,
    )));
    pump(&mut hosted);
    assert_eq!(find(&hosted, "Gamma").selected, Some(true));
    assert_eq!(find(&hosted, "Beta").selected, Some(false));

    // Duplicate/unidentified rows are exposed as disabled and ignore semantic activation.
    hosted.dispatch(HostEvent::Key(KeyEvent::new(KeyCode::F(6), KeyMods::NONE)));
    pump(&mut hosted);
    assert!(
        hosted
            .semantics()
            .nodes()
            .filter(|node| node.role == SemanticRole::ListItem)
            .all(|node| node.selected == Some(false))
    );
    let dup_a = find(&hosted, "Dup A");
    let no_id = find(&hosted, "No ID");
    assert!(!dup_a.enabled && !no_id.enabled);
    hosted.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
        dup_a.id,
        HostSemanticActionKind::Activate,
    )));
    pump(&mut hosted);
    assert_eq!(find(&hosted, "Dup A").selected, Some(false));
    assert_eq!(find(&hosted, "Beta").selected, Some(false));
}
