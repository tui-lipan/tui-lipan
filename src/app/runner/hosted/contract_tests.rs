use super::*;
use crate::automation::ClockMode;
use crate::backend::ratatui_backend::terminal_handoff::require_terminal;
use crate::host::PixelSize;
use crate::prelude::*;

struct Lifecycle;

impl Component for Lifecycle {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {
        assert_no_terminal();
    }

    fn init(&mut self, _: &mut Context<Self>) -> Update {
        assert_no_terminal();
        Update::none()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn unmount(&mut self, _: &mut Context<Self>) {
        assert_no_terminal();
    }

    fn view(&self, _: &Context<Self>) -> Element {
        assert_no_terminal();
        Text::new("hosted").into()
    }
}

fn assert_no_terminal() {
    assert_eq!(
        require_terminal().unwrap_err().kind(),
        std::io::ErrorKind::Unsupported
    );
}

fn host<C: Component<Properties = ()>>(app: App, component: C) -> HostedApp<C> {
    let mut profile = HostProfile::new(
        20,
        4,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.clock = ClockMode::Controlled;
    HostedApp::new(app, component, (), profile, ()).unwrap()
}

#[test]
fn terminal_handoff_is_blocked_during_mount_and_until_the_last_window_drops() {
    assert!(require_terminal().is_ok());
    let first = host(App::new(), Lifecycle);
    let mut second = host(App::new(), Lifecycle);
    drop(first);
    assert_no_terminal();
    assert_eq!(second.advance().unwrap(), Wait::Now);
    assert!(second.frame().unwrap().is_some());
    drop(second);
    assert!(require_terminal().is_ok());
}
