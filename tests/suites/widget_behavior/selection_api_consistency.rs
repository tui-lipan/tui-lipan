//! Regression tests for selection API consistency across list-like widgets.

use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{
    MultiSelectToggleEvent, RadioEvent as RootRadioEvent, SelectEvent as RootSelectEvent,
    TestBackend,
};

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyMods::NONE)
}

fn left_click(x: u16, y: u16) -> MouseEvent {
    MouseEvent {
        x,
        y,
        kind: MouseKind::Down(MouseButton::Left),
        mods: KeyMods::NONE,
    }
}

// ── Select ───────────────────────────────────────────────────────────────────

#[derive(Clone)]
enum SelectMsg {
    Toggle(bool),
    Pick(SelectEvent),
}

struct SelectState {
    selected: Option<usize>,
    expanded: bool,
    picks: Vec<SelectEvent>,
}

struct SelectApp {
    select: Select,
    initial: Option<usize>,
    initially_expanded: bool,
}

impl SelectApp {
    fn new(initial: Option<usize>, initially_expanded: bool) -> Self {
        Self {
            select: Select::new().options(["Alpha", "Beta", "Gamma"]),
            initial,
            initially_expanded,
        }
    }
}

impl Component for SelectApp {
    type Message = SelectMsg;
    type Properties = ();
    type State = SelectState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        SelectState {
            selected: self.initial,
            expanded: self.initially_expanded,
            picks: Vec::new(),
        }
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            SelectMsg::Toggle(open) => ctx.state.expanded = open,
            SelectMsg::Pick(ev) => {
                ctx.state.selected = Some(ev.index);
                ctx.state.picks.push(ev);
            }
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.select
            .clone()
            .selected(ctx.state.selected)
            .expanded(ctx.state.expanded)
            .on_toggle(ctx.link().callback(SelectMsg::Toggle))
            .on_select(ctx.link().callback(SelectMsg::Pick))
            .key("select")
    }
}

fn press<C: Component>(backend: &mut TestBackend<C>, code: KeyCode) {
    backend.send_key(key(code)).expect("key dispatches");
    backend.pump().expect("messages pump");
    backend.render();
}

#[test]
fn select_emits_once_per_keyboard_pick_and_none_on_highlight() {
    let mut backend = TestBackend::new(SelectApp::new(Some(0), false));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    backend.render();
    assert!(backend.focus_key(&Key::from("select")));
    backend.render();

    // Open dropdown, move highlight, then dismiss with Esc: no on_select.
    press(&mut backend, KeyCode::Enter);
    assert!(backend.state().expanded);
    press(&mut backend, KeyCode::Down);
    assert!(
        backend.state().picks.is_empty(),
        "mere highlight movement must not fire on_select"
    );
    press(&mut backend, KeyCode::Esc);
    assert!(!backend.state().expanded);
    assert!(backend.state().picks.is_empty());

    // Re-open (highlight resets to selected=0), move Down twice, commit with Enter.
    press(&mut backend, KeyCode::Enter);
    press(&mut backend, KeyCode::Down);
    press(&mut backend, KeyCode::Down);
    assert!(backend.state().picks.is_empty());
    press(&mut backend, KeyCode::Enter);

    assert!(!backend.state().expanded);
    assert_eq!(backend.state().picks.len(), 1);
    let pick: &RootSelectEvent = &backend.state().picks[0];
    assert_eq!(pick.index, 2);
    assert_eq!(pick.label.as_ref(), "Gamma");
}

#[test]
fn select_emits_once_per_mouse_pick() {
    let theme = Theme {
        border: Style::new().fg(Color::Green),
        primary: Style::new().fg(Color::White),
        ..Theme::default()
    };
    let mut backend =
        TestBackend::new_with_app(App::new().theme(theme), SelectApp::new(Some(0), true), ());
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    backend.render();

    let list_rect = dropdown_rect(&backend);
    assert_eq!(list_rect.h, 5, "three options and two border rows");
    let frame = backend.capture_frame();
    let x = u16::try_from(list_rect.x).unwrap();
    let y = u16::try_from(list_rect.y).unwrap();
    assert_eq!(frame.cell(x, y).fg, Color::Green);
    let beta = frame.row(y + 2).iter().find(|c| c.symbol == "B").unwrap();
    assert_eq!(beta.fg, Color::White);

    // Border is 1 cell; row 0 is at list_rect.y + 1, row 1 ("Beta") is at list_rect.y + 2.
    backend
        .send_mouse(left_click(x + 2, y + 2))
        .expect("mouse click dispatches");
    backend.pump().expect("messages pump");
    backend.render();

    assert!(!backend.state().expanded);
    assert_eq!(backend.state().picks.len(), 1);
    assert_eq!(backend.state().picks[0].index, 1);
    assert_eq!(backend.state().picks[0].label.as_ref(), "Beta");
}

