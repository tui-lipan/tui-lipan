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
    take_frame(app, value, full)
}

fn take_frame(app: &mut HostedApp<Counter>, value: &str, full: bool) -> u64 {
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
    let retry = take_frame(&mut app, "1", false);
    assert!(retry > second);
    app.presented(retry, PresentOutcome::NotPresented);

    app.dispatch(super::tests::key('b'));
    let third = next(&mut app, "2", false);
    assert!(first < second && retry < third);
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

#[cfg(feature = "devtools")]
#[test]
fn devtools_logs_follow_the_hosted_runtime() {
    struct Logs(&'static str, Option<std::sync::mpsc::Sender<()>>);

    impl Component for Logs {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {
            crate::debug_log!("{} create_state", self.0);
        }

        fn init(&mut self, _: &mut Context<Self>) -> Update {
            crate::debug_log!("{} init", self.0);
            Update::none()
        }

        fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
            crate::debug_log!("{} key", self.0);
            let name = self.0;
            let done = self.1.take().unwrap();
            KeyUpdate::handled(Update::command_only(ctx.link().command(move |_| {
                crate::debug_log!("{name} command");
                done.send(()).unwrap();
            })))
        }

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn unmount(&mut self, _: &mut Context<Self>) {
            crate::debug_log!("{} unmount", self.0);
        }

        fn view(&self, _: &Context<Self>) -> Element {
            Text::new(self.0).into()
        }
    }

    fn app_logs(app: &HostedApp<Logs>) -> Vec<String> {
        app.runner
            .devtools_log_queue
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| entry.source == crate::debug::LogSource::App)
            .map(|entry| entry.message.clone())
            .collect()
    }

    let (done, finished) = std::sync::mpsc::channel();
    let mut first = host(App::new(), Logs("first", Some(done)));
    let second = host(App::new(), Logs("second", None));
    assert_eq!(app_logs(&first), ["first create_state", "first init"]);
    assert_eq!(app_logs(&second), ["second create_state", "second init"]);

    let disabled = App::new().devtools_config(crate::DevToolsConfig {
        logs: false,
        ..crate::DevToolsConfig::default()
    });
    let disabled = host(disabled, Logs("disabled", None));
    assert!(app_logs(&disabled).is_empty());
    let second_queue = second.runner.devtools_log_queue.clone();
    drop(second);
    assert!(
        second_queue
            .lock()
            .unwrap()
            .iter()
            .any(|entry| entry.message == "second unmount")
    );
    first.dispatch(super::tests::key('k'));
    first.advance().unwrap();

    finished.recv_timeout(Duration::from_secs(5)).unwrap();
    // Key dispatch occurs after ingestion in this pass.
    assert_eq!(app_logs(&first), ["first key", "first command"]);
}

#[cfg(feature = "devtools")]
#[test]
fn one_windows_frame_diagnostics_do_not_collect_another_windows_work() {
    use crate::core::nested::frame_diagnostics_enabled;

    let mut first = host(App::new(), Counter);
    let mut second = host(App::new(), Counter);
    first.runner.devtools_state.borrow_mut().visible = true;

    let first_frame = next(&mut first, "0", true);
    assert!(!frame_diagnostics_enabled());
    let second_frame = next(&mut second, "0", true);
    assert!(!frame_diagnostics_enabled());
    first.presented(first_frame, PresentOutcome::Presented);
    second.presented(second_frame, PresentOutcome::Presented);
}

#[test]
fn mounting_a_second_window_restores_the_first_windows_drag_hint() {
    use crate::layout::drag_source_layout_hint::{
        DragSourceLayoutScope, drag_source_snapshot_collapse_key,
    };

    let _first = host(App::new(), Counter);
    let _drag = DragSourceLayoutScope::enter(Some("first".into()));
    let _second = host(App::new(), Counter);
    assert_eq!(drag_source_snapshot_collapse_key(), Some("first".into()));
}

