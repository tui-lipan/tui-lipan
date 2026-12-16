//! An editable roster. Run with `cargo run --example table_grid`.
use tui_lipan::prelude::*;

struct Roster;
struct Record {
    id: usize,
    name: String,
    team: String,
}
struct Draft {
    text: String,
    cursor: usize,
    anchor: Option<usize>,
    invalid: bool,
}
struct State {
    rows: Vec<Record>,
    columns: [TableColumn; 3],
    row: ItemId,
    column: ItemId,
    sort: Option<TableSort>,
    draft: Option<Draft>,
}
#[derive(Clone, Debug)]
enum Msg {
    Select(TableCellEvent),
    Activate(TableCellEvent),
    Header(TableHeaderEvent),
    Resize(TableResizeEvent),
    Type(InputEvent),
    Save,
    Cancel,
}

impl State {
    fn reorder(&mut self) {
        if let Some(sort) = &self.sort {
            self.rows.sort_by(|a, b| {
                let order = match &sort.column_id {
                    ItemId::Text(id) if id.as_ref() == "name" => a.name.cmp(&b.name),
                    ItemId::Text(id) if id.as_ref() == "team" => a.team.cmp(&b.team),
                    _ => a.id.cmp(&b.id),
                };
                if sort.direction == TableSortDirection::Descending {
                    order.reverse()
                } else {
                    order
                }
            });
        }
    }
}

