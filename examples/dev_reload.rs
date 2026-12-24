//! Run `lipan dev --example dev_reload`. Type a draft, Tab to the button, then
//! edit the label below and save this source file. Use only non-sensitive text.
use tui_lipan::prelude::*;

struct Draft;

enum Msg {
    Edit(InputEvent),
    Clear,
}

impl Component for Draft {
    type Properties = ();
    type State = TextInput;
    type Message = Msg;

    fn create_state(&self, _: &()) -> TextInput {
        TextInput::default()
    }

    fn save_reload_state(&self, ctx: &Context<Self>) -> Option<Vec<u8>> {
        let draft = &ctx.state;
        serde_json::to_vec(&(draft.text(), draft.cursor(), draft.anchor())).ok()
    }

    fn restore_reload_state(&mut self, ctx: &mut Context<Self>, bytes: &[u8]) -> bool {
        let Ok((text, cursor, anchor)) =
            serde_json::from_slice::<(String, usize, Option<usize>)>(bytes)
        else {
            return false;
        };
        ctx.state = TextInput::new(text);
        ctx.state.set_cursor(cursor);
        ctx.state.set_anchor(anchor);
        true
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Edit(event) => event.apply_to(&mut ctx.state),
            Msg::Clear => {
                ctx.state.clear();
                ctx.request_focus("draft");
            }
        }
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Esc {
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .padding(1)
            .gap(1)
            .child(Text::new("Draft").style(Style::new().bold()))
            .child(
                Input::bound(&ctx.state)
                    .placeholder("Type here, then edit the source")
                    .on_change(ctx.link().callback(Msg::Edit))
                    .automation_id("draft")
                    .key("draft"),
            )
            .child(
                Button::new("Clear draft")
                    .on_click(ctx.link().callback(|_| Msg::Clear))
                    .automation_id("clear")
                    .key("clear"),
            )
            .child(Text::new("Tab to move   Esc to quit"))
            .into()
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new().mount(Draft).run()
}
