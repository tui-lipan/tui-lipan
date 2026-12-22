//! A million rows from a slow source. Run with `cargo run --example table_pages`.
use std::time::Duration;
use tui_lipan::prelude::*;
use tui_lipan::{TablePageRequest, TablePages};

const TOTAL: usize = 1_000_000;

struct Orders;
struct State {
    pages: TablePages,
    descending: bool,
    selected: Option<ItemId>,
}
#[derive(Clone, Debug)]
enum Msg {
    Load(TablePageRequest),
    Loaded(TablePageRequest, Vec<u64>),
    Select(TableRowEvent),
    Sort,
}

/// Stands in for a query such as `ORDER BY id LIMIT … OFFSET …`.
fn fetch(rows: std::ops::Range<usize>, descending: bool) -> Vec<u64> {
    std::thread::sleep(Duration::from_millis(250));
    rows.map(|index| index_of(index as u64, descending) as u64)
        .collect()
}

/// Reversing the order is its own inverse, so this maps an ID to its row and back.
fn index_of(id: u64, descending: bool) -> usize {
    if descending {
        TOTAL - 1 - id as usize
    } else {
        id as usize
    }
}

impl Component for Orders {
    type State = State;
    type Message = Msg;
    type Properties = ();

    fn create_state(&self, _: &()) -> State {
        State {
            pages: TablePages::new(),
            descending: false,
            selected: Some(0u64.into()),
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.request_focus("orders");
        Update::none()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        match msg {
            Msg::Load(request) => {
                let descending = state.descending;
                return Update::command_only(ctx.link().command(move |link| {
                    let rows = fetch(request.rows(), descending);
                    link.send(Msg::Loaded(request, rows));
                }));
            }
            Msg::Loaded(request, ids) => {
                let rows = ids
                    .into_iter()
                    .map(|id| TableRow::new([id.to_string(), format!("Order {id}")]).id(id));
                state.pages.insert(&request, TOTAL, rows);
            }
            Msg::Select(event) => state.selected = event.id,
            Msg::Sort => {
                state.descending = !state.descending;
                state.pages.reset(TOTAL);
                if let Some(ItemId::Number(id)) = state.selected {
                    state.pages.locate(id, index_of(id, state.descending));
                }
            }
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let direction = if state.descending {
            TableSortDirection::Descending
        } else {
            TableSortDirection::Ascending
        };
        let table = Table::new()
            .columns([
                TableColumn::new("id", "ID")
                    .width(ColumnWidth::Fixed(10))
                    .sortable(true),
                TableColumn::new("order", "Order"),
            ])
            .pages(&state.pages)
            .placeholder(["…"])
            .on_load(ctx.link().callback(Msg::Load))
            .selected_id(state.selected.clone())
            .on_select_id(ctx.link().callback(Msg::Select))
            .sort(TableSort::new("id", direction))
            .on_header_activate(ctx.link().callback(|_: TableHeaderEvent| Msg::Sort))
            .scrollbar(true)
            .key("orders");
        VStack::new()
            .child(table)
            .child(Text::new(format!(
                "{} pages in memory   Arrows, End and the scrollbar move   Click ID to sort",
                state.pages.loaded_pages()
            )))
            .into()
    }
}

fn main() -> Result<()> {
    App::new().title("Orders").mount(Orders).run()
}
