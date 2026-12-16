//! Try at 22 columns. Tab from the breadcrumb to the page field and command.
use tui_lipan::SearchMatchMode;
use tui_lipan::prelude::*;

const PATH: [&str; 5] = ["Home", "Projects", "Archives", "Research", "Notes"];

struct Browser;

struct State {
    depth: usize,
    pages: PaginationState,
    palette: bool,
    marked: bool,
}

enum Msg {
    Visit(usize),
    Navigate(PaginationAction),
    Jump(usize),
    Palette(bool),
    Mark,
}

impl Component for Browser {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State {
            depth: PATH.len(),
            pages: PaginationState::new(2400, 10),
            palette: false,
            marked: false,
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.register_command(
            CommandEntry::builder("notes.mark")
                .label("Bookmark")
                .description("Toggle this page")
                .shortcut("ctrl-b".parse().unwrap())
                .handler(ctx.link().callback(|_| Msg::Mark))
                .build(),
        );
        Update::none()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        let state = &mut ctx.state;
        match msg {
            Msg::Visit(index) => {
                state.depth = index + 1;
                state.pages.first_page();
                state.marked = false;
            }
            Msg::Palette(open) => state.palette = open,
            Msg::Mark => state.marked = !state.marked,
            Msg::Jump(page) => {
                state.pages.set_page(page);
                state.marked = false;
            }
            Msg::Navigate(action) => {
                match action {
                    PaginationAction::First => state.pages.first_page(),
                    PaginationAction::Prev => state.pages.prev_page(),
                    PaginationAction::Next => state.pages.next_page(),
                    PaginationAction::Last => state.pages.last_page(),
                }
                state.marked = false;
            }
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let state = &ctx.state;
        let (start, end) = state.pages.range();
        let mut screen = VStack::new()
            .gap(1)
            .child(
                Breadcrumb::new()
                    .segments(PATH[..state.depth].iter().copied())
                    .overflow_menu(ctx.viewport().w)
                    .active_style(Style::new().bold())
                    .on_select(ctx.link().callback(Msg::Visit)),
            )
            .child(Text::new(format!("Items {}–{end}", start + 1)))
            .child(
                PaginationBar::new(state.pages)
                    .compact(true)
                    .on_action(ctx.link().callback(Msg::Navigate))
                    .on_jump(ctx.link().callback(Msg::Jump)),
            )
            .child(Button::command(&ctx.command_registry(), "notes.mark"))
            .child(Button::new("Commands").on_click(ctx.link().callback(|_| Msg::Palette(true))))
            .child(
                Button::new("Back to notes")
                    .on_click(ctx.link().callback(|_| Msg::Visit(PATH.len() - 1))),
            )
            .child(Spacer::new())
            .child(
                StatusBar::new()
                    .left_priority(10, Text::new("Notes browser"))
                    .center_priority(1, Text::new("Tab to move"))
                    .right_priority(
                        100,
                        Text::new(if state.marked { "Bookmarked" } else { "Ready" }),
                    ),
            );
        if state.palette {
            screen = screen.child(
                CommandPalette::new()
                    .title("Commands")
                    .match_mode(SearchMatchMode::Hybrid)
                    .input_prefix("> ")
                    .placeholder("Find command")
                    .input_padding(0)
                    .on_close(ctx.link().callback(|_| Msg::Palette(false))),
            );
        }
        screen.into()
    }
}

fn main() -> Result<()> {
    App::new().title("Compact navigation").mount(Browser).run()
}
