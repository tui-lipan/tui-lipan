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
        #[cfg(all(
            feature = "charts",
            not(any(feature = "flowchart", feature = "editor", feature = "collections"))
        ))]
        {
            VStack::new()
                .child(Chart::new().add_series(ChartSeries::new("Hello", [1.0, 2.0])))
                .child(Sparkline::new([1, 2]))
                .child(Heatmap::new([[1.0, 2.0]]))
                .into()
        }
        #[cfg(all(
            feature = "tabs",
            not(any(
                feature = "flowchart",
                feature = "editor",
                feature = "collections",
                feature = "charts"
            ))
        ))]
        {
            DraggableTabBar::new()
                .tabs([DraggableTab::new("Hello").closeable(true)])
                .into()
        }
        #[cfg(not(any(
            feature = "flowchart",
            feature = "editor",
            feature = "collections",
            feature = "charts",
            feature = "tabs"
        )))]
        Text::new("Hello").into()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }
}

fn main() -> tui_lipan::Result<()> {
    App::new().mount(Probe).run()
}
