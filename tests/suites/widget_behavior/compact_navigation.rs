use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{CommandConflictPolicy, SearchMatchMode, TestBackend};

struct Browser;

#[derive(Default)]
struct State {
    visited: Vec<usize>,
    jumps: Vec<usize>,
    commands: Vec<&'static str>,
    palette: bool,
}

enum Msg {
    Visit(usize),
    Jump(usize),
    Run(&'static str),
    Show(bool),
    Disable,
    Rebind,
}

impl Component for Browser {
    type Message = Msg;
    type Properties = ();
    type State = State;

    fn create_state(&self, _: &()) -> State {
        State::default()
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        for (id, label, priority) in [("open", "Open", 1), ("save", "Save", 2)] {
            ctx.register_command(
                CommandEntry::builder(id)
                    .label(label)
                    .description("Document")
                    .priority(priority)
                    .keybinding_hint("stale")
                    .shortcut("ctrl-s".parse().unwrap())
                    .handler(ctx.link().callback(move |_| Msg::Run(id)))
                    .build(),
            );
        }
        Update::none()
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Visit(index) => ctx.state.visited.push(index),
            Msg::Jump(page) => ctx.state.jumps.push(page),
            Msg::Run(id) => ctx.state.commands.push(id),
            Msg::Show(open) => ctx.state.palette = open,
            Msg::Disable => {
                ctx.command_registry().set_enabled("save", false);
            }
            Msg::Rebind => ctx.register_command(
                CommandEntry::builder("save")
                    .label("Write")
                    .shortcut("ctrl-k w".parse().unwrap())
                    .handler(ctx.link().callback(|_| Msg::Run("write")))
                    .build(),
            ),
        }
        Update::render()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut pages = PaginationState::new(999, 10);
        pages.set_page(ctx.state.jumps.last().copied().unwrap_or_default());
        let registry = ctx.command_registry();
        let mut screen = VStack::new()
            .child(
                Breadcrumb::new()
                    .segments(["Root", "Docs", "Docs", "World", "東京"])
                    .overflow_menu(ctx.viewport().w)
                    .on_select(ctx.link().callback(Msg::Visit))
                    .key("path"),
            )
            .child(
                PaginationBar::new(pages)
                    .compact(true)
                    .on_jump(ctx.link().callback(Msg::Jump))
                    .key("pages"),
            )
            .child(Button::command(&registry, "open").key("open"))
            .child(Button::command(&registry, "save").key("save"))
            .child(
                StatusBar::new()
                    .left_style(Style::new().bold())
                    .left(Button::filled("extra").padding(0).key("extra"))
                    .left_priority(80, Text::new("東京").key("mode"))
                    .center_priority(50, Text::new("MID").key("mid"))
                    .right_priority(100, Button::filled("Sync").padding(0).key("sync")),
            );
        if ctx.state.palette {
            screen = screen.child(
                CommandPalette::new()
                    .match_mode(SearchMatchMode::Hybrid)
                    .input_prefix("Find> ")
                    .placeholder("Type here")
                    .input_padding(0)
                    .on_close(ctx.link().callback(|_| Msg::Show(false))),
            );
        }
        screen.into()
    }
}

fn viewport(w: u16) -> Rect {
    Rect {
        x: 0,
        y: 0,
        w,
        h: 14,
    }
}

fn browser(width: u16) -> TestBackend<Browser> {
    let mut backend = TestBackend::new_with_viewport(Browser, viewport(width));
    backend.render();
    backend
}

fn press(backend: &mut TestBackend<Browser>, key: KeyCode) {
    backend.send_key(KeyEvent::new(key, KeyMods::NONE)).unwrap();
    backend.render();
}

fn type_text(backend: &mut TestBackend<Browser>, text: &str) {
    for ch in text.chars() {
        press(backend, KeyCode::Char(ch));
    }
}

