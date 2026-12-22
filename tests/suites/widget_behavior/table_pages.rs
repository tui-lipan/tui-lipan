//! Rows that load on demand. Requests are answered by hand to control their order.
use tui_lipan::core::event::MouseKind;
use tui_lipan::prelude::*;
use tui_lipan::{AutomationOptions, AutomationSession, SemanticRole, TestBackend};
use tui_lipan::{TablePageRequest, TablePages};

struct Remote;

struct State {
    pages: TablePages,
    total: usize,
    descending: bool,
    row: Option<ItemId>,
    draft: Option<String>,
    requests: Vec<TablePageRequest>,
    selected: Vec<usize>,
}

#[derive(Clone, Debug)]
enum Msg {
    Load(TablePageRequest),
    Answer(TablePageRequest),
    Fail(TablePageRequest),
    Select(TableCellEvent),
    Edit,
    Reverse,
    CloseEditor,
    Render,
}

impl State {
    fn id_at(&self, index: usize) -> usize {
        if self.descending {
            self.total - 1 - index
        } else {
            index
        }
    }
}

impl Component for Remote {
    type State = State;
    type Message = Msg;
    type Properties = usize;

    fn create_state(&self, total: &usize) -> State {
        State {
            pages: TablePages::new().page_size(10).max_pages(6),
            total: *total,
            descending: false,
            row: Some(0usize.into()),
            draft: None,
            requests: Vec::new(),
            selected: Vec::new(),
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        match msg {
            Msg::Load(request) => {
                state.requests.push(request);
                return Update::none();
            }
            Msg::Answer(request) => {
                let rows: Vec<_> = request
                    .rows()
                    .map(|index| state.id_at(index))
                    .map(|id| TableRow::new([id.to_string(), format!("record {id}")]).id(id))
                    .collect();
                state.pages.insert(&request, state.total, rows);
            }
            Msg::Fail(request) => {
                state.pages.fail(&request);
            }
            Msg::Select(event) => {
                state.selected.push(event.row.index);
                state.row = event.row.id;
            }
            Msg::Edit => {
                state.draft = Some("draft".into());
                ctx.request_focus("editor");
            }
            Msg::Reverse => {
                state.descending = !state.descending;
                state.pages.reset(state.pages.len());
            }
            Msg::CloseEditor => state.draft = None,
            Msg::Render => {}
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let table = Table::new()
            .columns([
                TableColumn::new("id", "ID"),
                TableColumn::new("name", "Name"),
            ])
            .pages(&state.pages)
            .placeholder(["…"])
            .on_load(ctx.link().callback(Msg::Load))
            .selected_id(state.row.clone())
            .cursor_column("name")
            .on_cell_select(ctx.link().callback(Msg::Select))
            .key("table");
        Popover::new()
            .trigger(table)
            .anchor_table_cursor(true)
            .open(state.draft.is_some())
            .content(Input::new(state.draft.clone().unwrap_or_default()).key("editor"))
            .on_close(ctx.link().callback(|_| Msg::CloseEditor))
            .into()
    }
}

fn mount(total: usize) -> TestBackend<Remote> {
    let mut b = TestBackend::new_with_props(Remote, total);
    b.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 6,
    });
    b.render();
    b.pump().unwrap();
    answer_all(&mut b);
    b.focus_key(&"table".into());
    b
}

fn send(b: &mut TestBackend<Remote>, msg: Msg) {
    b.dispatch(msg).unwrap();
    b.pump().unwrap();
    b.render();
}

fn answer_all(b: &mut TestBackend<Remote>) {
    while !b.state().requests.is_empty() {
        let request = b.state_mut().requests.remove(0);
        send(b, Msg::Answer(request));
    }
}

fn press(b: &mut TestBackend<Remote>, code: KeyCode) {
    b.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap();
    b.pump().unwrap();
    b.render();
}

fn text(b: &TestBackend<Remote>) -> String {
    b.capture_frame().plain_text()
}