#[test]
fn pointer_shape_syncs_on_advance_without_drawing_a_frame() {
    use crate::host::{HostCall, HostPointer, HostPointerKind, RecordingHost};

    struct ResizeHandle;

    impl Component for ResizeHandle {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            HStack::new()
                .align(Align::Start)
                .child(
                    MouseRegion::new()
                        .child(Text::new("drag"))
                        .pointer_shape(PointerShape::EwResize),
                )
                .child(Text::new("plain"))
                .into()
        }
    }

    let recording = RecordingHost::default();
    let mut profile = HostProfile::new(
        20,
        4,
        PixelSize {
            width: 10,
            height: 20,
        },
    );
    profile.clock = ClockMode::Controlled;
    let mut app = HostedApp::new(App::new(), ResizeHandle, (), profile, recording.clone()).unwrap();

    assert_eq!(app.advance().unwrap(), Wait::Now);
    let generation = app.frame().unwrap().expect("initial frame").generation;
    app.presented(generation, PresentOutcome::Presented);
    assert_eq!(app.advance().unwrap(), Wait::Idle);
    assert!(recording.take().is_empty());

    // Moving onto the region updates the pointer immediately without requesting a frame.
    app.dispatch(HostEvent::Pointer(HostPointer::new(
        HostPointerKind::Moved,
        1,
        0,
    )));
    assert_eq!(app.advance().unwrap(), Wait::Idle);
    assert_eq!(
        recording.take(),
        [HostCall::Pointer(Some(PointerShape::EwResize))]
    );

    // Moving within the same region does not emit a redundant pointer update.
    app.dispatch(HostEvent::Pointer(HostPointer::new(
        HostPointerKind::Moved,
        2,
        0,
    )));
    assert_eq!(app.advance().unwrap(), Wait::Idle);
    assert!(recording.take().is_empty());

    // Moving off the region clears the pointer immediately without drawing a frame.
    app.dispatch(HostEvent::Pointer(HostPointer::new(
        HostPointerKind::Moved,
        10,
        0,
    )));
    assert_eq!(app.advance().unwrap(), Wait::Idle);
    assert_eq!(recording.take(), [HostCall::Pointer(None)]);

    // Leaving the window after hovering also clears the pointer immediately.
    app.dispatch(HostEvent::Pointer(HostPointer::new(
        HostPointerKind::Moved,
        1,
        0,
    )));
    assert_eq!(app.advance().unwrap(), Wait::Idle);
    assert_eq!(
        recording.take(),
        [HostCall::Pointer(Some(PointerShape::EwResize))]
    );
    app.dispatch(HostEvent::PointerLeft);
    assert_eq!(app.advance().unwrap(), Wait::Idle);
    assert_eq!(recording.take(), [HostCall::Pointer(None)]);
}

struct Announcing;

impl Component for Announcing {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn on_key(&mut self, _: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        ctx.announce("Copied 3 lines", crate::automation::SemanticLive::Polite);
        KeyUpdate::handled(Update::none())
    }

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        Text::new("body").into()
    }
}

/// An announcement changes nothing on screen, so no frame carries it to an accessibility bridge.
#[test]
fn an_announcement_reaches_the_host_without_a_frame() {
    let mut app = host(App::new(), Announcing);
    app.advance().unwrap();
    let first = app.frame().unwrap().unwrap().generation;
    app.presented(first, PresentOutcome::Presented);
    assert!(!app.take_semantics_changed());

    let key = || HostEvent::Key(KeyEvent::new(KeyCode::Char('c'), KeyMods::NONE));
    app.dispatch(key());
    app.advance().unwrap();
    assert!(app.frame().unwrap().is_none(), "nothing to repaint");
    assert!(app.take_semantics_changed());
    assert!(
        app.semantics()
            .nodes()
            .any(|node| node.name.as_deref() == Some("Copied 3 lines"))
    );
    assert!(!app.take_semantics_changed(), "taken once");

    app.dispatch(key());
    app.advance().unwrap();
    assert!(
        !app.take_semantics_changed(),
        "the same message again changes nothing"
    );
}