#[test]
fn narrow_path_keeps_leaf_and_selects_duplicate_ancestors_by_original_index() {
    let mut backend = browser(17);
    let frame = backend.capture_frame().plain_text();
    assert!(frame.starts_with("Root / … / 東"), "{frame}");
    assert_eq!(backend.capture_frame().cell(13, 0).symbol, "京");
    assert!(backend.focus_key(&"path".into()));
    press(&mut backend, KeyCode::Tab);
    let trigger = backend.focused();
    press(&mut backend, KeyCode::Enter);
    let menu = backend.capture_frame().plain_text();
    assert_eq!(menu.matches("Docs").count(), 2, "{menu}");
    press(&mut backend, KeyCode::Esc);
    assert_eq!(backend.focused(), trigger);
    assert!(backend.state().visited.is_empty());
    press(&mut backend, KeyCode::Char(' '));
    press(&mut backend, KeyCode::Down);
    press(&mut backend, KeyCode::Enter);
    assert_eq!(backend.state().visited, [2]);
    assert_eq!(backend.focused(), trigger);
    assert!(!backend.capture_frame().plain_text().contains("Docs"));
    backend.set_viewport(viewport(46));
    backend.render();
    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains("Root / Docs / Docs / World / 東"), "{frame}");
    backend.set_viewport(viewport(8));
    backend.render();
    let frame = backend.capture_frame().plain_text();
    assert!(frame.starts_with("… / 東"), "{frame}");
    assert_eq!(backend.capture_frame().cell(6, 0).symbol, "京");
}

#[test]
fn compact_jump_clamps_submissions_and_discards_invalid_or_cancelled_edits() {
    let mut backend = browser(17);
    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains("< 1/100 > #"), "{frame}");
    assert_eq!(backend.rect_of_key(&"pages".into()).unwrap().h, 1);
    assert!(backend.focus_key(&"pages".into()));
    press(&mut backend, KeyCode::Tab);
    type_text(&mut backend, "12");
    press(&mut backend, KeyCode::Esc);
    type_text(&mut backend, "42");
    press(&mut backend, KeyCode::Enter);
    assert_eq!(backend.state().jumps, [41]);
    assert!(backend.capture_frame().plain_text().contains("42/100"));
    for input in ["", "abc", "42", "999", "0"] {
        type_text(&mut backend, input);
        press(&mut backend, KeyCode::Enter);
    }
    assert_eq!(backend.state().jumps, [41, 99, 0]);
}

#[test]
fn priority_omission_changes_focus_and_preserves_center_and_edges_on_resize() {
    let mut backend = browser(29);
    assert!(backend.focus_key(&"extra".into()));
    for (width, center, extra) in [
        (17, Some(7), false),
        (11, None, false),
        (9, None, false),
        (10, None, false),
        (29, Some(13), true),
    ] {
        backend.set_viewport(viewport(width));
        backend.render();
        let rect = |name| backend.rect_of_key(&Key::from(name));
        let frame = backend.capture_frame().plain_text();
        assert_eq!(rect("mid").map(|r| r.x), center, "{frame}");
        assert_eq!(rect("mode").is_some(), width >= 11, "{frame}");
        assert_eq!(rect("sync").unwrap().x, width as i16 - 5, "{frame}");
        assert_eq!(backend.focus_key(&"extra".into()), extra, "{frame}");
    }
}

