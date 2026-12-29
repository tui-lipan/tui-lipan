//! Rows that load on demand. Requests are answered by hand to control their order.
use tui_lipan::core::event::MouseKind;
use tui_lipan::prelude::*;
use tui_lipan::{AutomationOptions, AutomationSession, SemanticRole, TestBackend};
use tui_lipan::{TablePageRequest, TablePages};

#[derive(Default)]
struct Remote {
    /// The length is known before the first answer.
    known: bool,
}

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
    /// The first rows of a request only.
    Partial(TablePageRequest, usize),
    Choose(usize),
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
        let mut pages = TablePages::new().page_size(10).max_pages(6);
        pages.reset(self.known.then_some(*total));
        State {
            pages,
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
            Msg::Partial(request, count) => {
                let rows = request.rows().take(count);
                let rows = rows.map(|id| TableRow::new([id.to_string(), format!("record {id}")]));
                state.pages.insert(&request, state.total, rows);
            }
            Msg::Choose(id) => state.row = Some(id.into()),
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
    let mut b = TestBackend::new_with_props(Remote::default(), total);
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
    assert_eq!(b.state().pages.position(&record), None);
    b.state_mut().pages.locate(record.clone(), index);
    send(&mut b, Msg::Render);
    answer_all(&mut b);
    assert_eq!(b.state().pages.position(&record), Some(index));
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
fn record_positions_follow_page_edits_and_reject_duplicate_ids() {
    let mut b = mount(1_000_000);
    let id = ItemId::from(2usize);
    assert_eq!(b.state().pages.position(&id), Some(2));
    assert!(
        b.state_mut()
            .pages
            .set_row(4, TableRow::new(["duplicate"]).id(id.clone()))
    );
    assert_eq!(b.state().pages.position(&id), None);
    assert!(
        b.state_mut()
            .pages
            .set_row(2, TableRow::new(["replacement"]).id(10_000usize))
    );
    assert_eq!(b.state().pages.position(&id), Some(4));
    send(&mut b, Msg::Reverse);
    assert_eq!(b.state().pages.position(&id), None);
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
            Remote { known: true },
            total,
            AutomationOptions::default().viewport(40, 6),
        )
        .unwrap()
    };
    let count = |total| {
        let session = session(total);
        let nodes: Vec<_> = session.snapshot().semantics.nodes().collect();
        let table = nodes.iter().find(|n| n.role == SemanticRole::Table);
        assert_eq!(table.unwrap().table.as_ref().unwrap().row_count, total);
        let mut rows = nodes
            .iter()
            .filter(|n| n.role == SemanticRole::Row && n.table.as_ref().unwrap().row.is_some())
            .peekable();
        assert!(rows.peek().is_some());
        assert!(rows.all(|n| n.busy && n.actions.is_empty()));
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
    let mut b = TestBackend::new_with_props(Remote::default(), 1_000);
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

#[test]
fn an_incomplete_page_is_requested_again_or_reported() {
    let mut b = mount(8);
    b.state_mut().pages.reset(8);
    send(&mut b, Msg::Render);
    let request = b.state_mut().requests.remove(0);
    assert_eq!(request.rows(), 0..8);
    // The collection grew after the request, so the page is no longer complete.
    b.state_mut().total = 20;
    send(&mut b, Msg::Partial(request, 8));
    assert_eq!(b.state().requests.len(), 1, "{}", text(&b));
    let request = b.state_mut().requests.remove(0);
    assert_eq!(request.rows(), 0..10);
    // An answer that lost rows on the way waits for a retry.
    send(&mut b, Msg::Partial(request, 3));
    send(&mut b, Msg::Render);
    assert!(b.state().pages.has_failed());
    assert!(b.state().requests.is_empty());
    b.state_mut().pages.retry();
    send(&mut b, Msg::Render);
    answer_all(&mut b);
    press(&mut b, KeyCode::End);
    answer_all(&mut b);
    assert!(text(&b).contains("record 19"), "{}", text(&b));
}

#[test]
fn a_selection_made_by_the_app_wins_over_a_waiting_move() {
    let mut b = mount(1_000);
    press(&mut b, KeyCode::End);
    send(&mut b, Msg::Choose(5));
    answer_all(&mut b);
    assert!(b.state().selected.is_empty());
    assert_eq!(b.state().row, Some(5usize.into()));

    // Also when neither the old nor the new choice is loaded.
    let mut b = mount(1_000);
    b.state_mut().row = None;
    send(&mut b, Msg::Render);
    press(&mut b, KeyCode::End);
    send(&mut b, Msg::Choose(500));
    answer_all(&mut b);
    assert!(b.state().selected.is_empty());
    assert_eq!(b.state().row, Some(500usize.into()));

    // Following an earlier key is not a choice of its own.
    let mut b = mount(1_000);
    for code in [KeyCode::Down, KeyCode::End] {
        b.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap();
    }
    b.pump().unwrap();
    b.render();
    answer_all(&mut b);
    assert_eq!(b.state().selected, [1, 999]);
}

#[test]
fn a_placeholder_lays_out_a_table_without_columns() {
    struct Plain;
    impl Component for Plain {
        type State = TablePages;
        type Message = ();
        type Properties = ();
        fn create_state(&self, _: &()) -> TablePages {
            TablePages::new()
        }
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            Table::new()
                .pages(&ctx.state)
                .placeholder(["Loading"])
                .into()
        }
    }
    let mut b = TestBackend::new(Plain);
    b.render();
    assert!(b.capture_frame().plain_text().contains("Loading"));
}
