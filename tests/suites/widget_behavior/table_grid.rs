use tui_lipan::prelude::*;
use tui_lipan::{AutomationOptions, AutomationSession, Selector, SemanticRole};

struct GridCheck;
impl Component for GridCheck {
    type State = ();
    type Message = ();
    type Properties = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        Table::new()
            .header(["ID", "Name"])
            .widths([ColumnWidth::Fixed(4), ColumnWidth::Fill(1)])
            .column_spacing(2)
            .selected(None)
            .rows((0..1000).map(|i| TableRow::new([i.to_string(), format!("item-{i}")])))
            .into()
    }
}

#[test]
fn semantic_columns_match_the_painted_grid() {
    let session =
        AutomationSession::new(GridCheck, AutomationOptions::default().viewport(40, 5)).unwrap();
    let snap = session.snapshot();
    assert_eq!(snap.frame.to_fixed_grid_lines()[1].find("item-0"), Some(6));
    let found = session.discover(&Selector::point(6, 1));
    assert_eq!(found[0].name.as_deref(), Some("item-0"));
    assert_eq!(found[0].bounds.x, 6);
    assert_eq!(found[0].bounds.w, 34);
    assert_eq!(
        session.discover(&Selector::point(6, 0))[0].name.as_deref(),
        Some("Name")
    );
    assert_eq!(
        session.discover(&Selector::point(4, 1))[0].role,
        SemanticRole::Row
    );
    let cells = snap
        .semantics
        .nodes()
        .filter(|n| n.role == SemanticRole::Cell)
        .collect::<Vec<_>>();
    assert_eq!(cells.len(), 2000);
    assert_eq!(cells.iter().filter(|n| n.in_view).count(), 8);
}

use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::{AutomationScrollDirection, AutomationStep, TestBackend};

#[test]
fn windowed_projection_is_bounded_and_scroll_retrieves_the_next_rows() {
    let mut session = AutomationSession::with_windowed_tables(
        App::new(),
        GridCheck,
        (),
        AutomationOptions::default().viewport(40, 5),
    )
    .unwrap();
    let count = |s: &AutomationSession<GridCheck>| {
        s.snapshot()
            .semantics
            .nodes()
            .filter(|n| n.role == SemanticRole::Cell)
            .count()
    };
    assert_eq!(count(&session), 8);
    let node = session
        .snapshot()
        .semantics
        .nodes()
        .find(|n| n.role == SemanticRole::Table)
        .unwrap();
    let info = node.table.as_ref().unwrap();
    assert_eq!((info.row_count, info.column_count), (1000, 2));
    assert!(
        session
            .discover(&Selector::role(SemanticRole::Cell).name("item-4"))
            .is_empty()
    );
    session
        .execute(AutomationStep::scroll(
            Some(Selector::role(SemanticRole::Table)),
            AutomationScrollDirection::Down,
        ))
        .unwrap();
    assert_eq!(count(&session), 8);
    assert!(
        !session
            .discover(&Selector::role(SemanticRole::Cell).name("item-4"))
            .is_empty()
    );
}