#[test]
fn select_none_clears_selection_and_requires_highlight_before_enter() {
    let mut backend = TestBackend::new(SelectApp::new(None, true));
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    backend.render();

    let snapshot = backend.capture_ui_snapshot();
    let list = snapshot
        .widgets
        .iter()
        .find(|w| w.kind == tui_lipan::UiWidgetKind::List)
        .expect("expanded select renders an inner list");
    assert_eq!(list.selected_index, None);

    // Enter with no highlight must not pick anything.
    press(&mut backend, KeyCode::Enter);
    assert!(backend.state().picks.is_empty());

    // First Down seeds highlight to 0 without emitting on_select; Enter then picks 0.
    press(&mut backend, KeyCode::Down);
    assert!(backend.state().picks.is_empty());
    press(&mut backend, KeyCode::Enter);
    assert_eq!(backend.state().picks.len(), 1);
    assert_eq!(backend.state().picks[0].index, 0);
    assert_eq!(backend.state().picks[0].label.as_ref(), "Alpha");
}

fn dropdown_rect<C: Component>(backend: &TestBackend<C>) -> Rect {
    backend
        .capture_ui_snapshot()
        .widgets
        .iter()
        .find(|w| w.kind == tui_lipan::UiWidgetKind::List)
        .expect("open dropdown")
        .rect
}

#[test]
fn select_pages_by_visible_options_with_an_overflow_scrollbar() {
    let mut app = SelectApp::new(Some(0), false);
    app.select =
        Select::new().options(["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l"]);
    let mut backend = TestBackend::new(app);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 16,
    });
    backend.render();
    assert!(backend.focus_key(&Key::from("select")));
    press(&mut backend, KeyCode::PageDown);
    assert_eq!(backend.state().selected, Some(7));
    press(&mut backend, KeyCode::Enter);
    assert_eq!(dropdown_rect(&backend).h, 10);
    assert!(backend.capture_frame().plain_text().contains('█'));
    press(&mut backend, KeyCode::PageUp);
    press(&mut backend, KeyCode::Enter);
    assert_eq!(backend.state().selected, Some(0));
}

#[test]
fn select_closed_trigger_keys_move_selection_and_emit_on_select_once() {
    let mut backend = TestBackend::new(SelectApp {
        select: Select::new()
            .options(["Alpha", "Beta", "Gamma", "Delta", "Epsilon"])
            .list_height(Length::Px(6))
            .list_border_color(Color::Magenta)
            .list_scrollbar(false),
        initial: Some(0),
        initially_expanded: false,
    });
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    backend.render();
    assert!(backend.focus_key(&Key::from("select")));
    backend.render();

    // Down on closed trigger picks index 1 without opening the popup.
    press(&mut backend, KeyCode::Down);
    assert!(!backend.state().expanded);
    assert_eq!(backend.state().picks.len(), 1);
    assert_eq!(backend.state().picks[0].index, 1);
    assert_eq!(backend.state().picks[0].label.as_ref(), "Beta");

    // Up moves back to 0; another Up at 0 emits nothing.
    press(&mut backend, KeyCode::Up);
    assert_eq!(backend.state().picks.len(), 2);
    assert_eq!(backend.state().picks[1].index, 0);
    press(&mut backend, KeyCode::Up);
    assert_eq!(backend.state().picks.len(), 2, "Up at start emits nothing");

    // End jumps to the last option; Down and PageDown at the end emit nothing.
    press(&mut backend, KeyCode::End);
    assert_eq!(backend.state().picks.len(), 3);
    assert_eq!(backend.state().picks[2].index, 4);
    assert_eq!(backend.state().picks[2].label.as_ref(), "Epsilon");
    press(&mut backend, KeyCode::Down);
    press(&mut backend, KeyCode::PageDown);
    assert_eq!(
        backend.state().picks.len(),
        3,
        "Down/PageDown at the last option must emit nothing"
    );

    // PageUp steps back without opening; Home jumps to 0; PageDown steps forward.
    press(&mut backend, KeyCode::PageUp);
    assert!(!backend.state().expanded);
    assert_eq!(backend.state().picks.len(), 4);
    assert_eq!(backend.state().picks[3].index, 1);
    assert_eq!(backend.state().picks[3].label.as_ref(), "Beta");

    press(&mut backend, KeyCode::Home);
    assert_eq!(backend.state().picks.len(), 5);
    assert_eq!(backend.state().picks[4].index, 0);

    press(&mut backend, KeyCode::PageDown);
    assert_eq!(backend.state().picks.len(), 6);
    assert_eq!(backend.state().picks[5].index, 3);
    assert_eq!(backend.state().picks[5].label.as_ref(), "Delta");

    // Space still opens the popup without emitting on_select.
    press(&mut backend, KeyCode::Char(' '));
    assert!(backend.state().expanded);
    let rect = dropdown_rect(&backend);
    assert_eq!(rect.h, 6);
    let frame = backend.capture_frame();
    assert_eq!(
        frame
            .cell(
                u16::try_from(rect.x).unwrap(),
                u16::try_from(rect.y).unwrap()
            )
            .fg,
        Color::Magenta
    );
    assert!(!frame.plain_text().contains('█'));
    assert_eq!(backend.state().picks.len(), 6);
}

