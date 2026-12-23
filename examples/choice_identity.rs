//! Run with `cargo run --example choice_identity`.
//! The two stops called Central have distinct IDs, even when the order changes.
use std::collections::BTreeSet;
use std::sync::Arc;
use tui_lipan::prelude::*;
use tui_lipan::{Choice, ChoiceEvent, TreeEvent};

const STOPS: [(&str, &str, &str); 4] = [
    ("pl", "Central", "Łódź"),
    ("fr", "Café", "Paris"),
    ("ch", "Central", "Zürich"),
    ("uk", "Museum", "Closed"),
];

struct Trip;

struct State {
    stop: Option<ItemId>,
    checks: BTreeSet<ItemId>,
    cursor: Option<ItemId>,
    suggestion: Option<ItemId>,
    query: Arc<str>,
    expanded: bool,
    open: bool,
    reverse: bool,
}

enum Msg {
    Reverse,
    Pick(Option<ItemId>),
    Expand(bool),
    Open(bool),
    Query(Arc<str>),
    Suggest(ChoiceEvent),
    Move(ChoiceEvent),
    Check(MultiSelectChangeEvent),
}

impl Component for Trip {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State {
            stop: Some("ch".into()),
            checks: ["pl".into(), "uk".into()].into(),
            cursor: Some("fr".into()),
            suggestion: None,
            query: "".into(),
            expanded: false,
            open: false,
            reverse: false,
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        match msg {
            Msg::Reverse => state.reverse = !state.reverse,
            Msg::Pick(id) => {
                state.stop = id;
                state.suggestion = None;
                state.query = "".into();
            }
            Msg::Expand(open) => state.expanded = open,
            Msg::Open(open) => state.open = open,
            Msg::Query(query) => {
                state.query = query;
                state.suggestion = None;
            }
            Msg::Suggest(event) => state.suggestion = event.id,
            Msg::Move(event) => state.cursor = event.id,
            Msg::Check(event) => state.checks = event.selected_ids,
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let mut stops = STOPS;
        if state.reverse {
            stops.reverse();
        }
        let choices = || {
            stops.map(|(id, name, city)| {
                Choice::new(id, name).description(city).disabled(id == "uk")
            })
        };
        let pick = state.stop.clone();
        let link = ctx.link();
        let current = pick.as_ref().map(ToString::to_string).unwrap_or_default();
        let route = Tree::forest(stops.map(|(id, name, city)| {
            TreeNode::new(format!("{name} · {city}"))
                .id(id)
                .disabled(id == "uk")
        }))
        .selected_id(pick.clone())
        .selection_symbol(Some("> "))
        .focus_key("route")
        .on_select(link.callback(|e: TreeEvent| Msg::Pick(e.id)));
        VStack::new()
            .gap(u16::from(ctx.viewport().h >= 30))
            .child(Text::new(format!("Trip planner   /   stop ID {current}")))
            .child(
                HStack::new()
                    .gap(2)
                    .height(Length::Auto)
                    .child(
                        Button::new("Reverse order")
                            .on_click(link.callback(|_| Msg::Reverse))
                            .automation_id("reverse"),
                    )
                    .child(
                        Select::new()
                            .button_variant(ButtonVariant::Bracket)
                            .choices(choices())
                            .selected_id(pick.clone())
                            .placeholder("Choose a stop")
                            .expanded(state.expanded)
                            .list_width(Length::Px(24))
                            .on_toggle(link.callback(Msg::Expand))
                            .on_select(link.callback(|e: SelectEvent| Msg::Pick(e.id))),
                    ),
            )
            .child(
                ComboBox::new()
                    .choices(choices())
                    .selected_id(pick.clone())
                    .query(state.query.clone())
                    .placeholder("Find a stop · try cafe")
                    .open(state.open)
                    .highlighted_id(state.suggestion.clone())
                    .on_query_change(link.callback(Msg::Query))
                    .on_open_change(link.callback(Msg::Open))
                    .on_highlight_id(link.callback(Msg::Suggest))
                    .on_commit(link.callback(|e: ComboBoxCommitEvent| Msg::Pick(e.id)))
                    .automation_id("search"),
            )
            .child(
                Radio::choices(choices())
                    .selected_id(pick)
                    .focus_key("destination")
                    .on_select(link.callback(|e: RadioEvent| Msg::Pick(e.id))),
            )
            .child(
                Frame::new()
                    .title("Route")
                    .height(Length::Px(6))
                    .child(route),
            )
            .child(
                Frame::new()
                    .title("Saved stops · Space to toggle")
                    .height(Length::Px(6))
                    .child(
                        MultiSelect::new()
                            .choices(choices())
                            .selected_ids(state.checks.iter().cloned())
                            .selection_symbol(Some("[>] "))
                            .highlighted_id(state.cursor.clone())
                            .on_highlight_id(link.callback(Msg::Move))
                            .on_change(link.callback(Msg::Check)),
                    ),
            )
            .child(Text::new("Tab · arrows · Space · Esc to exit"))
            .into()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.is(KeyCode::Esc) {
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }
}

fn main() -> Result<()> {
    App::new().title("Trip planner").mount(Trip).run()
}
