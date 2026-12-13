//! A focus request from a key handler moves focus after the frame's views ran. Views that ask
//! where focus is must see the new answer in the same frame, without costing ordinary input a
//! second layout.

use std::cell::Cell;
use std::rc::Rc;

use tui_lipan::TestBackend;
use tui_lipan::prelude::*;

struct Panels {
    views: Rc<Cell<u32>>,
}

impl Component for Panels {
    type Message = ();
    type Properties = ();
    type State = u32;

    fn create_state(&self, _: &()) -> u32 {
        0
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        match key.code {
            KeyCode::Char('/') => ctx.request_focus("search"),
            KeyCode::Char('+') => ctx.state += 1,
            _ => return KeyUpdate::unhandled(Update::none()),
        }
        KeyUpdate::handled(Update::full())
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        self.views.set(self.views.get() + 1);
        let panel = |key: &'static str, label: &'static str| {
            let marker = if ctx.has_focus_within_key(key) {
                "*"
            } else {
                " "
            };
            HStack::new()
                .child(Text::new(format!("{marker}{label} {}", ctx.state)))
                .child(Button::new("open").key(format!("{key}-open")))
                .key(key)
        };
        VStack::new()
            .child(panel("files", "files"))
            .child(Button::new("search").key("search"))
            .into()
    }
}

#[test]
fn programmatic_focus_restyles_the_same_frame() {
    let views = Rc::new(Cell::new(0));
    let mut backend = TestBackend::new(Panels {
        views: views.clone(),
    });
    assert!(backend.focus_key(&"files-open".into()));
    backend.render();
    assert!(text(&backend).contains("*files"), "{}", text(&backend));

    let start = views.get();
    backend
        .send_key(KeyEvent::new(KeyCode::Char('+'), KeyMods::NONE))
        .unwrap();
    assert_eq!(views.get(), start + 1, "ordinary input lays out once");
    assert!(text(&backend).contains("*files 1"), "{}", text(&backend));

    backend
        .send_key(KeyEvent::new(KeyCode::Char('/'), KeyMods::NONE))
        .unwrap();
    assert!(backend.has_focus_within_key("search"));
    assert!(text(&backend).contains(" files"), "{}", text(&backend));
}

fn text(backend: &TestBackend<Panels>) -> String {
    backend.capture_frame().plain_text()
}