#[test]
fn select_closed_trigger_from_none_empty_and_disabled() {
    // None selection: Down seeds index 0 and emits once.
    let mut none_backend = TestBackend::new(SelectApp::new(None, false));
    none_backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    none_backend.render();
    assert!(none_backend.focus_key(&Key::from("select")));
    none_backend.render();

    press(&mut none_backend, KeyCode::Down);
    assert!(!none_backend.state().expanded);
    assert_eq!(none_backend.state().picks.len(), 1);
    assert_eq!(none_backend.state().picks[0].index, 0);
    assert_eq!(none_backend.state().picks[0].label.as_ref(), "Alpha");

    // Zero options: navigation keys emit nothing.
    let mut empty_backend = TestBackend::new(SelectApp {
        select: Select::new(),
        initial: None,
        initially_expanded: false,
    });
    empty_backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    empty_backend.render();
    assert!(empty_backend.focus_key(&Key::from("select")));
    empty_backend.render();

    for code in [
        KeyCode::Down,
        KeyCode::Up,
        KeyCode::Home,
        KeyCode::End,
        KeyCode::PageDown,
        KeyCode::PageUp,
    ] {
        press(&mut empty_backend, code);
    }
    assert!(empty_backend.state().picks.is_empty());

    // Disabled Select: navigation and open keys emit nothing and keep popup closed.
    let mut disabled_backend = TestBackend::new(SelectApp {
        select: Select::new()
            .options(["Alpha", "Beta", "Gamma"])
            .disabled(true),
        initial: Some(0),
        initially_expanded: false,
    });
    disabled_backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    disabled_backend.render();
    let _ = disabled_backend.focus_key(&Key::from("select"));
    disabled_backend.render();

    for code in [
        KeyCode::Down,
        KeyCode::End,
        KeyCode::PageDown,
        KeyCode::Enter,
        KeyCode::Char(' '),
    ] {
        press(&mut disabled_backend, code);
    }
    assert!(!disabled_backend.state().expanded);
    assert!(disabled_backend.state().picks.is_empty());
}

// ── Tabs & DraggableTabBar ───────────────────────────────────────────────────

struct TabsNoneApp {
    draggable: bool,
}

#[derive(Default)]
struct TabsNoneState {
    selected: Option<usize>,
    events: Vec<TabsEvent>,
}

impl Component for TabsNoneApp {
    type Message = TabsEvent;
    type Properties = ();
    type State = TabsNoneState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        TabsNoneState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.selected = Some(msg.index);
        ctx.state.events.push(msg);
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        if self.draggable {
            DraggableTabBar::new()
                .tabs([DraggableTab::new("One"), DraggableTab::new("Two")])
                .selected(ctx.state.selected)
                .show_close_buttons(false)
                .focusable(true)
                .style(Style::new().bg(Color::Black))
                .active_style(Style::new().bg(Color::Cyan))
                .on_select(ctx.link().callback(|e| e))
                .key("tabs")
        } else {
            Tabs::new()
                .tabs([Tab::new("One"), Tab::new("Two")])
                .selected(ctx.state.selected)
                .focusable(true)
                .style(Style::new().bg(Color::Black))
                .active_style(Style::new().bg(Color::Cyan))
                .on_select(ctx.link().callback(|e| e))
                .key("tabs")
        }
    }
}