struct Grid;
struct GridState {
    rows: Vec<usize>,
    current: Option<ItemId>,
    cursor: ItemId,
    width: u16,
    sort: Option<TableSort>,
    selections: Vec<TableCellEvent>,
    activations: Vec<TableCellEvent>,
}
#[derive(Clone, Debug)]
enum Msg {
    Select(TableCellEvent),
    Activate(TableCellEvent),
    Resize(TableResizeEvent),
    Sort(TableHeaderEvent),
}
impl Component for Grid {
    type State = GridState;
    type Message = Msg;
    type Properties = ();
    fn create_state(&self, _: &()) -> Self::State {
        GridState {
            rows: vec![0, 1, 2, 3],
            current: Some(0usize.into()),
            cursor: "name".into(),
            width: 8,
            sort: None,
            selections: vec![],
            activations: vec![],
        }
    }
    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Select(event) => {
                ctx.state.current = event.row.id.clone();
                ctx.state.cursor = event.column_id.clone();
                ctx.state.selections.push(event);
            }
            Msg::Activate(event) => ctx.state.activations.push(event),
            Msg::Resize(event) => ctx.state.width = event.width,
            Msg::Sort(event) => {
                ctx.state.sort = event.sort;
                ctx.state.rows.reverse();
            }
        }
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        Table::new()
            .columns([
                TableColumn::new("id", "ID").width(ColumnWidth::Fixed(4)),
                TableColumn::new("name", "Name")
                    .width(ColumnWidth::Fixed(ctx.state.width))
                    .min_width(5)
                    .max_width(11)
                    .sortable(true)
                    .resizable(true),
                TableColumn::new("state", "State").width(ColumnWidth::Fixed(7)),
            ])
            .column_spacing(2)
            .pinned_columns(1)
            .scroll_keys(ScrollKeymap::DEFAULT | ScrollKeymap::VIM_JUMP)
            .rows(ctx.state.rows.iter().map(|&id| {
                TableRow::new([id.to_string(), format!("name-{id}"), format!("state-{id}")])
                    .id(id)
                    .disabled(id == 1)
            }))
            .selected_id(ctx.state.current.clone())
            .selected(3)
            .cursor_column(ctx.state.cursor.clone())
            .extend_cursor_style(Style::new().bold())
            .sort(ctx.state.sort.clone())
            .on_header_activate(ctx.link().callback(Msg::Sort))
            .on_column_resize(ctx.link().callback(Msg::Resize))
            .on_cell_select(ctx.link().callback(Msg::Select))
            .on_cell_activate(ctx.link().callback(Msg::Activate))
            .key("grid")
    }
}
fn grid(width: u16) -> TestBackend<Grid> {
    let mut b = TestBackend::new(Grid);
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: width,
        h: 6,
    });
    b.render();
    assert!(b.focus_key(&Key::from("grid")));
    b.render();
    b
}
fn press(b: &mut TestBackend<Grid>, code: KeyCode, mods: KeyMods) {
    b.send_key(KeyEvent::new(code, mods)).unwrap();
    b.pump().unwrap();
    b.render();
}
fn mouse(b: &mut TestBackend<Grid>, x: u16, y: u16, kind: MouseKind) {
    b.send_mouse(MouseEvent {
        x,
        y,
        kind,
        mods: KeyMods::NONE,
    })
    .unwrap();
    b.pump().unwrap();
    b.render();
}

#[test]
fn cursor_extension_keeps_the_underline_on_the_active_cell_only() {
    let mut b = grid(32);
    let frame = b.capture_frame();
    assert!(frame.cell(6, 1).modifiers.underline.is_some());
    assert!(frame.cell(6, 1).modifiers.bold);
    assert!(frame.cell(0, 1).modifiers.underline.is_none());
    press(&mut b, KeyCode::Right, KeyMods::NONE);
    let next = b.capture_frame();
    assert!(next.cell(6, 1).modifiers.underline.is_none());
    assert!(next.cell(16, 1).modifiers.underline.is_some());
}

#[test]
fn sort_and_reveal_keep_business_identity_across_order_and_size_changes() {
    let mut b = grid(15);
    press(&mut b, KeyCode::Enter, KeyMods::CTRL);
    assert_eq!(
        b.state().sort.as_ref().unwrap().direction,
        TableSortDirection::Ascending
    );
    assert!(b.capture_frame().to_fixed_grid_lines()[0].contains("↑ Name"));
    press(&mut b, KeyCode::Enter, KeyMods::NONE);
    let event = b.state().activations.last().unwrap();
    assert_eq!(
        (event.row.index, event.row.id.as_ref()),
        (3, Some(&ItemId::from(0usize)))
    );
    assert_eq!(event.value.as_ref(), "name-0");
    assert_eq!(
        event.bounds,
        Rect {
            x: 6,
            y: 4,
            w: 8,
            h: 1
        }
    );
    press(&mut b, KeyCode::Right, KeyMods::NONE);
    assert_eq!(b.state().cursor, ItemId::from("state"));
    assert!(b.capture_frame().to_fixed_grid_lines()[4].starts_with("0     state-0"));
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 5,
        h: 3,
    });
    b.render();
    assert!(
        b.capture_frame()
            .to_fixed_grid_lines()
            .iter()
            .any(|r| r.contains("stat"))
    );
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 30,
        h: 6,
    });
    b.render();
    press(&mut b, KeyCode::Enter, KeyMods::NONE);
    assert_eq!(b.state().activations.last().unwrap().bounds.x, 16);
    mouse(&mut b, 6, 0, MouseKind::Down(MouseButton::Left));
    assert_eq!(
        b.state().sort.as_ref().unwrap().direction,
        TableSortDirection::Descending
    );
    assert_eq!(b.state().current, Some(0usize.into()));
}

