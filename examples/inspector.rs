//! An app to take apart with the DevTools inspector: three components side by side, a table clipped
//! by its view, a dialog over everything and a save that takes a while.
//!
//! Press Shift+F12 and click a widget. Then close the picker and use the app: each input is
//! followed to the frame it causes. Save shows the wait for its command.

use std::sync::Arc;
use std::time::Duration;

use tui_lipan::prelude::*;

const TEAMS: [&str; 4] = ["Design", "Engineering", "Research", "Support"];
const NAMES: [&str; 8] = [
    "Ada", "Brook", "Chen", "Dara", "Emeka", "Farah", "Goran", "Hana",
];

fn member(team: usize, row: usize) -> String {
    format!("{} {}", NAMES[(row * 3 + team) % NAMES.len()], row + 1)
}

/// The list of teams.
struct Teams;

#[derive(Clone, PartialEq)]
struct TeamsProps {
    selected: usize,
    on_select: Callback<usize>,
}

impl Component for Teams {
    type Message = ();
    type Properties = TeamsProps;
    type State = ();

    fn create_state(&self, _props: &TeamsProps) {}

    fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let on_select = ctx.props.on_select.clone();
        Frame::new()
            .title("Teams")
            .border(true)
            .width(Length::Px(18))
            .child(
                List::new()
                    .items(TEAMS.map(ListItem::new))
                    .selected(ctx.props.selected)
                    .on_select(Callback::new(move |event: ListEvent| {
                        on_select.emit(event.index)
                    }))
                    .key("teams"),
            )
            .into()
    }
}

/// The members of a team, in a table taller than its view.
struct Members;

#[derive(Clone, PartialEq)]
struct MembersProps {
    team: usize,
    selected: usize,
    on_select: Callback<usize>,
}

impl Component for Members {
    type Message = ();
    type Properties = MembersProps;
    type State = ();

    fn create_state(&self, _props: &MembersProps) {}

    fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let props = &ctx.props;
        let on_select = props.on_select.clone();
        let rows = (0..40).map(|row| {
            let name = member(props.team, row);
            let mail = format!("{}@example.com", name.to_lowercase().replace(' ', "."));
            TableRow::new([name, mail])
        });
        Frame::new()
            .title(TEAMS[props.team])
            .border(true)
            .child(
                ScrollView::new().child(
                    Table::new()
                        .rows(rows)
                        .selected(props.selected)
                        .on_select(Callback::new(move |event: TableEvent| {
                            on_select.emit(event.index)
                        }))
                        .height(Length::Px(40))
                        .key("members")
                        .automation_id("members"),
                ),
            )
            .into()
    }
}

/// The form for one member.
struct Profile;

#[derive(Clone, PartialEq)]
struct ProfileProps {
    name: Arc<str>,
    on_remove: Callback<()>,
}

struct ProfileState {
    name: Arc<str>,
    can_edit: bool,
    status: &'static str,
}

#[derive(Clone)]
enum ProfileMsg {
    Name(Arc<str>),
    CanEdit,
    Save,
    Saved,
}

impl Component for Profile {
    type Message = ProfileMsg;
    type Properties = ProfileProps;
    type State = ProfileState;

    fn create_state(&self, props: &ProfileProps) -> ProfileState {
        ProfileState {
            name: Arc::clone(&props.name),
            can_edit: true,
            status: "No changes",
        }
    }

    fn update(&mut self, msg: ProfileMsg, ctx: &mut Context<Self>) -> Update {
        match msg {
            ProfileMsg::Name(name) => {
                ctx.state.name = name;
                ctx.state.status = "Not saved";
            }
            ProfileMsg::CanEdit => {
                ctx.state.can_edit = !ctx.state.can_edit;
                ctx.state.status = "Not saved";
            }
            ProfileMsg::Save => {
                ctx.state.status = "Saving";
                return Update::full_with_command(ctx.link().command(|link| {
                    std::thread::sleep(Duration::from_millis(120));
                    link.send(ProfileMsg::Saved);
                }));
            }
            ProfileMsg::Saved => ctx.state.status = "Saved",
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let link = ctx.link();
        let on_remove = ctx.props.on_remove.clone();
        let actions = HStack::new()
            .gap(1)
            .height(Length::Auto)
            .child(
                Button::new("Save")
                    .on_click(link.callback(|_| ProfileMsg::Save))
                    .key("save")
                    .automation_id("save"),
            )
            .child(
                Button::new("Remove")
                    .on_click(Callback::new(move |_| on_remove.emit(())))
                    .key("remove")
                    .automation_id("remove"),
            );
        Frame::new()
            .title("Profile")
            .border(true)
            .padding(1)
            .width(Length::Px(32))
            .child(
                VStack::new()
                    .gap(1)
                    .child(
                        Input::new(Arc::clone(&ctx.state.name))
                            .on_change(
                                link.callback(|event: InputEvent| ProfileMsg::Name(event.value)),
                            )
                            .key("name"),
                    )
                    .child(
                        Checkbox::new(ctx.state.can_edit)
                            .label("Can edit")
                            .on_toggle(link.callback(|_| ProfileMsg::CanEdit))
                            .key("can-edit"),
                    )
                    .child(actions)
                    .child(Text::new(ctx.state.status)),
            )
            .into()
    }
}

struct Directory;

struct State {
    team: usize,
    member: usize,
    confirm: bool,
}

#[derive(Clone)]
enum Msg {
    Team(usize),
    Member(usize),
    Confirm(bool),
}

impl Component for Directory {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _props: &()) -> State {
        State {
            team: 1,
            member: 0,
            confirm: false,
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Team(team) => {
                ctx.state.team = team;
                ctx.state.member = 0;
            }
            Msg::Member(member) => ctx.state.member = member,
            Msg::Confirm(open) => ctx.state.confirm = open,
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let link = ctx.link();
        let State { team, member, .. } = ctx.state;
        let name = self::member(team, member);
        let teams = TeamsProps {
            selected: team,
            on_select: link.callback(Msg::Team),
        };
        let members = MembersProps {
            team,
            selected: member,
            on_select: link.callback(Msg::Member),
        };
        let profile = ProfileProps {
            name: name.as_str().into(),
            on_remove: link.callback(|_| Msg::Confirm(true)),
        };
        let page = HStack::new()
            .child(child(|| Teams, teams))
            .child(child(|| Members, members))
            // A key per member gives each its own form.
            .child(child(|| Profile, profile).key(format!("profile-{team}-{member}")));
        let mut root = ZStack::new().child(page);
        if ctx.state.confirm {
            root = root.child(
                Modal::new()
                    .title(format!("Remove {name}?"))
                    .width(Length::Px(34))
                    .height(Length::Px(7))
                    .on_close(link.callback(|_| Msg::Confirm(false)))
                    .child(
                        VStack::new()
                            .gap(1)
                            .child(Text::new("They lose access to the team."))
                            .child(
                                Button::new("Keep")
                                    .on_click(link.callback(|_| Msg::Confirm(false)))
                                    .key("keep")
                                    .automation_id("keep"),
                            ),
                    )
                    .key("confirm"),
            );
        }
        root.into()
    }
}

fn main() -> Result<()> {
    App::new().title("Inspector").mount(Directory).run()
}