#[test]
fn tabs_none_clears_highlight_and_allows_selecting_tab_zero() {
    for draggable in [false, true] {
        let mut backend = TestBackend::new(TabsNoneApp { draggable });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 1,
        });
        backend.render();

        let frame = backend.capture_frame();
        for x in 0..20 {
            assert_ne!(
                frame.cell(x, 0).bg,
                Color::Cyan,
                "draggable={draggable}: no tab should be painted with active_style at col {x}"
            );
        }

        let snapshot = backend.capture_ui_snapshot();
        let kind = if draggable {
            tui_lipan::UiWidgetKind::DraggableTabBar
        } else {
            tui_lipan::UiWidgetKind::Tabs
        };
        let widget = snapshot
            .widgets
            .iter()
            .find(|w| w.kind == kind)
            .expect("tab bar in snapshot");
        assert_eq!(widget.selected_index, None);

        // Clicking tab 0 when selected is None must emit TabsEvent { index: 0 }.
        backend
            .send_mouse(left_click(1, 0))
            .expect("mouse down tab 0 dispatches");
        backend
            .send_mouse(MouseEvent {
                x: 1,
                y: 0,
                kind: MouseKind::Up(MouseButton::Left),
                mods: KeyMods::NONE,
            })
            .expect("mouse up tab 0 dispatches");
        backend.pump().expect("pump");
        backend.render();

        assert_eq!(backend.state().events.len(), 1);
        assert_eq!(backend.state().events[0].index, 0);
        assert_eq!(backend.state().selected, Some(0));
    }
}

#[test]
fn tabs_none_seeds_keyboard_navigation_from_ends() {
    for (draggable, code, expected) in [
        (false, KeyCode::Right, 0),
        (false, KeyCode::Left, 1),
        (true, KeyCode::Right, 0),
        (true, KeyCode::Left, 1),
    ] {
        let mut backend = TestBackend::new(TabsNoneApp { draggable });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 20,
            h: 1,
        });
        backend.render();
        assert!(backend.focus_key(&Key::from("tabs")));
        backend.render();

        press(&mut backend, code);
        assert_eq!(backend.state().events.len(), 1);
        assert_eq!(backend.state().events[0].index, expected);
    }
}

// ── Tree ─────────────────────────────────────────────────────────────────────

struct TreeSelectionApp {
    selected: Option<usize>,
}

impl Component for TreeSelectionApp {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {}
    fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _ctx: &Context<Self>) -> Element {
        let root = TreeNode::new("root")
            .expanded(true)
            .child(TreeNode::new("child-a"))
            .child(TreeNode::new("child-b"));
        Tree::new(root).selected(self.selected).into()
    }
}

#[test]
fn tree_selected_none_clears_selection() {
    let mut cleared = TestBackend::new(TreeSelectionApp { selected: None });
    cleared.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    cleared.render();
    let list = cleared
        .capture_ui_snapshot()
        .widgets
        .into_iter()
        .find(|w| w.kind == tui_lipan::UiWidgetKind::List)
        .expect("tree renders inner list");
    assert_eq!(list.selected_index, None);

    let mut picked = TestBackend::new(TreeSelectionApp { selected: Some(2) });
    picked.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    picked.render();
    let list = picked
        .capture_ui_snapshot()
        .widgets
        .into_iter()
        .find(|w| w.kind == tui_lipan::UiWidgetKind::List)
        .expect("tree renders inner list");
    assert_eq!(list.selected_index, Some(2));
}

// ── Radio ────────────────────────────────────────────────────────────────────

#[derive(Default)]
struct RadioAppState {
    selected: Option<usize>,
    events: Vec<RadioEvent>,
}

struct RadioApp;

impl Component for RadioApp {
    type Message = RadioEvent;
    type Properties = ();
    type State = RadioAppState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        RadioAppState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.selected = Some(msg.index);
        ctx.state.events.push(msg);
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Radio::new(["Light", "Dark", "System"])
            .selected(ctx.state.selected)
            .on_select(ctx.link().callback(|e| e))
            .into()
    }
}