#[test]
fn clipped_header_resizes_from_the_requested_width() {
    // The pinned ID yields all six cells to the eight-cell Name column.
    let mut b = grid(6);
    press(&mut b, KeyCode::Right, KeyMods::CTRL);
    assert_eq!(b.state().width, 9);
    press(&mut b, KeyCode::Left, KeyMods::CTRL);
    assert_eq!(b.state().width, 8);
    mouse(&mut b, 5, 0, MouseKind::Down(MouseButton::Left));
    mouse(&mut b, 4, 0, MouseKind::Drag(MouseButton::Left));
    mouse(&mut b, 4, 0, MouseKind::Up(MouseButton::Left));
    assert_eq!(b.state().width, 7);
}

#[test]
fn vim_jumps_skip_disabled_endpoints_in_the_same_direction_as_home_and_end() {
    let mut b = grid(32);
    b.state_mut().rows = vec![1, 2, 0, 3];
    b.render();
    press(&mut b, KeyCode::Char('g'), KeyMods::NONE);
    assert_eq!(b.state().current, Some(2usize.into()));
    b.state_mut().rows = vec![2, 0, 3, 1];
    b.render();
    press(&mut b, KeyCode::Char('G'), KeyMods::NONE);
    assert_eq!(b.state().current, Some(3usize.into()));
}

#[test]
fn a_missing_cursor_column_starts_cell_navigation_in_the_first_column() {
    let mut b = grid(32);
    b.state_mut().cursor = "removed".into();
    b.render();
    press(&mut b, KeyCode::Down, KeyMods::NONE);
    assert_eq!(b.state().current, Some(2usize.into()));
    assert_eq!(b.state().cursor, ItemId::from("id"));
    press(&mut b, KeyCode::Right, KeyMods::NONE);
    assert_eq!(b.state().cursor, ItemId::from("name"));
}

#[test]
fn header_drag_and_keyboard_emit_bounded_widths_and_release_outside_grid() {
    let mut b = grid(32);
    press(&mut b, KeyCode::Right, KeyMods::CTRL);
    assert_eq!(b.state().width, 9);
    mouse(&mut b, 15, 0, MouseKind::Down(MouseButton::Left));
    mouse(&mut b, 27, 1, MouseKind::Drag(MouseButton::Left));
    assert_eq!(b.state().width, 11);
    mouse(&mut b, 0, 5, MouseKind::Up(MouseButton::Left));
    assert_eq!(b.state().width, 5);
    assert!(b.state().sort.is_none());
    assert!(b.state().selections.is_empty());
    mouse(&mut b, 13, 1, MouseKind::Down(MouseButton::Left));
    let event = b.state().selections.last().unwrap();
    assert_eq!(event.value.as_ref(), "state-0");
    assert_eq!(event.bounds.x, 13);
}

