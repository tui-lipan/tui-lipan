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
    folds: Vec<std::ops::Range<usize>>,
    reject: bool,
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
            folds: vec![],
            reject: false,
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let area = rsx! {
            TextArea {
                value: "",
                bind: &ctx.state.editor,
                preset: ctx.state.preset,
                folded_lines: ctx.state.folds.clone(),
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
            Msg::Change(_) if ctx.state.reject => {}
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

#[test]
fn folds_share_rows_with_navigation_clicks_and_source_selection() {
    use tui_lipan::core::event::{MouseButton, MouseKind};

    for preset in [TextAreaPreset::Code, TextAreaPreset::Prose] {
        let mut app = TestBackend::new_with_viewport(
            Source,
            Rect {
                x: 0,
                y: 0,
                w: 18,
                h: 6,
            },
        );
        let text = "head\nsecret β\nlong hidden line exceeding the viewport\ntail";
        app.state_mut().preset = preset;
        app.state_mut().editor = TextEditor::new(text);
        app.render();
        app.focus_key(&"code".into());
        app.state_mut().folds = vec![1..3, 0..2, 55..56];
        app.render();
        let screen = app.capture_frame().plain_text();
        assert!(
            screen.lines().next().unwrap().contains("head … +2"),
            "{screen}"
        );
        let tail = screen.lines().nth(1).unwrap();
        assert!(tail.contains("tail"), "{screen}");
        if preset == TextAreaPreset::Code {
            assert!(tail.contains("4 │"), "{screen}");
        }
        let x = tail[..tail.find("tail").unwrap()].chars().count() as u16;
        press(&mut app, KeyCode::Down, KeyMods::SHIFT);
        assert_eq!(
            app.state().editor.selected_text(),
            Some(text.trim_end_matches("tail"))
        );
        press(&mut app, KeyCode::Up, KeyMods::NONE);
        assert_eq!(app.state().editor.cursor(), 0);
        for kind in [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            app.send_mouse(MouseEvent {
                x: x + 1,
                y: 1,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
            app.render();
        }
        assert_eq!(app.state().editor.cursor(), text.find("tail").unwrap() + 1);
        app.state_mut().editor.set_cursor(text.find('β').unwrap());
        app.render();
        assert!(app.capture_frame().plain_text().contains("secret"));
        app.state_mut().editor.set_cursor(0);
        app.render();
        assert!(!app.capture_frame().plain_text().contains("secret"));
        app.state_mut().folds.clear();
        app.render();
        assert!(app.capture_frame().plain_text().contains("secret"));
        assert!(!app.state().editor.can_undo());
    }
}

#[test]
fn bound_cursors_follow_unicode_edits_paste_and_history() {
    let mut app = TestBackend::new(Source);
    let editor = &mut app.state_mut().editor;
    editor.set_cursor(4);
    editor.set_secondary_cursors([usize::MAX, 1, 0, 4, 5]);
    assert_eq!(editor.secondary_cursors(), &[0, 11]);
    app.render();
    app.focus_key(&"code".into());
    app.render();
    assert!(app.capture_frame().cell(3, 0).modifiers.reverse);
    assert!(app.capture_frame().cell(7, 2).modifiers.reverse);
    press(&mut app, KeyCode::Char('中'), KeyMods::NONE);
    let editor = &app.state().editor;
    assert_eq!(editor.text(), "中猫\n中β\nlast中");
    assert_eq!(editor.cursor(), 10);
    assert_eq!(editor.secondary_cursors(), &[3, 20]);
    assert_eq!(app.state().edits.len(), 1);
    let event = &app.state().edits[0];
    assert_eq!(&*event.inserted, editor.text());
    assert_eq!(&*event.deleted, "猫\nβ\nlast");
    app.send_paste("ab").unwrap();
    app.render();
    assert_eq!(app.state().editor.text(), "中ab猫\n中abβ\nlast中ab");
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    assert_eq!(app.state().editor.secondary_cursors(), &[3, 20]);
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    assert_eq!(app.state().editor.text(), "猫\nβ\nlast");
    assert_eq!(app.state().editor.secondary_cursors(), &[0, 11]);
    press(&mut app, KeyCode::Char('y'), KeyMods::CTRL);
    press(&mut app, KeyCode::Backspace, KeyMods::NONE);
    assert_eq!(app.state().editor.text(), "猫\nβ\nlast");
    press(&mut app, KeyCode::Right, KeyMods::NONE);
    assert!(app.state().editor.secondary_cursors().is_empty());
}

#[test]
fn adjacent_deletes_coalesce_points_and_restore_the_original_set() {
    let mut editor = TextEditor::new("β猫");
    editor.set_cursor(2);
    editor.set_secondary_cursors([0, 5]);
    let mut other = editor.clone();
    assert!(editor.delete());
    assert!(editor.text().is_empty());
    assert!(editor.secondary_cursors().is_empty());
    assert!(editor.undo());
    assert_eq!(editor.text(), "β猫");
    assert_eq!(editor.cursor(), 2);
    assert_eq!(editor.secondary_cursors(), &[0, 5]);
    assert!(editor.redo());
    assert!(other.backspace());
    assert!(other.text().is_empty());
    assert!(other.undo());
    assert_eq!(other.text(), "β猫");
    assert_eq!(other.secondary_cursors(), &[0, 5]);
}

#[test]
fn rejected_change_keeps_cursors_and_history_until_an_edit_is_accepted() {
    let mut app = TestBackend::new(Source);
    app.state_mut().folds = vec![0..3, 10..50];
    app.state_mut().editor.set_secondary_cursors([4]);
    app.state_mut().reject = true;
    app.render();
    app.focus_key(&"code".into());
    press(&mut app, KeyCode::Char('x'), KeyMods::NONE);
    assert!(app.capture_frame().plain_text().contains('β'));
    let editor = &app.state().editor;
    assert_eq!(editor.text(), "猫\nβ\nlast");
    assert_eq!(editor.secondary_cursors(), &[4]);
    assert!(!editor.can_undo());
    app.state_mut().reject = false;
    press(&mut app, KeyCode::Char('y'), KeyMods::NONE);
    assert_eq!(app.state().editor.text(), "y猫\nyβ\nlast");
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    assert_eq!(app.state().editor.secondary_cursors(), &[4]);
    press(&mut app, KeyCode::Left, KeyMods::NONE);
    assert!(app.state().editor.secondary_cursors().is_empty());
    assert!(!app.capture_frame().plain_text().contains('β'));
}