#[test]
fn radio_none_clears_selection_and_on_select_emits_radio_event() {
    let mut backend = TestBackend::new(RadioApp);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 6,
    });
    backend.render();

    // No checkbox is checked when selected is None.
    let snapshot = backend.capture_ui_snapshot();
    let checkboxes: Vec<_> = snapshot
        .widgets
        .iter()
        .filter(|w| w.kind == tui_lipan::UiWidgetKind::Checkbox)
        .collect();
    assert_eq!(checkboxes.len(), 3);
    assert!(
        checkboxes
            .iter()
            .all(|cb| cb.checkbox_state == Some(CheckboxState::Unchecked))
    );

    // Focus the radio group and move Down -> emits RadioEvent with index + label.
    backend.focus_next();
    backend.render();
    press(&mut backend, KeyCode::Down);

    assert_eq!(backend.state().events.len(), 1);
    let ev: &RootRadioEvent = &backend.state().events[0];
    assert_eq!(ev.index, 1);
    assert_eq!(ev.label.as_ref(), "Dark");
}

// ── ComboBox & MultiSelect ───────────────────────────────────────────────────

struct ComboBoxNoneApp {
    query: &'static str,
    selected: Option<usize>,
    highlighted: Option<usize>,
}

#[derive(Default)]
struct ComboBoxNoneState {
    highlights: Vec<Option<usize>>,
}

impl Component for ComboBoxNoneApp {
    type Message = Option<usize>;
    type Properties = ();
    type State = ComboBoxNoneState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        ComboBoxNoneState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state.highlights.push(msg);
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        ComboBox::new()
            .items(["Alpha", "Beta", "Gamma"])
            .query(self.query)
            .open(true)
            .selected(self.selected)
            .highlighted(self.highlighted)
            .on_highlight(ctx.link().callback(|i| i))
            .key("combo")
    }
}

#[test]
fn combo_box_selected_and_highlighted_support_none_and_on_highlight() {
    // Explicit selected(2) drives list highlight to 2; selected(None) clears it.
    let mut with_sel = TestBackend::new(ComboBoxNoneApp {
        query: "",
        selected: Some(2),
        highlighted: None,
    });
    with_sel.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    with_sel.render();
    let list = with_sel
        .capture_ui_snapshot()
        .widgets
        .into_iter()
        .find(|w| w.kind == tui_lipan::UiWidgetKind::List)
        .expect("open combo renders inner list");
    assert_eq!(list.selected_index, Some(2));

    let mut cleared = TestBackend::new(ComboBoxNoneApp {
        query: "zzz",
        selected: None,
        highlighted: None,
    });
    cleared.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    cleared.render();
    let list = cleared
        .capture_ui_snapshot()
        .widgets
        .into_iter()
        .find(|w| w.kind == tui_lipan::UiWidgetKind::List)
        .expect("open combo renders inner list");
    assert_eq!(list.selected_index, None);
    assert_eq!(list.rect.h, 3, "one empty message and two border rows");
    assert!(cleared.capture_frame().plain_text().contains("No matches"));

    // Explicit highlighted overrides selected and on_highlight fires on Down.
    let mut highlighted = TestBackend::new(ComboBoxNoneApp {
        query: "",
        selected: Some(0),
        highlighted: Some(1),
    });
    highlighted.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 12,
    });
    highlighted.render();
    assert!(highlighted.focus_key(&Key::from("combo")));
    highlighted.render();
    press(&mut highlighted, KeyCode::Down);
    assert_eq!(highlighted.state().highlights, vec![Some(2)]);
}

struct FilteredCombo;

#[derive(Clone)]
enum FilterMsg {
    Open(bool),
    Query(std::sync::Arc<str>),
    Highlight(Option<usize>),
    Commit(Option<usize>),
}

#[derive(Default)]
struct FilterState {
    query_changes: usize,
    open_changes: usize,
    open: bool,
    query: std::sync::Arc<str>,
    highlighted: Option<usize>,
    committed: Option<usize>,
}

impl Component for FilteredCombo {
    type Properties = ();
    type State = FilterState;
    type Message = FilterMsg;
    fn create_state(&self, _: &()) -> FilterState {
        FilterState::default()
    }