#[test]
fn disabled_ambiguous_and_missing_rows_never_activate_a_different_record() {
    let mut b = grid(32);
    mouse(&mut b, 6, 2, MouseKind::Down(MouseButton::Left));
    assert!(b.state().selections.is_empty());
    press(&mut b, KeyCode::Down, KeyMods::NONE);
    assert_eq!(b.state().current, Some(2usize.into()));
    for current in [
        Some(1usize.into()),
        None,
        Some(5usize.into()),
        Some(2usize.into()),
    ] {
        b.state_mut().rows = vec![0, 1, 2, 2];
        b.state_mut().current = current;
        b.render();
        press(&mut b, KeyCode::Enter, KeyMods::NONE);
    }
    assert!(b.state().activations.is_empty());
    b.state_mut().rows = vec![3, 2, 1, 0];
    b.render();
    press(&mut b, KeyCode::Enter, KeyMods::NONE);
    assert_eq!(b.state().activations[0].value.as_ref(), "name-2");
}

#[test]
fn semantic_cell_identity_survives_sorting() {
    let mut session =
        AutomationSession::new(Grid, AutomationOptions::default().viewport(32, 6)).unwrap();
    let selected = |s: &AutomationSession<Grid>| {
        let n = s
            .snapshot()
            .semantics
            .nodes()
            .find(|n| n.role == SemanticRole::Cell && n.selected == Some(true))
            .unwrap();
        let info = n.table.as_ref().unwrap();
        assert_eq!(info.column_id, Some(ItemId::from("name")));
        assert_eq!(info.row_id, Some(0usize.into()));
        (n.id, info.row, n.bounds.y)
    };
    let (id, _, _) = selected(&session);
    let handle = session.discover(&Selector::point(14, 0));
    assert_eq!(handle[0].role, SemanticRole::Separator);
    assert_eq!(handle[0].name.as_deref(), Some("Resize Name"));
    session
        .execute(AutomationStep::click(
            Selector::role(SemanticRole::ColumnHeader).name("Name"),
        ))
        .unwrap();
    assert_eq!(selected(&session), (id, Some(3), 4));
}

struct Uneven;
impl Component for Uneven {
    type State = ();
    type Message = ();
    type Properties = ();
    fn create_state(&self, _: &()) {}
    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
    fn view(&self, _: &Context<Self>) -> Element {
        Table::new()
            .header(
                TableRow::new(["No", "Given\nname"])
                    .auto_height()
                    .bottom_margin(1),
            )
            .widths([ColumnWidth::Fixed(4), ColumnWidth::Fill(1)])
            .column_spacing(2)
            .row_gap(1)
            .border(true)
            .padding((0, 1))
            .scrollbar(true)
            .scrollbar_config(
                tui_lipan::ScrollbarConfig::new()
                    .variant(tui_lipan::ScrollbarVariant::Standalone)
                    .gap(1),
            )
            .rows((0..30).map(|id| {
                TableRow::new([id.to_string(), format!("name-{id}\nsecond")])
                    .auto_height()
                    .bottom_margin(1)
            }))
            .show_scroll_indicators(true)
            .selected(24)
            .into()
    }
}
#[test]
fn multiline_and_spaced_rows_respect_indicators_and_standalone_scrollbar() {
    let session =
        AutomationSession::new(Uneven, AutomationOptions::default().viewport(28, 14)).unwrap();
    let rows = session.snapshot().frame.to_fixed_grid_lines();
    let y = rows.iter().position(|row| row.contains("name-24")).unwrap() as u16;
    let found = session.discover(&Selector::point(8, y + 1));
    assert_eq!(found[0].name.as_deref(), Some("name-24\nsecond"));
    assert_eq!(
        found[0].bounds,
        Rect {
            x: 8,
            y: y as i16,
            w: 16,
            h: 2
        }
    );
    assert_eq!(
        session.discover(&Selector::point(8, 3))[0].name.as_deref(),
        Some("Given\nname")
    );
    for (x, y) in [
        (8, 1),
        (8, 4),
        (8, 5),
        (8, y + 2),
        (8, 12),
        (24, y),
        (25, y),
    ] {
        assert_ne!(
            session.discover(&Selector::point(x, y))[0].role,
            SemanticRole::Cell
        );
    }
}
