//! Run with the mcp feature and TUI_LIPAN_CONTROL set to a private socket.
//! See docs/automation.md for the companion stdio server.

#[cfg(not(unix))]
fn main() {
    eprintln!("The MCP example requires Unix sockets.");
}

#[cfg(unix)]
fn main() -> tui_lipan::Result<()> {
    demo::run()
}

#[cfg(unix)]
mod demo {
    use std::{cell::Cell, rc::Rc};

    use tui_lipan::{McpDecision, McpPolicy, SemanticAction, prelude::*};

    struct Counter {
        reset_grant: Rc<Cell<bool>>,
    }

    #[derive(Default)]
    struct State {
        draft: TextInput,
        count: usize,
        source: &'static str,
    }

    enum Msg {
        Edit(InputEvent),
        Add,
        Reset,
        Permit,
    }

    impl Component for Counter {
        type Properties = ();
        type State = State;
        type Message = Msg;

        fn create_state(&self, _: &()) -> State {
            State {
                source: "None",
                ..State::default()
            }
        }

        fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
            let agent = ctx.is_agent_action();
            ctx.state.source = if agent { "Agent" } else { "Local" };
            self.reset_grant.set(false);
            match msg {
                Msg::Edit(event) => ctx.state.draft.apply(&event),
                Msg::Add => ctx.state.count += 1,
                Msg::Reset => ctx.state.count = 0,
                Msg::Permit if !agent => self.reset_grant.set(true),
                Msg::Permit => {}
            }
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let status = format!(
                "Count {}   Last change {}",
                ctx.state.count, ctx.state.source
            );
            let approval = if self.reset_grant.get() {
                "One agent reset approved"
            } else {
                "Agent reset needs local approval"
            };
            VStack::new()
                .child(Text::new(
                    "Live MCP counter   •   Tab / Enter   •   Ctrl+Q quits",
                ))
                .child(Text::new(status).automation_id("status"))
                .child(
                    Input::bound(&ctx.state.draft)
                        .placeholder("Note")
                        .on_change(ctx.link().callback(Msg::Edit))
                        .automation_id("note"),
                )
                .child(
                    Button::new("Add one")
                        .on_click(ctx.link().callback(|_| Msg::Add))
                        .automation_id("add"),
                )
                .child(
                    Button::new("Reset")
                        .on_click(ctx.link().callback(|_| Msg::Reset))
                        .automation_id("reset"),
                )
                .child(Text::new(approval))
                .child(
                    Button::new("Approve one reset")
                        .on_click(ctx.link().callback(|_| Msg::Permit))
                        .automation_id("local-only"),
                )
                .child(
                    Input::new("demo-only")
                        .mask(Some('•'))
                        .read_only(true)
                        .automation_id("masked"),
                )
                .into()
        }
    }

    pub(super) fn run() -> Result<()> {
        let reset_grant = Rc::new(Cell::new(false));
        let grant = reset_grant.clone();
        let policy = McpPolicy::new()
            .expose("status")
            .expose("masked")
            .allow("note", SemanticAction::Focus)
            .allow("note", SemanticAction::SetValue)
            .allow("add", SemanticAction::Click)
            .allow("reset", SemanticAction::Click)
            .approve_with(move |request| match request.id.as_ref() {
                "reset" if !grant.replace(false) => McpDecision::RequireApproval,
                "note" if request.text.is_some_and(|text| text.chars().count() > 80) => {
                    McpDecision::Deny
                }
                _ => McpDecision::Allow,
            });
        App::new().mcp(policy).mount(Counter { reset_grant }).run()
    }
}
