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

struct Counter;

impl Component for Counter {
    type Message = ();
    type Properties = ();
    type State = u8;

    fn create_state(&self, _: &()) -> u8 {
        0
    }

    fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        ctx.state += 1;
        KeyUpdate::handled(Update::full())
    }

    fn on_close_requested(&mut self, ctx: &mut Context<Self>) -> Update {
        ctx.quit();
        Update::none()
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        Text::new(ctx.state.to_string()).into()
    }
}

fn next(app: &mut HostedApp<Counter>, value: &str, full: bool) -> u64 {
    assert_eq!(app.advance().unwrap(), Wait::Now);
    let frame = app.frame().unwrap().unwrap();
    let surface = &frame.surfaces[0];
    assert_eq!(surface.cells.cell(0, 0).unwrap().symbol(), value);
    assert_eq!(matches!(surface.damage, crate::host::Damage::Full), full);
    frame.generation
}

#[test]
fn presentation_acknowledgements_and_recovery_follow_the_active_generation() {
    let mut app = host(App::new(), Counter);
    let first = next(&mut app, "0", true);
    app.presented(first, PresentOutcome::Presented);
    assert_eq!(app.advance().unwrap(), Wait::Idle);

    app.presented(first, PresentOutcome::Lost);
    assert_eq!(app.advance().unwrap(), Wait::Idle);

    app.dispatch(super::tests::key('a'));
    let second = next(&mut app, "1", false);
    app.presented(second, PresentOutcome::NotPresented);
    assert_eq!(app.advance().unwrap(), Wait::Idle);

    app.dispatch(super::tests::key('b'));
    let third = next(&mut app, "2", false);
    assert!(first < second && second < third);
    app.presented(second, PresentOutcome::Lost);
    assert_eq!(app.advance().unwrap(), Wait::Idle);

    app.presented(third, PresentOutcome::Lost);
    let recovered = next(&mut app, "2", true);
    assert!(recovered > third);
    app.presented(recovered, PresentOutcome::Presented);
    assert_eq!(app.advance().unwrap(), Wait::Idle);

    app.dispatch(HostEvent::CloseRequested);
    assert_eq!(app.advance().unwrap(), Wait::Exit);
}

#[test]
fn a_stale_presented_ack_does_not_pace_unanswered_input() {
    let mut app = host(App::new(), Counter);
    let first = next(&mut app, "0", true);
    app.presented(first, PresentOutcome::Presented);
    app.dispatch(super::tests::key('a'));
    let _second = next(&mut app, "1", false);

    app.advance_clock(Duration::from_millis(30));
    app.presented(first, PresentOutcome::Presented);
    assert!(!app.turn.pacer.hold(
        super::super::frame_pacer::HeldFrame {
            level: super::super::DirtyLevel::PaintOnly,
            devtools_only: false,
            continuous: true,
        },
        true,
        app.runner.clock_now(),
    ));
}
