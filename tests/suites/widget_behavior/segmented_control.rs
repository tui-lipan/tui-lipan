use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{SemanticRole, TestBackend};

struct Picker {
    manual: bool,
}

#[derive(Default)]
struct State {
    previews: Vec<usize>,
    commits: Vec<SegmentedEvent>,
}

enum Msg {
    Preview(SegmentedEvent),
    Select(SegmentedEvent),
}

impl Component for Picker {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State::default()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Preview(e) => ctx.state.previews.push(e.index),
            Msg::Select(e) => ctx.state.commits.push(e),
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut control = SegmentedControl::choices([
            Choice::new("ask", "Ask"),
            Choice::new("edit", "Edits").description("Project files"),
            Choice::new("locked", "Locked").disabled(true),
            Choice::new("all", "Full access"),
        ])
        .selected_id(
            ctx.state
                .commits
                .last()
                .and_then(|e| e.id.clone())
                .unwrap_or_else(|| "edit".into()),
        )
        .on_select(ctx.link().callback(Msg::Select))
        .on_highlight(ctx.link().callback(Msg::Preview));
        if self.manual {
            control = control.activation(SegmentedActivation::Manual);
        }
        let stack = VStack::new()
            .child(Button::new("Before").key("before"))
            .child(control)
            .child(Button::new("After").key("after"));
        if self.manual {
            stack.into()
        } else {
            stack.focus_group(FocusGroup::vertical())
        }
    }
}

fn press(app: &mut TestBackend<Picker>, code: KeyCode) {
    app.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap();
}

#[test]
fn manual_preview_survives_resize_without_changing_the_committed_value() {
    let mut app = TestBackend::new_with_app(
        App::new()
            .theme(Theme::ansi())
            .focus_policy(FocusPolicy::Auto),
        Picker { manual: true },
        (),
    );
    app.render();
    press(&mut app, KeyCode::Tab);
    let initial = app.capture_frame();
    let text = initial.plain_text();
    assert!(text.contains("✓ Edits"), "{text}");
    let selected = initial.row(1).iter().find(|c| c.symbol == "✓").unwrap();
    // In ANSI the focus foreground equals the selection background.
    let theme = app.theme();
    assert_eq!(selected.bg, theme.selection.resolved_bg().unwrap());
    assert_eq!(selected.fg, theme.selection.resolved_fg().unwrap());
    assert!(selected.modifiers.underline.is_some());
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().previews, [3]);
    assert!(app.state().commits.is_empty());
    assert!(app.capture_frame().plain_text().contains("Full access"));

    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 24,
        h: 4,
    });
    app.render();
    let capture = app.capture_frame();
    assert_eq!(capture.cell(0, 1).bg, app.theme().surface.element);
    assert!(!capture.cell(0, 1).modifiers.reverse);
    assert_eq!(capture.cell(7, 1).bg, selected.bg);
    assert!(capture.cell(7, 1).modifiers.bold);
    assert_eq!(
        capture.cell(19, 1).fg,
        app.theme().focus.resolved_fg().unwrap()
    );
    assert!(capture.cell(19, 1).modifiers.underline.is_some());
    let frame = capture.plain_text();
    assert!(
        frame.contains("✓Edits") && frame.contains("Full …"),
        "{frame}"
    );
    let tree = app.semantics();
    let group = tree
        .nodes()
        .find(|n| n.role == SemanticRole::RadioGroup)
        .unwrap();
    let segments = &group.children;
    assert_eq!(segments.len(), 4);
    assert!(
        segments
            .iter()
            .all(|n| n.role == SemanticRole::Radio && n.bounds.w == 6)
    );
    assert_eq!(segments[1].selected, Some(true));
    assert_eq!(segments[1].description.as_deref(), Some("Project files"));
    assert!(!segments[2].enabled);
    assert!(segments[3].focused);
    assert_eq!(segments[3].selected, Some(false));

    for (w, expected) in [(20, "✓Edi…"), (4, "…✓……")] {
        app.set_viewport(Rect {
            x: 0,
            y: 0,
            w,
            h: 4,
        });
        app.render();
        let text = app.capture_frame().plain_text();
        assert!(text.contains(expected), "{text}");
    }
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.focused_key(), Some(&Key::from("after")));
    app.focus_prev();
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Char(' '));
    assert_eq!(
        app.state()
            .commits
            .iter()
            .map(|e| e.index)
            .collect::<Vec<_>>(),
        [1, 0]
    );
}

#[test]
fn automatic_moves_and_clicks_each_commit_once() {
    let mut app = TestBackend::new_with_app(
        App::new().focus_policy(FocusPolicy::Auto),
        Picker { manual: false },
        (),
    );
    app.set_viewport(Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 4,
    });
    app.render();
    press(&mut app, KeyCode::Down);
    assert!(app.state().commits.is_empty());
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().previews, [3, 0]);
    for x in [25, 15] {
        for kind in [
            MouseKind::Down(MouseButton::Left),
            MouseKind::Up(MouseButton::Left),
        ] {
            app.send_mouse(MouseEvent {
                x,
                y: 1,
                kind,
                mods: KeyMods::NONE,
            })
            .unwrap();
        }
    }
    press(&mut app, KeyCode::Down);
    assert_eq!(app.focused_key(), Some(&Key::from("after")));
    let events = &app.state().commits;
    assert_eq!(
        events.iter().map(|e| e.index).collect::<Vec<_>>(),
        [3, 0, 1]
    );
    assert_eq!(events[0].id, Some("all".into()));
    assert_eq!(&*events[0].label, "Full access");
}
