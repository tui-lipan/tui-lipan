use tui_lipan::prelude::*;

struct Probe;

impl Component for Probe {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn view(&self, _: &Context<Self>) -> Element {
        #[cfg(feature = "flowchart")]
        {
            Flowchart::new(FlowDirection::TopDown)
                .node("A", "Hello", NodeShape::Rect)
                .into()
        }
        #[cfg(not(feature = "flowchart"))]
        Text::new("Hello").into()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new().mount(Probe).run()
}
