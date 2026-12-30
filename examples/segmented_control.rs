//! Run with `cargo run --example segmented_control`.
//! Pass `-- dark`, `-- light` or `-- ansi` to compare themes.
use tui_lipan::prelude::*;

struct Permissions;

#[derive(Default)]
struct State {
    current: usize,
    preview: usize,
}

enum Msg {
    Preview(usize),
    Apply(usize),
}

impl Component for Permissions {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State::default()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Preview(index) => ctx.state.preview = index,
            Msg::Apply(index) => {
                ctx.state.current = index;
                ctx.state.preview = index;
            }
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let details = [
            "Ask before changes",
            "Edit project files",
            "Allow all commands",
        ];
        VStack::new()
            .gap(1)
            .child(Text::new("Permissions").style(Style::new().bold()))
            .child(
                SegmentedControl::new(["Ask", "Edits", "Full access"])
                    .selected(ctx.state.current)
                    .activation(SegmentedActivation::Manual)
                    .on_highlight(
                        ctx.link()
                            .callback(|e: SegmentedEvent| Msg::Preview(e.index)),
                    )
                    .on_select(ctx.link().callback(|e: SegmentedEvent| Msg::Apply(e.index))),
            )
            .child(Text::new(details[ctx.state.preview]))
            .child(Text::new("← → Preview · Enter Apply · Esc Quit"))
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
    let theme = match std::env::args().nth(1).as_deref() {
        Some("dark") => Theme::one_dark(),
        Some("light") => Theme::solarized_light(),
        Some("ansi") => Theme::ansi(),
        _ => Theme::default(),
    };
    App::new()
        .theme(theme)
        .background(ScreenBackground::Theme)
        .focus_policy(FocusPolicy::Auto)
        .mount(Permissions)
        .run()
}
