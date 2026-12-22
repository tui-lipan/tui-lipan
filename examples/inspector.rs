//! Something to inspect: a table clipped by its view, a modal over it and a slow command.
//!
//! Press Shift+F12, then click a widget. Save to see where the time of an input goes.

use std::time::Duration;

use tui_lipan::prelude::*;

struct Users;

struct State {
    selected: usize,
    status: &'static str,
    confirm: bool,
}

#[derive(Clone)]
enum Msg {
    Select(usize),
    Save,
    Saved,
    Confirm(bool),
}

impl Component for Users {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _props: &()) -> State {
        State {
            selected: 0,
            status: "Not saved",
            confirm: false,
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Select(row) => ctx.state.selected = row,
            Msg::Save => {
                ctx.state.status = "Saving";
                return Update::full_with_command(ctx.link().command(|link| {
                    std::thread::sleep(Duration::from_millis(120));
                    link.send(Msg::Saved);
                }));
            }
            Msg::Saved => ctx.state.status = "Saved",
            Msg::Confirm(open) => ctx.state.confirm = open,
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let link = ctx.link();
        let table = Table::new()
            .rows((1..=40).map(|user| {
                TableRow::new([format!("User {user}"), format!("user{user}@example.com")])
            }))
            .selected(ctx.state.selected)
            .on_select(link.callback(|event: TableEvent| Msg::Select(event.index)))
            .height(Length::Px(40))
            .key("users");
        let actions = HStack::new()
            .gap(1)
            .height(Length::Auto)
            .child(
                Button::new("Save")
                    .on_click(link.callback(|_| Msg::Save))
                    .key("save"),
            )
            .child(
                Button::new("Delete")
                    .on_click(link.callback(|_| Msg::Confirm(true)))
                    .key("delete"),
            )
            .child(Text::new(ctx.state.status));
        let page = VStack::new().child(actions).child(
            Frame::new()
                .title("Users")
                .border(true)
                .child(ScrollView::new().child(table)),
        );
        let mut root = ZStack::new().child(page);
        if ctx.state.confirm {
            root = root.child(
                Modal::new()
                    .title("Delete the user?")
                    .width(Length::Px(32))
                    .height(Length::Px(6))
                    .on_close(link.callback(|_| Msg::Confirm(false)))
                    .child(
                        Button::new("Keep")
                            .on_click(link.callback(|_| Msg::Confirm(false)))
                            .key("keep"),
                    )
                    .key("confirm"),
            );
        }
        root.into()
    }
}

fn main() -> Result<()> {
    App::new().title("Inspector").mount(Users).run()
}
