use tui_lipan::TestBackend;
use tui_lipan::core::event::{MouseButton, MouseEvent, MouseKind};
use tui_lipan::prelude::*;

/// A percentage slider that drags in fives but steps by one from the keyboard.
struct Percent;

impl Component for Percent {
    type State = f64;
    type Message = f64;
    type Properties = ();

    fn create_state(&self, _props: &Self::Properties) -> Self::State {
        30.0
    }

    fn update(&mut self, value: Self::Message, ctx: &mut Context<Self>) -> Update {
        ctx.state = value;
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Slider::new(ctx.state)
            .step(5.0)
            .key_step(1.0)
            .show_value(false)
            .on_change(ctx.link().callback(|value| value))
            .key("percent")
    }
}

#[test]
fn slider_arrow_keys_use_key_step_while_drags_snap_to_step() {
    let mut backend = TestBackend::new(Percent);
    backend.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 41,
        h: 1,
    });
    backend.render();
    assert!(backend.focus_key(&Key::from("percent")));

    backend
        .send_key(KeyEvent::new(KeyCode::Right, KeyMods::NONE))
        .unwrap();
    assert_eq!(*backend.state(), 31.0, "Right moves by the key step");
    backend
        .send_key(KeyEvent::new(KeyCode::Left, KeyMods::NONE))
        .unwrap();
    backend
        .send_key(KeyEvent::new(KeyCode::Left, KeyMods::NONE))
        .unwrap();
    assert_eq!(*backend.state(), 29.0, "Left moves by the key step");

    // Each cell of the 41-cell track is 2.5 points, so cell 27 is 67.5 before snapping.
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Drag(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                x: 27,
                y: 0,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }
    let dragged = *backend.state();
    assert_eq!(
        dragged % 5.0,
        0.0,
        "a drag snaps to the step, got {dragged}"
    );
}