impl Component for Roster {
    type State = State;
    type Message = Msg;
    type Properties = ();
    fn create_state(&self, _: &()) -> State {
        let rows = [
            ("Inez", "Support"),
            ("Bao", "Platform"),
            ("Mika", "Design"),
            ("Ada", "Support"),
            ("Lee", "Platform"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (name, team))| Record {
            id: i + 1,
            name: name.into(),
            team: team.into(),
        })
        .collect();
        State {
            rows,
            columns: [
                TableColumn::new("id", "ID")
                    .sortable(true)
                    .width(ColumnWidth::Fixed(5)),
                TableColumn::new("name", "Name")
                    .sortable(true)
                    .resizable(true)
                    .width(ColumnWidth::Fixed(18))
                    .min_width(7),
                TableColumn::new("team", "Team")
                    .sortable(true)
                    .resizable(true)
                    .width(ColumnWidth::Fill(1))
                    .min_width(12),
            ],
            row: 1usize.into(),
            column: "name".into(),
            sort: None,
            draft: None,
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.request_focus("roster");
        Update::none()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        match msg {
            Msg::Select(event) => {
                if let Some(id) = event.row.id {
                    state.row = id;
                    state.column = event.column_id;
                }
            }
            Msg::Activate(event) => {
                if event.column == 0 {
                    return Update::none();
                }
                state.draft = Some(Draft {
                    text: event.value.to_string(),
                    cursor: event.value.len(),
                    anchor: Some(0),
                    invalid: false,
                });
                ctx.request_focus("editor");
            }
            Msg::Header(event) => {
                state.sort = event.sort;
                state.reorder();
            }
            Msg::Resize(event) => {
                state.columns[event.column].width = ColumnWidth::Fixed(event.width)
            }
            Msg::Type(event) => {
                if let Some(draft) = &mut state.draft {
                    draft.text = event.value.to_string();
                    draft.cursor = event.cursor;
                    draft.anchor = event.anchor;
                    draft.invalid = false;
                }
            }
            Msg::Save => {
                let Some(draft) = &mut state.draft else {
                    return Update::none();
                };
                if draft.text.trim().is_empty() {
                    draft.invalid = true;
                    return Update::render();
                }
                if let Some(row) = state
                    .rows
                    .iter_mut()
                    .find(|r| state.row == ItemId::from(r.id))
                {
                    let target = if state.column == ItemId::from("name") {
                        &mut row.name
                    } else {
                        &mut row.team
                    };
                    *target = draft.text.trim().to_owned();
                }
                state.draft = None;
                state.reorder();
                ctx.request_focus("roster");
            }
            Msg::Cancel => {
                state.draft = None;
                ctx.request_focus("roster");
            }
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let table = Table::new()
            .columns(state.columns.clone())
            .pinned_columns(1)
            .rows(state.rows.iter().map(|r| {
                TableRow::new([r.id.to_string(), r.name.clone(), r.team.clone()]).id(r.id)
            }))
            .selected_id(state.row.clone())
            .cursor_column(state.column.clone())
            .cursor_style(Style::new().bold().underline())
            .sort(state.sort.clone())
            .header_style(Style::new().bold().fg(Color::Cyan))
            .scrollbar(true)
            .on_cell_select(ctx.link().callback(Msg::Select))
            .on_cell_activate(ctx.link().callback(Msg::Activate))
            .on_header_activate(ctx.link().callback(Msg::Header))
            .on_column_resize(ctx.link().callback(Msg::Resize))
            .key("roster");
        let editor = state.draft.as_ref().map_or_else(
            || Element::from(Spacer::new()),
            |draft| {
                Input::new(draft.text.clone())
                    .cursor(draft.cursor)
                    .anchor(draft.anchor)
                    .error(draft.invalid.then_some("Required"))
                    .reserve_error_row(true)
                    .on_change(ctx.link().callback(Msg::Type))
                    .on_submit(ctx.link().callback(|_| Msg::Save))
                    .key("editor")
            },
        );
        VStack::new()
            .child(
                Text::new("Roster   ·   Arrows move   Enter edits   Esc cancels")
                    .style(Style::new().bold()),
            )
            .child(
                Popover::new()
                    .trigger(table)
                    .anchor_table_cursor(true)
                    .fit_trigger_width(true)
                    .open(state.draft.is_some())
                    .content(editor)
                    .on_close(ctx.link().callback(|_| Msg::Cancel)),
            )
            .child(Text::new(
                "Ctrl+Enter sorts   Ctrl+←/→ resizes   Drag the header gap",
            ))
            .into()
    }
}
fn main() -> Result<()> {
    App::new().title("Roster").mount(Roster).run()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tui_lipan::TestBackend;
    fn press(b: &mut TestBackend<Roster>, code: KeyCode) {
        b.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap();
        b.pump().unwrap();
        b.render();
    }
    #[test]
    fn editor_tracks_visible_cell_bounds_and_closes_if_hidden() {
        let mut b = TestBackend::new(Roster);
        b.render();
        press(&mut b, KeyCode::Enter);
        let initial = b.rect_of_key(&Key::from("editor")).unwrap();
        assert_eq!(initial.w, 18);
        assert!(initial.x >= 5);
        b.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 12,
            h: 12,
        });
        b.render();
        let narrow = b.rect_of_key(&Key::from("editor")).unwrap();
        assert!(narrow.w < initial.w && narrow.w > 0);
        assert!(i32::from(narrow.x) + i32::from(narrow.w) <= 12);

        // A remote filter can remove the active record while the editor is open.
        b.state_mut().rows.remove(0);
        b.render();
        b.pump().unwrap();
        b.render();
        assert!(b.state().draft.is_none());
        assert_eq!(b.focused_key(), Some(&Key::from("roster")));
    }

    #[test]
    fn editor_validates_commits_and_restores_focus() {
        let mut b = TestBackend::new(Roster);
        b.render();
        press(&mut b, KeyCode::Enter);
        assert_eq!(b.focused_key(), Some(&Key::from("editor")));
        press(&mut b, KeyCode::Backspace);
        press(&mut b, KeyCode::Enter);
        assert!(b.state().draft.as_ref().unwrap().invalid);
        press(&mut b, KeyCode::Char('Z'));
        press(&mut b, KeyCode::Enter);
        assert_eq!(b.state().rows[0].name, "Z");
        assert_eq!(b.focused_key(), Some(&Key::from("roster")));
        press(&mut b, KeyCode::Enter);
        press(&mut b, KeyCode::Char('X'));
        press(&mut b, KeyCode::Esc);
        assert_eq!(b.state().rows[0].name, "Z");
        assert_eq!(b.focused_key(), Some(&Key::from("roster")));
    }
}
