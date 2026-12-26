use tui_lipan::prelude::*;
use tui_lipan::{TestBackend, TextAreaPreset, TextAreaSentinel, TextEditEvent, TextPosition};

struct Source;

enum Msg {
    Edit(TextEditEvent),
    Change(TextAreaEvent),
    Sentinels(Vec<TextAreaSentinel>),
}

struct State {
    editor: TextEditor,
    edits: Vec<TextEditEvent>,
    preset: TextAreaPreset,
    folds: Vec<std::ops::Range<usize>>,
    reject: bool,
    vim: bool,
    sentinels: Vec<TextAreaSentinel>,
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
            vim: false,
            sentinels: vec![],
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
                vim_motions: ctx.state.vim,
                sentinels: ctx.state.sentinels.clone(),
                on_sentinels_change: ctx.link().callback(Msg::Sentinels),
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
            Msg::Sentinels(next) => ctx.state.sentinels = next,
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

#[test]
fn sentinel_deletion_restores_metadata_and_both_cursors_as_one_edit() {
    let mut app = TestBackend::new(Source);
    let (text, after) = tui_lipan::insert_sentinel(
        "abc",
        1,
        &mut app.state_mut().sentinels,
        TextAreaSentinel::new("@user"),
    );
    let mut editor = TextEditor::new(text.clone());
    editor.set_cursor(after);
    editor.set_secondary_cursors([text.len()]);
    app.state_mut().editor = editor;
    app.render();
    app.focus_key(&"code".into());

    let assert_deleted = |state: &State| {
        assert_eq!(state.editor.text(), "ab");
        assert_eq!(state.editor.cursor(), 1);
        assert_eq!(state.editor.secondary_cursors(), &[2]);
        assert!(state.sentinels.is_empty());
    };
    press(&mut app, KeyCode::Backspace, KeyMods::NONE);
    assert_deleted(app.state());
    press(&mut app, KeyCode::Char('z'), KeyMods::CTRL);
    assert_eq!(app.state().editor.text(), text);
    assert_eq!(app.state().editor.cursor(), after);
    assert_eq!(app.state().editor.secondary_cursors(), &[text.len()]);
    assert_eq!(app.state().sentinels.len(), 1);
    press(&mut app, KeyCode::Char('y'), KeyMods::CTRL);
    assert_deleted(app.state());
}

#[test]
fn secondary_cursors_have_space_at_full_row_ends() {
    // Following the primary cursor scrolls the entire second line out of view.
    let view = tui_lipan::Mockup::new(|| {
        let mut editor = TextEditor::new("0123456789\nx");
        editor.set_cursor(10);
        editor.set_secondary_cursors([12]);
        TextArea::bound(&editor)
            .wrap(false)
            .h_scrollbar(true)
            .scrollbar(false)
            .on_change(Callback::new(|_| {}))
            .key("code")
    });
    let mut app = TestBackend::new_with_viewport(
        view,
        Rect {
            x: 0,
            y: 0,
            w: 5,
            h: 5,
        },
    );
    app.render();
    app.focus_key(&"code".into());
    app.render();
    let frame = app.capture_frame();
    assert!(frame.plain_text().contains("89"));
    assert!(!frame.cell(0, 1).modifiers.reverse);

    for (wrap, width, x, y) in [(false, 5, 4, 1), (true, 4, 0, 2)] {
        let view = tui_lipan::Mockup::new(move || {
            let mut editor = TextEditor::new("x\nabcd\nefgh");
            editor.set_secondary_cursors([6, 11]);
            TextArea::bound(&editor)
                .wrap(wrap)
                .scrollbar(false)
                .height(Length::Auto)
                .on_change(Callback::new(|_| {}))
                .key("code")
        });
        let mut app = TestBackend::new_with_viewport(
            view,
            Rect {
                x: 0,
                y: 0,
                w: width,
                h: 6,
            },
        );
        app.render();
        app.focus_key(&"code".into());
        app.render();
        let frame = app.capture_frame();
        assert!(frame.cell(x, y).modifiers.reverse, "wrap={wrap}");
        assert!(
            frame
                .cell(x, y + if wrap { 2 } else { 1 })
                .modifiers
                .reverse
        );
    }
}

#[test]
fn unwrapped_vim_motions_skip_folded_bodies_in_normal_and_visual_mode() {
    let mut app = TestBackend::new(Source);
    app.state_mut().vim = true;
    app.state_mut().folds.push(0..2);
    app.state_mut().editor = TextEditor::new("head\nsecret\ntail");
    app.render();
    app.focus_key(&"code".into());
    for (key, cursor) in [
        (KeyCode::Down, 12),
        (KeyCode::Char('k'), 0),
        (KeyCode::Char('j'), 12),
        (KeyCode::Up, 0),
    ] {
        press(&mut app, key, KeyMods::NONE);
        assert_eq!(app.state().editor.cursor(), cursor);
        assert!(!app.capture_frame().plain_text().contains("secret"));
    }
    press(&mut app, KeyCode::Char('v'), KeyMods::NONE);
    press(&mut app, KeyCode::Char('j'), KeyMods::NONE);
    assert_eq!(app.state().editor.selected_text(), Some("head\nsecret\n"));
}
