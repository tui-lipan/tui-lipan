//! Under the default `KeyDispatchPolicy::WidgetFirst`, a command chord starts from a key the
//! focused widget and bubbling handlers decline, and keys the widget uses never start one.

use std::str::FromStr;

use tui_lipan::TestBackend;
use tui_lipan::prelude::*;
use tui_lipan::{CommandEntry, KeyBinding};

enum Msg {
    Ran(&'static str),
    Edited(tui_lipan::TextAreaEvent),
    /// Disable an unrelated command, as apps do when their state changes.
    DisableTyped,
    /// End the pending chord, as a timeout does.
    CancelChord,
}

#[derive(Default)]
struct State {
    editor: TextEditor,
    ran: Vec<&'static str>,
}

struct Leader;

impl Component for Leader {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _: &()) -> Self::State {
        State::default()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        for (id, keys, name) in [
            ("leader.branch", "ctrl-g b", "branch"),
            ("leader.git.commit", "ctrl-g g c", "commit"),
            ("typed.ab", "a b", "typed"),
        ] {
            let link = ctx.link().clone();
            ctx.command_registry().register(
                CommandEntry::builder(id)
                    .shortcut(KeyBinding::from_str(keys).expect("binding"))
                    .handler(Callback::new(move |()| link.send(Msg::Ran(name))))
                    .build(),
            );
        }
        ctx.request_focus("editor");
        Update::full()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Ran(name) => ctx.state.ran.push(name),
            Msg::Edited(event) => event.apply_to(&mut ctx.state.editor),
            Msg::DisableTyped => {
                ctx.command_registry().set_enabled("typed.ab", false);
            }
            Msg::CancelChord => ctx.cancel_command_chord(),
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let prefix = ctx
            .command_chord_prefix()
            .map_or_else(|| "none".to_owned(), |prefix| prefix.label());
        VStack::new()
            .child(Text::new(format!("prefix: {prefix}")))
            .child(
                TextArea::bound(&ctx.state.editor)
                    .on_change(ctx.link().callback(Msg::Edited))
                    .key("editor"),
            )
            .into()
    }
}

fn backend() -> TestBackend<Leader> {
    let mut backend = TestBackend::new(Leader);
    backend.render();
    assert_eq!(backend.focused_key(), Some(&tui_lipan::Key::from("editor")));
    backend
}

fn press(backend: &mut TestBackend<Leader>, code: KeyCode, mods: KeyMods) {
    backend
        .send_key(KeyEvent::new(code, mods))
        .expect("key event");
    backend.render();
}

fn screen(backend: &TestBackend<Leader>) -> String {
    backend.capture_frame().plain_text()
}

#[test]
fn a_chord_starts_from_a_key_the_focused_editor_declines() {
    let mut backend = backend();

    press(&mut backend, KeyCode::Char('g'), KeyMods::CTRL);
    assert!(
        screen(&backend).contains("prefix: Ctrl+G"),
        "{}",
        screen(&backend)
    );
    press(&mut backend, KeyCode::Char('g'), KeyMods::NONE);
    assert!(
        screen(&backend).contains("prefix: Ctrl+G g"),
        "{}",
        screen(&backend)
    );
    press(&mut backend, KeyCode::Char('c'), KeyMods::NONE);

    assert_eq!(backend.state().ran, ["commit"]);
    assert!(screen(&backend).contains("prefix: none"));
    assert_eq!(
        backend.state().editor.text(),
        "",
        "chord keys reached the editor"
    );

    press(&mut backend, KeyCode::Char('g'), KeyMods::CTRL);
    press(&mut backend, KeyCode::Char('b'), KeyMods::NONE);
    assert_eq!(backend.state().ran, ["commit", "branch"]);
}

#[test]
fn keys_the_focused_editor_takes_never_start_a_chord() {
    let mut backend = backend();

    press(&mut backend, KeyCode::Char('a'), KeyMods::NONE);
    press(&mut backend, KeyCode::Char('b'), KeyMods::NONE);

    assert_eq!(backend.state().editor.text(), "ab");
    assert!(backend.state().ran.is_empty());
    assert!(screen(&backend).contains("prefix: none"));
}

#[test]
fn a_pending_chord_survives_commands_changing_between_its_keys() {
    let mut backend = backend();

    press(&mut backend, KeyCode::Char('g'), KeyMods::CTRL);
    backend.dispatch(Msg::DisableTyped).expect("message");
    backend.render();
    press(&mut backend, KeyCode::Char('g'), KeyMods::NONE);
    press(&mut backend, KeyCode::Char('c'), KeyMods::NONE);

    assert_eq!(backend.state().ran, ["commit"]);
    assert_eq!(
        backend.state().editor.text(),
        "",
        "chord keys reached the editor"
    );
}

#[test]
fn the_app_can_end_a_pending_chord() {
    let mut backend = backend();

    press(&mut backend, KeyCode::Char('g'), KeyMods::CTRL);
    assert!(backend.state().ran.is_empty());
    backend.dispatch(Msg::CancelChord).expect("message");
    backend.render();
    press(&mut backend, KeyCode::Char('g'), KeyMods::NONE);
    press(&mut backend, KeyCode::Char('c'), KeyMods::NONE);

    assert!(
        backend.state().ran.is_empty(),
        "the ended chord still ran a command"
    );
    assert_eq!(
        backend.state().editor.text(),
        "gc",
        "keys after the chord type as usual"
    );
}