    fn update(&mut self, msg: FilterMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            FilterMsg::Open(open) => {
                ctx.state.open_changes += 1;
                ctx.state.open = open;
            }
            FilterMsg::Query(query) => {
                ctx.state.query_changes += 1;
                ctx.state.query = query;
            }
            FilterMsg::Highlight(index) => ctx.state.highlighted = index,
            FilterMsg::Commit(index) => ctx.state.committed = index,
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        ComboBox::new()
            .items([
                "red",
                "blue",
                "black",
                "brown",
                "blueberry",
                "bronze",
                "beige",
                "berry",
                "banana",
                "basil",
                "butter",
            ])
            .query(ctx.state.query.clone())
            .open(ctx.state.open)
            .on_open_change(ctx.link().callback(FilterMsg::Open))
            .list_border(false)
            .list_padding((1, 0))
            .highlighted(ctx.state.highlighted)
            .on_query_change(ctx.link().callback(FilterMsg::Query))
            .on_highlight(ctx.link().callback(FilterMsg::Highlight))
            .on_commit(
                ctx.link()
                    .callback(|ev: ComboBoxCommitEvent| FilterMsg::Commit(ev.index)),
            )
            .key("filter")
    }
}

#[test]
fn combo_arrows_move_the_highlight_without_editing_or_reopening() {
    let mut backend = TestBackend::new(FilteredCombo);
    backend.render();
    assert!(backend.focus_key(&Key::from("filter")));
    press(&mut backend, KeyCode::Char('b'));
    press(&mut backend, KeyCode::Char('l'));
    let query_changes = backend.state().query_changes;
    let open_changes = backend.state().open_changes;

    // "bl" matches blue, black and blueberry at source indices 1, 2 and 4.
    for (code, index) in [
        (KeyCode::Down, 2),
        (KeyCode::Up, 1),
        (KeyCode::Down, 2),
        (KeyCode::Up, 1),
    ] {
        press(&mut backend, code);
        assert_eq!(backend.state().highlighted, Some(index));
    }
    assert_eq!(backend.state().query_changes, query_changes);
    assert_eq!(backend.state().open_changes, open_changes);
    press(&mut backend, KeyCode::Char('u'));
    assert_eq!(backend.state().query.as_ref(), "blu");

    // Shift+Up still selects the query back to the start.
    backend
        .send_key(KeyEvent::new(KeyCode::Up, KeyMods::SHIFT))
        .unwrap();
    backend.pump().unwrap();
    backend.render();
    press(&mut backend, KeyCode::Char('r'));
    assert_eq!(backend.state().query.as_ref(), "r");
}

#[test]
fn combo_keeps_typing_and_pages_through_the_filtered_viewport() {
    let mut backend = TestBackend::new(FilteredCombo);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 32,
        h: 16,
    });
    backend.render();
    assert!(backend.focus_key(&Key::from("filter")));
    press(&mut backend, KeyCode::Char('b'));
    assert_eq!(dropdown_rect(&backend).h, 10);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 32,
        h: 9,
    });
    backend.render();
    assert_eq!(dropdown_rect(&backend).h, 6);
    press(&mut backend, KeyCode::PageDown);
    assert_eq!(
        backend.state().highlighted,
        Some(4),
        "four visible matches overlap by one row"
    );
    press(&mut backend, KeyCode::Char('l'));
    assert_eq!(backend.state().query.as_ref(), "bl");
    assert_eq!(dropdown_rect(&backend).h, 5, "three matches plus padding");
    press(&mut backend, KeyCode::Enter);
    assert_eq!(backend.state().committed, Some(4));
    assert!(!backend.state().open);
    press(&mut backend, KeyCode::Down);
    assert!(backend.state().open);
    press(&mut backend, KeyCode::Tab);
    assert!(!backend.state().open);
}

struct MultiSelectHighlightApp {
    highlighted: Option<usize>,
    selected_indices: Vec<usize>,
    disabled: bool,
}

#[derive(Default)]
struct MultiSelectHighlightState {
    highlights: Vec<usize>,
    toggles: Vec<MultiSelectToggleEvent>,
    commits: Vec<MultiSelectCommitEvent>,
}

