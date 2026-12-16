use tui_lipan::prelude::*;

struct Counter;

impl Component for Counter {
    type Properties = ();
    type State = usize;
    type Message = ();

    fn create_state(&self, _: &()) -> usize {
        0
    }

    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state += 1;
        Update::render()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if key.code == KeyCode::Char('q') {
            ctx.quit();
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .padding(1)
            .gap(1)
            .child(Text::new(format!("Count {}   ·   q to quit", ctx.state)))
            .child(Button::new("Add one").on_click(ctx.link().callback(|_| ())))
            .into()
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new().mount(Counter).run()
}
