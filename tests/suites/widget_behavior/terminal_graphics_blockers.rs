use std::{cell::RefCell, rc::Rc};
use tui_lipan::ui_snapshot::UiWidgetKind;
use tui_lipan::{TestBackend, prelude::*};

/// A terminal with `over` layered above it.
struct Covered {
    screen: Rc<RefCell<TerminalScreen>>,
    over: fn() -> Element,
}

impl Component for Covered {
    type Properties = ();
    type State = ();
    type Message = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        ZStack::new()
            .child(Element::from(Terminal::new().screen(self.screen.clone())).key("pane"))
            .child((self.over)())
            .into()
    }
}

fn blockers(over: fn() -> Element) -> Vec<tui_lipan::TerminalGraphicsBlocker> {
    let screen = Rc::new(RefCell::new(TerminalScreen::new(10, 40, 0)));
    let mut backend = TestBackend::new(Covered { screen, over });
    backend.render();
    backend.terminal_graphics_blockers()
}

#[test]
fn terminal_graphics_blockers_name_the_layer_over_a_terminal() {
    let found = blockers(|| Element::from(Text::new("COVER")).key("cover"));
    assert!(
        !found.is_empty(),
        "text above a terminal may cover its images"
    );
    assert!(found.iter().all(|blocker| {
        blocker.terminal.as_deref() == Some("pane")
            && blocker.widget == UiWidgetKind::Text
            && blocker.key.as_deref() == Some("cover")
    }));

    assert_eq!(
        blockers(|| Spacer::new().into()),
        Vec::new(),
        "a Spacer paints nothing"
    );
}
