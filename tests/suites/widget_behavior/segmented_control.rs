use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{Mockup, ScrollAxis, SemanticChecked, SemanticRole, TestBackend};

struct Picker {
    manual: bool,
}

#[derive(Default)]
struct State {
    supplied: Option<(ItemId, Vec<Choice>)>,
    previews: Vec<usize>,
    commits: Vec<SegmentedEvent>,
}

enum Msg {
    Supply(&'static str, Vec<Choice>),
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
            Msg::Supply(value, options) => ctx.state.supplied = Some((value.into(), options)),
            Msg::Preview(e) => ctx.state.previews.push(e.index),
            Msg::Select(e) => ctx.state.commits.push(e),
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let (value, choices) = ctx.state.supplied.clone().unwrap_or_else(|| {
            let value = ctx
                .state
                .commits
                .last()
                .and_then(|e| e.id.clone())
                .unwrap_or_else(|| "edit".into());
            (value, options())
        });
        let mut control = SegmentedControl::choices(choices)
            .selected_id(value)
            .on_select(ctx.link().callback(Msg::Select))
            .on_highlight(ctx.link().callback(Msg::Preview));
        if self.manual {
            control = control.activation(SegmentedActivation::Manual);
        }
        let stack = VStack::new()
            .child(SegmentedControl::new(["Other", "Earlier"]))
            .child(control.automation_id("permissions"))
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

fn picker(manual: bool) -> TestBackend<Picker> {
    let mut app = TestBackend::new_with_app(
        App::new()
            .theme(Theme::ansi())
            .focus_policy(FocusPolicy::Auto),
        Picker { manual },
        (),
    );
    app.render();
    app
}

#[test]
fn manual_preview_survives_resize_without_changing_the_committed_value() {
    let mut app = picker(true);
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
        .find(|n| {
            n.role == SemanticRole::RadioGroup
                && n.automation_id
                    .as_ref()
                    .is_some_and(|id| id.as_ref() == "permissions")
        })
        .unwrap();
    let segments: Vec<_> = group
        .descendants()
        .filter(|n| n.role == SemanticRole::Radio)
        .collect();
    assert_eq!(segments.len(), 4);
    assert!(segments.iter().all(|n| n.bounds.w == 6));
    assert_eq!(segments[1].selected, Some(true));
    assert_eq!(segments[1].checked, Some(SemanticChecked::True));
    assert_eq!(segments[3].checked, Some(SemanticChecked::False));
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
    assert_eq!(app.state().previews, [3, 1]);
    app.focus_prev();
    press(&mut app, KeyCode::Enter);
    press(&mut app, KeyCode::Home);
    press(&mut app, KeyCode::Char(' '));
    press(&mut app, KeyCode::Tab);
    assert_eq!(app.state().previews, [3, 1, 0]);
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
    let mut app = picker(false);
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
    for code in [KeyCode::Enter, KeyCode::Char(' ')] {
        assert!(
            app.send_key_repeat(KeyEvent::new(code, KeyMods::NONE))
                .unwrap()
        );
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

fn options() -> Vec<Choice> {
    vec![
        Choice::new("ask", "Ask"),
        Choice::new("edit", "Edits").description("Project files"),
        Choice::new("locked", "Locked").disabled(true),
        Choice::new("all", "Full access"),
    ]
}

fn focused(app: &TestBackend<impl Component>) -> String {
    app.semantics()
        .nodes()
        .find(|n| n.focused)
        .and_then(|n| n.name.clone())
        .unwrap()
}

#[test]
fn automatic_retries_rejected_selection_and_tracks_external_changes() {
    let mut app = picker(false);
    press(&mut app, KeyCode::Down);
    app.dispatch(Msg::Supply("edit", options())).unwrap();
    press(&mut app, KeyCode::Right);
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().previews, [3, 3]);
    app.dispatch(Msg::Supply("ask", options())).unwrap();
    assert_eq!(focused(&app), "Ask");
    press(&mut app, KeyCode::Right);
    assert_eq!(app.state().commits.last().unwrap().index, 1);
}

#[test]
fn preview_follows_ids_until_invalidation_or_external_selection() {
    let mut app = picker(true);
    press(&mut app, KeyCode::Tab);
    let key = app.focused_key().cloned();
    press(&mut app, KeyCode::Right);
    let mut items = options();
    items.insert(0, Choice::new("new", "New"));
    app.dispatch(Msg::Supply("edit", items)).unwrap();
    assert_eq!(focused(&app), "Full access");
    assert_eq!(app.focused_key(), key.as_ref());
    app.dispatch(Msg::Supply("ask", options())).unwrap();
    assert_eq!(focused(&app), "Ask");

    let mut disabled = options();
    disabled[3] = disabled[3].clone().disabled(true);
    let mut removed = options();
    removed.pop();
    for replacement in [removed, disabled] {
        app.dispatch(Msg::Supply("edit", options())).unwrap();
        press(&mut app, KeyCode::Right);
        assert_eq!(focused(&app), "Full access");
        app.dispatch(Msg::Supply("edit", replacement)).unwrap();
        assert_eq!(focused(&app), "Edits");
    }
    assert_eq!(app.state().previews, [3, 3, 3]);
}

#[test]
fn auto_width_reserves_room_for_the_widest_checked_label() {
    let row = || SegmentedControl::new(["Ask", "Edits", "Full access"]).selected(2);
    for layout in [
        Element::from(
            HStack::new()
                .child(Text::new("Mode: "))
                .child(row().width(Length::Auto)),
        ),
        ScrollView::new()
            .axis(ScrollAxis::Both)
            .child(row().width(Length::Auto))
            .into(),
        Modal::new()
            .width(Length::Auto)
            .title("Confirm")
            .child(row())
            .into(),
    ] {
        let mut app = TestBackend::new(Mockup::new(move || layout.clone()));
        app.render();
        let text = app.capture_frame().plain_text();
        assert!(text.contains("✓ Full access"), "{text}");
    }
}

#[test]
fn non_wrapping_edges_keep_focus_inside_a_horizontal_group() {
    let mut app = TestBackend::new(Mockup::new(|| {
        HStack::new()
            .child(Button::new("Before"))
            .child(
                SegmentedControl::choices([
                    Choice::new("a", "Unavailable left").disabled(true),
                    Choice::new("b", "Ask"),
                    Choice::new("c", "Edits"),
                    Choice::new("d", "Unavailable right").disabled(true),
                ])
                .activation(SegmentedActivation::Manual)
                .wrap(false)
                .focus_key("mode"),
            )
            .child(Button::new("After"))
            .focus_group(FocusGroup::horizontal())
    }));
    app.render();
    assert!(app.focus_key(&Key::from("mode")));
    for (code, expected) in [
        (KeyCode::Left, "Ask"),
        (KeyCode::End, "Edits"),
        (KeyCode::Right, "Edits"),
        (KeyCode::Home, "Ask"),
    ] {
        assert!(app.send_key(KeyEvent::new(code, KeyMods::NONE)).unwrap());
        assert_eq!(focused(&app), expected);
    }
}