impl Component for MultiSelectHighlightApp {
    type Message = MultiMsg;
    type Properties = ();
    type State = MultiSelectHighlightState;

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        MultiSelectHighlightState::default()
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            MultiMsg::Highlight(i) => ctx.state.highlights.push(i),
            MultiMsg::Toggle(ev) => ctx.state.toggles.push(ev),
            MultiMsg::Commit(ev) => ctx.state.commits.push(ev),
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        MultiSelect::new()
            .items(["One", "Two", "Three"])
            .selected_indices(self.selected_indices.clone())
            .highlighted(self.highlighted)
            .disabled(self.disabled)
            .on_highlight(ctx.link().callback(MultiMsg::Highlight))
            .on_toggle(ctx.link().callback(MultiMsg::Toggle))
            .on_commit(ctx.link().callback(MultiMsg::Commit))
            .key("multi")
    }
}

#[derive(Clone)]
enum MultiMsg {
    Highlight(usize),
    Toggle(MultiSelectToggleEvent),
    Commit(MultiSelectCommitEvent),
}

#[test]
fn multi_select_highlighted_none_clears_cursor_and_on_highlight_fires() {
    let mut cleared = TestBackend::new(MultiSelectHighlightApp {
        highlighted: None,
        selected_indices: Vec::new(),
        disabled: false,
    });
    cleared.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    cleared.render();
    let list = cleared
        .capture_ui_snapshot()
        .widgets
        .into_iter()
        .find(|w| w.kind == tui_lipan::UiWidgetKind::List)
        .expect("multi_select renders inner list");
    assert_eq!(list.selected_index, None);

    assert!(cleared.focus_key(&Key::from("multi")));
    cleared.render();
    // Space with no highlight must not toggle any row.
    press(&mut cleared, KeyCode::Char(' '));
    assert!(cleared.state().toggles.is_empty());

    // Down seeds highlight to 0 via on_highlight.
    press(&mut cleared, KeyCode::Down);
    assert_eq!(cleared.state().highlights, vec![0]);

    // Bare usize highlighted(1) works via Into<Option<usize>> and toggles row 1 on Space.
    let mut active = TestBackend::new(MultiSelectHighlightApp {
        highlighted: Some(1),
        selected_indices: Vec::new(),
        disabled: false,
    });
    active.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    active.render();
    assert!(active.focus_key(&Key::from("multi")));
    active.render();
    press(&mut active, KeyCode::Char(' '));
    assert_eq!(active.state().toggles.len(), 1);
    assert_eq!(active.state().toggles[0].index, 1);
    assert!(active.state().toggles[0].selected);
}

#[test]
fn multi_select_enter_commits_with_or_without_highlight_and_respects_disabled() {
    // Non-empty items + highlighted(None) + selected_indices([1]) + Enter -> one on_commit([1]).
    let mut cleared = TestBackend::new(MultiSelectHighlightApp {
        highlighted: None,
        selected_indices: vec![1],
        disabled: false,
    });
    cleared.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    cleared.render();
    assert!(cleared.focus_key(&Key::from("multi")));
    cleared.render();

    // Modified Enter (Ctrl+Enter has its own List callback) does not commit.
    cleared
        .send_key(KeyEvent::new(
            KeyCode::Enter,
            KeyMods {
                ctrl: true,
                ..KeyMods::default()
            },
        ))
        .unwrap();
    assert!(cleared.state().commits.is_empty());

    press(&mut cleared, KeyCode::Enter);
    assert_eq!(cleared.state().commits.len(), 1);
    assert_eq!(cleared.state().commits[0].selected_indices, vec![1]);

    // highlighted(Some(0)) + Enter -> exactly one on_commit([1]).
    let mut active = TestBackend::new(MultiSelectHighlightApp {
        highlighted: Some(0),
        selected_indices: vec![1],
        disabled: false,
    });
    active.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    active.render();
    assert!(active.focus_key(&Key::from("multi")));
    active.render();

    press(&mut active, KeyCode::Enter);
    assert_eq!(active.state().commits.len(), 1);
    assert_eq!(active.state().commits[0].selected_indices, vec![1]);

    // disabled -> Enter emits no on_commit.
    let mut disabled = TestBackend::new(MultiSelectHighlightApp {
        highlighted: Some(0),
        selected_indices: vec![1],
        disabled: true,
    });
    disabled.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 8,
    });
    disabled.render();
    let _ = disabled.focus_key(&Key::from("multi"));
    disabled.render();

    press(&mut disabled, KeyCode::Enter);
    assert!(disabled.state().commits.is_empty());
}