#[test]
fn a_late_page_cannot_replace_the_new_order_or_detach_a_draft() {
    let mut b = mount(1_000_000);
    press(&mut b, KeyCode::Down);
    press(&mut b, KeyCode::Down);
    assert_eq!(b.state().row, Some(2usize.into()));
    for _ in 0..3 {
        press(&mut b, KeyCode::PageDown);
        answer_all(&mut b);
    }
    let record = b.state().row.clone().unwrap();
    send(&mut b, Msg::Edit);
    assert!(b.rect_of_key(&"editor".into()).is_some());

    // Leave a request open, then change the order.
    send(&mut b, Msg::Reverse);
    let old = b.state_mut().requests.remove(0);
    send(&mut b, Msg::Reverse);
    let current = b.state_mut().requests.remove(0);
    assert_eq!(old.rows(), current.rows());
    assert!(b.rect_of_key(&"editor".into()).is_none(), "record unknown");
    send(&mut b, Msg::Reverse);
    let newest = b.state_mut().requests.remove(0);
    send(&mut b, Msg::Answer(newest));
    let painted = text(&b);
    assert!(painted.contains("record 9999"), "{painted}");
    assert_eq!(b.state().pages.len(), Some(1_000_000));

    // Both abandoned orders arrive last.
    send(&mut b, Msg::Answer(old));
    send(&mut b, Msg::Answer(current));
    assert_eq!(text(&b), painted);
    assert_eq!(b.state().draft.as_deref(), Some("draft"));
    assert_eq!(b.state().row, Some(record.clone()));
    assert!(b.rect_of_key(&"editor".into()).is_none());

    // The application asks its source where the record went.
    let ItemId::Number(id) = record.clone() else {
        panic!("numeric id")
    };
    let index = 999_999 - id as usize;
    b.state_mut().pages.locate(record, index);
    send(&mut b, Msg::Render);
    answer_all(&mut b);
    let editor = b.rect_of_key(&"editor".into()).expect("editor returns");
    let painted = text(&b);
    let row = painted
        .lines()
        .position(|line| line.contains(&format!("{id} ")))
        .unwrap();
    // The popover opens above the cell when the space below is too small.
    let row = row as i16;
    let edges = [editor.y - 1, editor.y + editor.h as i16];
    assert!(edges.contains(&row), "{editor:?} {painted}");

    // A record that is gone closes its editor.
    let gone = b.state().row.clone().unwrap();
    b.state_mut().pages.reset(1_000_000);
    b.state_mut().pages.locate(gone, None);
    send(&mut b, Msg::Render);
    assert_eq!(b.state().draft, None);
}

#[test]
fn work_follows_the_viewport_and_not_the_collection() {
    let measure = |total: usize| {
        let mut b = mount(total);
        let mut requested = 0;
        let mut pages = 0;
        for _ in 0..60 {
            b.send_mouse(MouseEvent {
                x: 1,
                y: 3,
                kind: MouseKind::ScrollDown,
                mods: KeyMods::NONE,
            })
            .unwrap();
            b.pump().unwrap();
            requested += b
                .state()
                .requests
                .iter()
                .map(|r| r.rows().len())
                .sum::<usize>();
            answer_all(&mut b);
            pages = pages.max(b.state().pages.loaded_pages());
        }
        (requested, pages, text(&b))
    };
    let small = measure(1_000);
    let large = measure(1_000_000);
    assert_eq!(small, large);
    assert!(small.1 <= 6, "{} pages", small.1);
    assert!(small.0 < 250, "{} rows", small.0);
}

#[test]
fn semantics_expose_the_logical_count_and_mark_missing_rows_busy() {
    let session = |total| {
        AutomationSession::with_app(
            App::new(),
            Remote,
            total,
            AutomationOptions::default().viewport(40, 6),
        )
        .unwrap()
    };
    let count = |total| {
        let session = session(total);
        let nodes: Vec<_> = session.snapshot().semantics.nodes().collect();
        assert!(
            nodes
                .iter()
                .filter(|n| n.role == SemanticRole::Row && n.table.as_ref().unwrap().row.is_some())
                .all(|n| n.busy)
        );
        nodes.len()
    };
    assert_eq!(count(1_000), count(1_000_000));
}

#[test]
fn moving_past_the_loaded_rows_selects_once_they_arrive() {
    let mut b = mount(1_000);
    press(&mut b, KeyCode::End);
    assert!(b.state().selected.is_empty(), "nothing to report yet");
    assert!(text(&b).contains('…'));
    press(&mut b, KeyCode::Up);
    answer_all(&mut b);
    assert_eq!(b.state().selected, [998]);
    assert_eq!(b.state().row, Some(998usize.into()));

    // Scrolling elsewhere abandons the move.
    let mut b = mount(1_000);
    press(&mut b, KeyCode::End);
    b.send_mouse(MouseEvent {
        x: 1,
        y: 3,
        kind: MouseKind::ScrollUp,
        mods: KeyMods::NONE,
    })
    .unwrap();
    b.pump().unwrap();
    answer_all(&mut b);
    assert!(b.state().selected.is_empty());
}

#[test]
fn a_failed_request_waits_for_retry() {
    let mut b = TestBackend::new_with_props(Remote, 1_000);
    b.render();
    b.pump().unwrap();
    let request = b.state_mut().requests.remove(0);
    send(&mut b, Msg::Fail(request));
    send(&mut b, Msg::Render);
    assert!(b.state().requests.is_empty());
    assert!(b.state().pages.has_failed());
    b.state_mut().pages.retry();
    send(&mut b, Msg::Render);
    answer_all(&mut b);
    assert!(text(&b).contains("record 0"));
}