#[test]
fn shortcut_hints_follow_winners_replacements_and_disabled_state() {
    let app = App::new().command_conflict_policy(CommandConflictPolicy::HighestPriority);
    let mut backend = TestBackend::new_with_app(app, Browser, ());
    backend.set_viewport(viewport(32));
    backend.render();
    let text = backend.capture_frame().plain_text();
    assert!(text.contains("Save Ctrl+S"), "{text}");
    assert!(!text.contains("Open Ctrl+S") && !text.contains("stale"));
    backend
        .send_key(KeyEvent::new(KeyCode::Char('s'), KeyMods::CTRL))
        .unwrap();
    assert!(backend.focus_key(&"save".into()));
    press(&mut backend, KeyCode::Enter);
    backend.dispatch(Msg::Disable).unwrap();
    assert!(!backend.focus_key(&"save".into()));
    assert!(backend.capture_frame().plain_text().contains("Open Ctrl+S"));
    backend.dispatch(Msg::Rebind).unwrap();
    let text = backend.capture_frame().plain_text();
    assert!(text.contains("Write Ctrl+K w"), "{text}");
    backend
        .send_key(KeyEvent::new(KeyCode::Char('k'), KeyMods::CTRL))
        .unwrap();
    press(&mut backend, KeyCode::Char('w'));
    let rect = backend.rect_of_key(&"save".into()).unwrap();
    for kind in [
        MouseKind::Down(MouseButton::Left),
        MouseKind::Up(MouseButton::Left),
    ] {
        backend
            .send_mouse(MouseEvent {
                kind,
                x: rect.x as u16 + 2,
                y: rect.y as u16,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }
    assert_eq!(backend.state().commands, ["save", "save", "write", "write"]);
}

#[test]
fn palette_keeps_query_across_registry_edits_and_executes_a_hybrid_match() {
    let mut backend = browser(56);
    backend.dispatch(Msg::Show(true)).unwrap();
    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains("Find> Type here"), "{frame}");
    type_text(&mut backend, "save doc");
    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains("Save") && !frame.contains("Open"), "{frame}");
    backend.dispatch(Msg::Disable).unwrap();
    let frame = backend.capture_frame().plain_text();
    assert!(
        !frame.contains("Save") && frame.contains("save doc"),
        "{frame}"
    );
    press(&mut backend, KeyCode::Enter);
    assert!(backend.state().palette);
    assert!(backend.state().commands.is_empty());
    for _ in 0..8 {
        press(&mut backend, KeyCode::Backspace);
    }
    type_text(&mut backend, "open doc");
    let frame = backend.capture_frame().plain_text();
    assert!(
        frame.contains("Open") && frame.contains("Ctrl+S"),
        "{frame}"
    );
    press(&mut backend, KeyCode::Enter);
    assert!(!backend.state().palette);
    assert_eq!(backend.state().commands, ["open"]);
}

#[test]
fn semantic_targets_open_the_menu_and_reach_the_page_field() {
    use tui_lipan::{AutomationOptions, AutomationSession, AutomationStep, Selector, SemanticRole};
    let mut session =
        AutomationSession::new(Browser, AutomationOptions::default().viewport(17, 14)).unwrap();
    let trigger = Selector::role(SemanticRole::Button).name("Hidden ancestors");
    session.execute(AutomationStep::click(trigger)).unwrap();
    let tree = &session.snapshot().semantics;
    assert!(tree.nodes().any(|node| node.role == SemanticRole::Menu));
    assert!(tree.nodes().any(
        |node| node.name.as_deref() == Some("Hidden ancestors") && node.expanded == Some(true)
    ));
    session
        .execute(AutomationStep::key(KeyEvent::new(
            KeyCode::Esc,
            KeyMods::NONE,
        )))
        .unwrap();
    session
        .execute(AutomationStep::focus(
            Selector::role(SemanticRole::TextBox).name("Jump to page (1–100)"),
        ))
        .unwrap();
    session.execute(AutomationStep::type_text("35")).unwrap();
    session
        .execute(AutomationStep::key(KeyEvent::new(
            KeyCode::Enter,
            KeyMods::NONE,
        )))
        .unwrap();
    assert!(session.snapshot().frame.plain_text().contains("35/100"));
}

#[test]
fn command_hints_drop_shadowed_alternatives_and_recover_after_removal() {
    let registry = CommandRegistry::new();
    registry.register(
        CommandEntry::builder("base")
            .label("Base")
            .shortcuts("ctrl-k, ctrl-j, ctrl-j".parse().unwrap())
            .build(),
    );
    registry.register(
        CommandEntry::builder("chord")
            .label("Chord")
            .shortcut("ctrl-k w".parse().unwrap())
            .build(),
    );
    let button = Button::command(&registry, "base");
    assert_eq!(button.shortcut.as_deref(), Some("Ctrl+J"));
    let repeated = Button::command(&registry, "base");
    assert!(
        std::sync::Arc::ptr_eq(
            button.shortcut.as_ref().unwrap(),
            repeated.shortcut.as_ref().unwrap()
        ),
        "rebuilding the same button should reuse the resolved shortcut label"
    );
    registry.unregister("chord");
    assert_eq!(
        Button::command(&registry, "base").shortcut.as_deref(),
        Some("Ctrl+K / Ctrl+J")
    );
    assert!(Button::command(&registry, "chord").disabled);
}
