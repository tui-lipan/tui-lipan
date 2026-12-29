use super::*;
use crate::{Splitter, ZStack, child};

// Like a session that gains and loses a terminal pane. The app owns the text,
// but the Input owns the selection and the ScrollView owns its scroll offset.
struct Session;
enum SessionMsg {
    Edit(crate::InputEvent),
    Saved,
}

impl Component for Session {
    type Properties = ();
    type State = Arc<str>;
    type Message = SessionMsg;
    fn create_state(&self, _: &()) -> Arc<str> {
        "hello".into()
    }
    fn update(&mut self, edit: Self::Message, ctx: &mut Context<Self>) -> Update {
        match edit {
            SessionMsg::Edit(ev) => {
                ctx.state = ev.value;
                Update::render_with_command(ctx.link().command_after(
                    Duration::from_millis(200),
                    |link| {
                        link.send(SessionMsg::Saved);
                    },
                ))
            }
            SessionMsg::Saved => {
                ctx.state = format!("{} saved", ctx.state).into();
                Update::render()
            }
        }
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        VStack::new()
            .child(
                ScrollView::new()
                    .height(Length::Px(4))
                    .show_scroll_indicators(false)
                    .children((0..40).map(|i| Text::new(format!("message-{i}")).into())),
            )
            .child(Input::new(ctx.state.clone()).on_change(ctx.link().callback(SessionMsg::Edit)))
            .into()
    }
}

struct Workspace;
impl Component for Workspace {
    type Properties = ();
    type State = bool;
    type Message = ();
    fn create_state(&self, _: &()) -> bool {
        false
    }
    fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
        ctx.state = !ctx.state;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let session = child(|| Session, ()).component_state_key("session");
        if ctx.state {
            Splitter::vertical()
                .child(Button::new("terminal"))
                .child(ZStack::new().child(session))
                .into()
        } else {
            session
        }
    }
}

const AREA: Rect = Rect {
    x: 0,
    y: 0,
    w: 80,
    h: 12,
};

#[test]
fn moving_session_keeps_transcript_position_and_composer_focus() {
    let mut backend = crate::TestBackend::new_with_viewport(Workspace, AREA);
    backend.focus_next();
    let focus = backend.focused().expect("composer focused");
    assert!(
        backend
            .send_mouse(MouseEvent {
                kind: MouseKind::ScrollDown,
                x: 2,
                y: 2,
                mods: KeyMods::NONE,
            })
            .unwrap()
    );
    let before = backend.capture_frame().plain_text();
    let first = before.lines().next().unwrap().trim();
    assert!(first.starts_with("message-") && first != "message-0");
    backend.dispatch(()).unwrap();
    let after = backend.capture_frame().plain_text();
    assert!(
        after.lines().next().unwrap().contains(first),
        "{before} -> {after}"
    );
    assert_eq!(backend.focused(), Some(focus));
    backend.dispatch(()).unwrap();
    assert_eq!(backend.focused(), Some(focus));
    assert_eq!(backend.capture_frame().plain_text(), before);
}

#[test]
fn moving_session_keeps_the_native_input_selection() {
    let writes = Rc::new(RefCell::new(Vec::new()));
    let mut runner = AppRunner::new(
        App::new()
            .focus_policy(FocusPolicy::Auto)
            .clipboard_provider(RecordingClipboardProvider {
                writes: writes.clone(),
            })
            .user_keymap_policy(crate::UserKeymapPolicy::Disabled),
        Workspace,
        (),
    );
    runner.start_off_screen(AREA);
    for key in [
        KeyEvent::new(KeyCode::Home, KeyMods::NONE),
        KeyEvent::new(KeyCode::Right, KeyMods::SHIFT),
    ] {
        assert!(runner.dispatch_layered_key(key).consumed);
        runner
            .process_pending_messages(&mut DirtyTracker::default())
            .unwrap();
        runner.lay_out(AREA);
    }
    runner.core.ctx.state = true;
    runner.lay_out(AREA);
    let copied = runner.dispatch_layered_key(ctrl_char('c'));
    assert!(!copied.quit && copied.consumed);
    assert_eq!(writes.borrow().as_slice(), &["h"]);
}

#[test]
fn edits_and_pending_commands_follow_the_session() {
    let mut backend = crate::TestBackend::new_with_viewport(Workspace, AREA);
    backend.focus_next();
    for code in [KeyCode::Home, KeyCode::Char('z')] {
        assert!(
            backend
                .send_key(KeyEvent::new(code, KeyMods::NONE))
                .unwrap()
        );
    }
    backend.advance(Duration::from_millis(100));
    backend.dispatch(()).unwrap();
    assert!(backend.capture_frame().plain_text().contains("zhello"));
    backend.advance(Duration::from_millis(100));
    backend.pump().unwrap();
    assert!(
        backend
            .capture_frame()
            .plain_text()
            .contains("zhello saved")
    );
}
