use tui_lipan::prelude::*;
use tui_lipan::{TestBackend, TextAreaPreset, TextEditEvent, TextPosition};

struct Source;

enum Msg {
    Edit(TextEditEvent),
    Change(TextAreaEvent),
}

struct State {
    editor: TextEditor,
    edits: Vec<TextEditEvent>,
    preset: TextAreaPreset,
}

impl Component for Source {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        let mut editor = TextEditor::new("猫\nβ\nlast");
        editor.set_anchor(Some("猫\nβ\n".len()));
        State {
            editor,
            edits: vec![],
            preset: TextAreaPreset::Code,
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let area = rsx! {
            TextArea {
                value: "",
                bind: &ctx.state.editor,
                preset: ctx.state.preset,
                tab_width: 2,
                line_comment: "//",
                on_edit: ctx.link().callback(Msg::Edit),
                on_change: ctx.link().callback(Msg::Change),
                key: "code",
            }
        };
        ui! {
            VStack::new() => {
                area,
                Button::new("Save").key("save"),
            }
        }
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Edit(event) => ctx.state.edits.push(event),
            Msg::Change(event) => event.apply_to(&mut ctx.state.editor),
        }
        Update::render()
    }
}

fn press(app: &mut TestBackend<Source>, key: KeyCode, mods: KeyMods) {
    app.send_key(KeyEvent::new(key, mods)).unwrap();
    app.render();
}

#[test]
fn reverse_selection_line_edits_are_atomic_and_preserve_the_excluded_line() {
    let mut app = TestBackend::new(Source);
    app.render();
    assert!(app.focus_key(&"code".into()));
    press(&mut app, KeyCode::Tab, KeyMods::NONE);
    let editor = &app.state().editor;
    assert_eq!(editor.text(), "  猫\n  β\nlast");
    assert_eq!((editor.cursor(), editor.anchor()), (2, Some(11)));
    assert_eq!(app.state().edits.len(), 1);
    let edit = &app.state().edits[0];
    assert_eq!((edit.cursor_after, edit.anchor_after), (2, Some(11)));
    assert_eq!(&*edit.deleted, "猫\nβ");
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    let editor = &app.state().editor;
    assert_eq!(editor.text(), "猫\nβ\nlast");
    assert_eq!((editor.cursor(), editor.anchor()), (0, Some(7)));
    press(&mut app, KeyCode::Char('y'), KeyMods::CTRL);
    assert_eq!(app.state().editor.anchor(), Some(11));
    press(&mut app, KeyCode::Char('/'), KeyMods::CTRL);
    assert_eq!(app.state().editor.text(), "  // 猫\n  // β\nlast");
    press(&mut app, KeyCode::Char('/'), KeyMods::CTRL);
    press(&mut app, KeyCode::BackTab, KeyMods::NONE);
    assert_eq!(app.state().editor.text(), "猫\nβ\nlast");
    assert_eq!(app.state().editor.anchor(), Some(7));
    press(&mut app, KeyCode::Tab, KeyMods::NONE);
    press(&mut app, KeyCode::Tab, KeyMods::SHIFT);
    assert_eq!(app.state().editor.text(), "猫\nβ\nlast");
    assert_eq!(app.focused_key(), Some(&"code".into()));
    app.state_mut().preset = TextAreaPreset::Review;
    app.render();
    press(&mut app, KeyCode::Char('/'), KeyMods::CTRL);
    assert_eq!(app.state().editor.text(), "猫\nβ\nlast");
    press(&mut app, KeyCode::Tab, KeyMods::NONE);
    assert_eq!(app.focused_key(), Some(&"save".into()));
}

#[test]
fn jumping_reveals_logical_lines_and_enter_follows_indentation() {
    let mut app = TestBackend::new_with_viewport(
        Source,
        Rect {
            x: 0,
            y: 0,
            w: 22,
            h: 5,
        },
    );
    app.render();
    app.focus_key(&"code".into());
    let editor = &mut app.state_mut().editor;
    *editor = TextEditor::new("a\nb\nc\nd\ne\n  猫😺x\n");
    assert!(editor.go_to_position(TextPosition { line: 5, column: 4 }));
    assert_eq!(editor.cursor(), "a\nb\nc\nd\ne\n  猫😺".len());
    app.render();
    // Cell capture may include a blank continuation cell after a wide glyph.
    let screen = app.capture_frame().plain_text();
    assert!(
        screen
            .lines()
            .any(|row| row.replace(' ', "").contains("猫😺x")),
        "{screen}"
    );
    press(&mut app, KeyCode::Enter, KeyMods::NONE);
    assert!(app.state().editor.text().ends_with("  猫😺\n  x\n"));
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    let editor = &mut app.state_mut().editor;
    assert!(editor.select_to_position(TextPosition {
        line: usize::MAX,
        column: usize::MAX
    }));
    assert_eq!(editor.selected_text(), Some("x\n"));
    assert!(editor.go_to_position(TextPosition {
        line: 5,
        column: usize::MAX
    }));
    assert_eq!(editor.anchor(), None);
    assert_eq!(editor.cursor(), editor.text().len() - 1);
}
