use tui_lipan::prelude::*;

struct Probe;

impl Component for Probe {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn view(&self, _: &Context<Self>) -> Element {
        #[cfg(feature = "editor")]
        {
            TextArea::new("Hello").into()
        }
        #[cfg(all(feature = "flowchart", not(feature = "editor")))]
        {
            Flowchart::new(FlowDirection::TopDown)
                .node("A", "Hello", NodeShape::Rect)
                .into()
        }
        #[cfg(all(
            feature = "collections",
            not(any(feature = "flowchart", feature = "editor"))
        ))]
        {
            VStack::new()
                .child(List::new().items([ListItem::new("Hello")]))
                .child(Table::new().rows([TableRow::new(["Hello"])]))
                .into()
        }
        #[cfg(not(any(feature = "flowchart", feature = "editor", feature = "collections")))]
        Text::new("Hello").into()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new().mount(Probe).run()
}
