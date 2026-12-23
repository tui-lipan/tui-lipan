//! The caret in text the user can read but not edit: where it goes, what it leaves to the app,
//! and that nothing it does changes the text.

use std::cell::RefCell;
use std::rc::Rc;

use tui_lipan::core::event::{MouseButton, MouseKind};
use tui_lipan::prelude::*;
use tui_lipan::{ClipboardError, ClipboardProvider, KeyDispatchPolicy, TestBackend};

const TARGET: &str = "text";

#[derive(Clone)]
enum Msg {
    Caret(usize, Option<usize>),
    Scrolled(usize),
    Taken(&'static str),
    Changed(String),
}

#[derive(Default)]
struct State {
    text: String,
    /// What the app does besides showing the text.
    case: &'static str,
    offset: usize,
    app_caret: usize,
    carets: Vec<(usize, Option<usize>)>,
    taken: Vec<&'static str>,
    edited: bool,
}

struct Reader {
    text: String,
    case: &'static str,
    view: fn(&Context<Reader>) -> Element,
}

impl Component for Reader {
    type Properties = ();
    type State = State;
    type Message = Msg;

    fn create_state(&self, _: &()) -> State {
        State {
            text: self.text.clone(),
            case: self.case,
            ..State::default()
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        if self.case == "command" {
            ctx.register_command(
                tui_lipan::CommandEntry::builder("next")
                    .label("Next")
                    .shortcut("down".parse().unwrap())
                    .handler(ctx.link().callback(|_| Msg::Taken("command")))
                    .build(),
            );
        }
        Update::none()
    }

    fn on_key(&mut self, key: KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        if ctx.state.case == "component" && key.code == KeyCode::Down {
            ctx.state.taken.push("component");
            return KeyUpdate::handled(Update::none());
        }
        KeyUpdate::unhandled(Update::none())
    }

    fn update(&mut self, msg: Msg, ctx: &mut Context<Self>) -> Update {
        match msg {
            Msg::Caret(cursor, anchor) => ctx.state.carets.push((cursor, anchor)),
            Msg::Scrolled(offset) => ctx.state.offset = offset,
            Msg::Taken(by) => ctx.state.taken.push(by),
            Msg::Changed(text) => ctx.state.edited |= text != ctx.state.text,
        }
        Update::full()
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        (self.view)(ctx)
    }
}

fn area(ctx: &Context<Reader>) -> TextArea {
    TextArea::new(ctx.state.text.as_str())
        .read_only(true)
        .border(false)
        .scrollbar(false)
        .on_editor_state_change(
            ctx.link()
                .callback(|e: tui_lipan::TextAreaStateChangeEvent| Msg::Caret(e.cursor, e.anchor)),
        )
}

fn numbered(count: usize) -> String {
    let rows: Vec<String> = (0..count).map(|row| format!("row {row}")).collect();
    rows.join("\n")
}

fn open_in(
    app: App,
    (w, h): (u16, u16),
    text: impl Into<String>,
    case: &'static str,
    view: fn(&Context<Reader>) -> Element,
) -> TestBackend<Reader> {
    let reader = Reader {
        text: text.into(),
        case,
        view,
    };
    let mut app =
        TestBackend::new_with_app_and_viewport(app, reader, (), Rect { x: 0, y: 0, w, h });
    app.render();
    assert!(app.focus_key(&TARGET.into()));
    app.render();
    app
}

fn open(
    size: (u16, u16),
    text: impl Into<String>,
    view: fn(&Context<Reader>) -> Element,
) -> TestBackend<Reader> {
    open_in(app(&Rc::default()), size, text, "", view)
}

fn press(app: &mut TestBackend<Reader>, code: KeyCode, mods: KeyMods) -> bool {
    let handled = app.send_key(KeyEvent::new(code, mods)).unwrap();
    app.render();
    handled
}

fn keys(app: &mut TestBackend<Reader>, code: KeyCode, count: usize) {
    for _ in 0..count {
        press(app, code, KeyMods::NONE);
    }
}

fn screen(app: &TestBackend<Reader>) -> Vec<String> {
    app.capture_frame()
        .plain_text()
        .lines()
        .map(|row| row.trim_end().to_owned())
        .collect()
}

/// The cell the caret is drawn in.
fn caret(app: &TestBackend<Reader>) -> Option<(u16, u16)> {
    let cursor = app.capture_frame().cursor?;
    cursor.visible.then_some((cursor.x, cursor.y))
}

fn wheel(app: &mut TestBackend<Reader>, x: u16, kind: MouseKind) {
    app.send_mouse(MouseEvent {
        x,
        y: 1,
        kind,
        mods: KeyMods::NONE,
    })
    .unwrap();
    app.render();
}

/// An app whose copies stay in the test.
fn app(copied: &Rc<RefCell<Vec<String>>>) -> App {
    App::new()
        .clipboard_provider(Clipboard(copied.clone()))
        .clipboard_config(ClipboardConfig {
            enable_osc52: false,
            ..ClipboardConfig::default()
        })
}

struct Clipboard(Rc<RefCell<Vec<String>>>);

impl ClipboardProvider for Clipboard {
    fn read_clipboard_text(&mut self) -> std::result::Result<String, ClipboardError> {
        Ok("pasted".into())
    }

    fn write_clipboard_text(&mut self, text: &str) -> std::result::Result<(), ClipboardError> {
        self.0.borrow_mut().push(text.into());
        Ok(())
    }
}

#[test]
fn navigation_keys_move_and_select_and_no_key_edits() {
    const TEXT: &str = "one two\nthree four\nfive";
    let copied = Rc::new(RefCell::new(Vec::new()));
    let mut app = open_in(app(&copied), (20, 5), TEXT, "", |ctx| {
        // Every editing feature is on, and the app would take the edits.
        area(ctx)
            .on_change(
                ctx.link()
                    .callback(|e: TextAreaEvent| Msg::Changed(e.value.to_string())),
            )
            .cursor(0)
            .vim_motions(true)
            .insert_tab(true)
            .indent_selection(true)
            .line_comment("//")
            .key(TARGET)
    });
    assert_eq!(caret(&app), None, "focus alone draws no caret");

    let (none, shift, ctrl) = (KeyMods::NONE, KeyMods::SHIFT, KeyMods::CTRL);
    let both = KeyMods {
        shift: true,
        ..KeyMods::CTRL
    };
    for (code, mods, cursor, anchor) in [
        (KeyCode::Right, none, 1, None),
        (KeyCode::Down, none, 9, None),
        (KeyCode::End, none, 18, None),
        (KeyCode::Down, none, 23, None),
        // The column a vertical move left from is kept past the shorter row.
        (KeyCode::Up, none, 18, None),
        (KeyCode::Left, ctrl, 14, None),
        (KeyCode::Left, none, 13, None),
        (KeyCode::Home, none, 8, None),
        (KeyCode::Char('k'), none, 0, None),
        (KeyCode::Char('j'), none, 8, None),
        (KeyCode::Right, both, 13, Some(8)),
        (KeyCode::Down, shift, 23, Some(8)),
        (KeyCode::Up, shift, 13, Some(8)),
        (KeyCode::Home, shift, 8, None),
        (KeyCode::End, shift, 18, Some(8)),
    ] {
        assert!(press(&mut app, code, mods), "{code:?} {mods:?}");
        assert_eq!(
            app.state().carets.last(),
            Some(&(cursor, anchor)),
            "{code:?} {mods:?}"
        );
        // As in an editable area, a selection stands in for the caret.
        assert_eq!(caret(&app).is_some(), anchor.is_none(), "{code:?} {mods:?}");
    }

    press(&mut app, KeyCode::Char('c'), ctrl);
    assert_eq!(*copied.borrow(), ["three four"]);

    let moves = app.state().carets.len();
    for (code, mods) in [
        (KeyCode::Char('x'), none),
        (KeyCode::Char('x'), ctrl),
        (KeyCode::Char('v'), ctrl),
        (KeyCode::Char('z'), ctrl),
        (KeyCode::Char('y'), ctrl),
        (KeyCode::Char('/'), ctrl),
        (KeyCode::Char('u'), ctrl),
        (KeyCode::Char('w'), ctrl),
        (KeyCode::Char('d'), none),
        (KeyCode::Backspace, none),
        (KeyCode::Delete, none),
        (KeyCode::Enter, none),
        (KeyCode::Tab, none),
        (KeyCode::BackTab, shift),
    ] {
        press(&mut app, code, mods);
    }
    app.send_paste("pasted").unwrap();
    app.send_text("typed").unwrap();
    app.render();
    assert!(!app.state().edited);
    assert_eq!(app.state().carets.len(), moves);
    assert_eq!(screen(&app)[..3], ["one two", "three four", "five"]);
}

#[test]
fn the_view_follows_the_caret_and_the_wheel_leaves_it_behind() {
    let mut app = open((12, 5), numbered(40), |ctx| area(ctx).key(TARGET));
    wheel(&mut app, 0, MouseKind::ScrollDown);
    wheel(&mut app, 0, MouseKind::ScrollUp);
    assert_eq!(caret(&app), None, "scrolling draws no caret");

    keys(&mut app, KeyCode::Down, 20);
    assert!(screen(&app).contains(&"row 20".to_owned()));
    let (_, y) = caret(&app).unwrap();
    assert_eq!(screen(&app)[y as usize], "row 20");

    for _ in 0..10 {
        wheel(&mut app, 0, MouseKind::ScrollDown);
    }
    app.dispatch(Msg::Taken("render")).unwrap();
    app.render();
    let scrolled = screen(&app);
    assert!(!scrolled.contains(&"row 20".to_owned()), "{scrolled:?}");
    assert_eq!(caret(&app), None);

    // Reading goes on from the rows on screen. Extending a selection needs the caret itself.
    press(&mut app, KeyCode::Down, KeyMods::NONE);
    let (_, y) = caret(&app).unwrap();
    assert_eq!(screen(&app)[y as usize], scrolled[1]);

    press(&mut app, KeyCode::PageUp, KeyMods::NONE);
    let (_, y) = caret(&app).unwrap();
    let row = |text: &str| text.strip_prefix("row ").unwrap().parse::<usize>().unwrap();
    assert_eq!(row(&screen(&app)[y as usize]), row(&scrolled[1]) - 4);

    let before = screen(&app);
    press(&mut app, KeyCode::Char('a'), KeyMods::CTRL);
    assert_eq!(
        app.state().carets.last(),
        Some(&(numbered(40).len(), Some(0)))
    );
    assert_eq!(screen(&app), before, "selecting everything does not scroll");
}

#[test]
fn a_long_unwrapped_line_scrolls_sideways_and_its_end_stays_on_screen() {
    let mut app = open((10, 3), "0123456789abcdef\nx", |ctx| {
        area(ctx).wrap(false).key(TARGET)
    });
    press(&mut app, KeyCode::End, KeyMods::NONE);
    assert_eq!(screen(&app)[0], "6789abcdef");
    assert_eq!(caret(&app), Some((9, 0)));
    press(&mut app, KeyCode::Home, KeyMods::NONE);
    assert_eq!(screen(&app)[0], "0123456789");
    assert_eq!(caret(&app), Some((0, 0)));
}

#[test]
fn a_key_the_app_handles_never_moves_the_caret() {
    fn view(ctx: &Context<Reader>) -> Element {
        let taken = |by: &'static str| {
            let link = ctx.link().clone();
            KeyHandler::new(move |key: KeyEvent| {
                let down = key.code == KeyCode::Down;
                if down {
                    link.send(Msg::Taken(by));
                }
                down
            })
        };
        let area = match ctx.state.case {
            "on_key" => area(ctx).on_key(taken("on_key")),
            "interceptor" => area(ctx).key_interceptor(taken("interceptor")),
            "disabled" => area(ctx).disabled(true),
            _ => area(ctx),
        };
        area.key(TARGET)
    }
    for policy in [
        KeyDispatchPolicy::WidgetFirst,
        KeyDispatchPolicy::AppCommandsFirst,
    ] {
        for case in ["on_key", "interceptor", "component", "command"] {
            let app = App::new().key_dispatch_policy(policy);
            let mut app = open_in(app, (12, 5), numbered(9), case, view);
            assert!(press(&mut app, KeyCode::Down, KeyMods::NONE), "{case}");
            assert_eq!(app.state().taken, [case], "{policy:?}");
            assert!(app.state().carets.is_empty(), "{case} {policy:?}");
            press(&mut app, KeyCode::Right, KeyMods::NONE);
            assert_eq!(app.state().carets, [(1, None)], "{case} {policy:?}");
        }
    }
}

#[test]
fn full_height_text_scrolls_the_view_around_it_and_then_gives_the_key_back() {
    let mut app = open((14, 6), numbered(12), |ctx| {
        ScrollView::new()
            .border(false)
            .child(Text::new("above"))
            .child(area(ctx).height(Length::Auto).key(TARGET))
            .child(Text::new(numbered(12).replace("row", "below")))
            .into()
    });
    for row in 1..12 {
        press(&mut app, KeyCode::Down, KeyMods::NONE);
        let (_, y) = caret(&app).unwrap_or_else(|| panic!("row {row}: {:?}", screen(&app)));
        assert!(screen(&app)[y as usize].starts_with(&format!("row {row}")));
    }
    // The last row's end is the end of the text. The next key scrolls the view.
    press(&mut app, KeyCode::Down, KeyMods::NONE);
    let moves = app.state().carets.len();
    let before = screen(&app);
    assert!(press(&mut app, KeyCode::Down, KeyMods::NONE));
    assert_eq!(app.state().carets.len(), moves);
    assert_ne!(screen(&app), before);

    keys(&mut app, KeyCode::PageUp, 6);
    assert_eq!(screen(&app)[0], "above", "{:?}", screen(&app));

    // Keys that arrive before the next layout move the caret one row each.
    let from = app.state().carets.len();
    for _ in 0..8 {
        app.send_key(KeyEvent::new(KeyCode::Down, KeyMods::NONE))
            .unwrap();
    }
    app.render();
    assert_eq!(app.state().carets.len(), from + 8);
    let (_, y) = caret(&app).unwrap();
    assert!(screen(&app)[y as usize].starts_with("row 8"));
}

#[test]
fn text_on_a_canvas_pans_to_its_caret() {
    let mut app = open((9, 5), numbered(12), |ctx| {
        PanView::new()
            .child(
                area(ctx)
                    .width(Length::Px(20))
                    .height(Length::Px(12))
                    .key(TARGET),
            )
            .into()
    });
    for row in 1..12 {
        press(&mut app, KeyCode::Down, KeyMods::NONE);
        let (_, y) = caret(&app).unwrap_or_else(|| panic!("row {row}: {:?}", screen(&app)));
        let text = &screen(&app)[y as usize];
        assert!(text.starts_with(&format!("row {row}")), "{text:?}");
    }
}

#[test]
fn the_caret_outlives_renders_and_keeps_its_place_in_changed_text() {
    fn controlled(ctx: &Context<Reader>) -> Element {
        area(ctx).cursor(ctx.state.app_caret).key(TARGET)
    }
    for (name, view) in [
        (
            "own",
            (|ctx| area(ctx).key(TARGET)) as fn(&Context<Reader>) -> Element,
        ),
        ("controlled", controlled),
    ] {
        let mut app = open((12, 5), numbered(30), view);
        keys(&mut app, KeyCode::Down, 10);
        app.dispatch(Msg::Taken("render")).unwrap();
        app.render();
        let row_at_caret = |app: &TestBackend<Reader>| {
            let (_, y) = caret(app).unwrap_or_else(|| panic!("{name}: {:?}", screen(app)));
            screen(app)[y as usize].clone()
        };
        assert_eq!(row_at_caret(&app), "row 10", "{name}");

        // Lines that arrive above or below leave the caret on its own line.
        app.state_mut().text = format!("new\n{}", numbered(30));
        app.render();
        app.state_mut().text = format!("new\n{}", numbered(40));
        app.render();
        press(&mut app, KeyCode::Right, KeyMods::NONE);
        assert_eq!(row_at_caret(&app), "row 10", "{name}");

        // Shorter text clamps it.
        app.state_mut().text = "new\nré".into();
        app.render();
        press(&mut app, KeyCode::Left, KeyMods::NONE);
        assert_eq!(row_at_caret(&app), "ré", "{name}");
    }

    // The app's own caret still wins whenever it changes.
    let mut app = open((12, 5), numbered(30), controlled);
    keys(&mut app, KeyCode::Down, 3);
    app.state_mut().app_caret = numbered(30).len();
    app.render();
    assert!(screen(&app).contains(&"row 29".to_owned()));

    // A caret at the end of a log stays at the end as lines arrive.
    let mut app = open((12, 5), numbered(8), |ctx| area(ctx).key(TARGET));
    keys(&mut app, KeyCode::Down, 9);
    app.state_mut().text = numbered(20);
    app.render();
    assert_eq!(caret(&app), Some((6, 4)));
    assert_eq!(screen(&app)[4], "row 19");
}

#[test]
fn a_mouse_selection_is_where_the_keyboard_goes_on() {
    let mut app = open((12, 5), numbered(30), |ctx| area(ctx).key(TARGET));
    let left = MouseButton::Left;
    for (x, kind) in [
        (0, MouseKind::Down(left)),
        (3, MouseKind::Drag(left)),
        (3, MouseKind::Up(left)),
    ] {
        wheel(&mut app, x, kind);
    }
    assert_eq!(app.state().carets.last(), Some(&(9, Some(6))));
    press(&mut app, KeyCode::Right, KeyMods::SHIFT);
    assert_eq!(app.state().carets.last(), Some(&(10, Some(6))));
    assert_eq!(screen(&app)[0], "row 0", "a click does not scroll");
}

#[cfg(feature = "diff-view")]
mod diff {
    use super::*;
    use tui_lipan::{DiffScrollEvent, DiffView, DiffViewMode};

    fn split(ctx: &Context<Reader>, wrap: bool) -> Element {
        let after = ctx
            .state
            .text
            .replace("row 3\n", "row 3 is much longer now\n");
        DiffView::with_content(ctx.state.text.as_str(), after)
            .mode(DiffViewMode::Split)
            .context_lines(100)
            .wrap(wrap)
            .scroll_offset(ctx.state.offset)
            .on_scroll(
                ctx.link()
                    .callback(|e: DiffScrollEvent| Msg::Scrolled(e.scroll.offset)),
            )
            .into()
    }

    fn open_split(view: fn(&Context<Reader>) -> Element) -> TestBackend<Reader> {
        let reader = Reader {
            text: numbered(30),
            case: "",
            view,
        };
        let viewport = Rect {
            x: 0,
            y: 0,
            w: 44,
            h: 10,
        };
        let mut app = TestBackend::new_with_viewport(reader, viewport);
        app.render();
        app.focus_next();
        app.render();
        app
    }

    /// The left and right halves of the row the caret is on.
    fn halves(app: &TestBackend<Reader>) -> (String, String) {
        let (_, y) = caret(app).unwrap_or_else(|| panic!("{:?}", screen(app)));
        let row: Vec<char> = screen(app)[y as usize].chars().collect();
        let (left, right) = row.split_at(22.min(row.len()));
        (left.iter().collect(), right.iter().collect())
    }

    #[test]
    fn split_panes_stay_level_as_the_caret_scrolls_them() {
        let mut app = open_split(|ctx| split(ctx, false));
        keys(&mut app, KeyCode::Down, 20);
        let (left, right) = halves(&app);
        assert!(left.contains("row 20"), "{left:?}");
        assert!(right.contains("row 20"), "{right:?}");
        assert!(app.state().offset > 0);
    }

    #[test]
    fn the_caret_steps_over_the_blank_rows_that_level_wrapped_panes() {
        let mut app = open_split(|ctx| split(ctx, true));
        keys(&mut app, KeyCode::Down, 3);
        press(&mut app, KeyCode::End, KeyMods::NONE);
        assert!(halves(&app).0.contains("row 3"), "{:?}", screen(&app));
        press(&mut app, KeyCode::Down, KeyMods::NONE);
        let (left, right) = halves(&app);
        assert!(left.contains("row 4"), "{left:?}");
        assert!(right.contains("row 4"), "{:?}", screen(&app));
        press(&mut app, KeyCode::Up, KeyMods::NONE);
        assert!(halves(&app).0.contains("row 3"), "{:?}", screen(&app));
    }
}

#[test]
fn assistive_tools_see_the_caret_and_can_place_it() {
    use tui_lipan::SemanticTextPosition;
    use tui_lipan::host::{
        HostEvent, HostProfile, HostSemanticAction, HostSemanticActionKind, HostedApp, PixelSize,
        PresentOutcome, Wait,
    };

    let reader = Reader {
        text: numbered(30),
        case: "",
        view: |ctx| area(ctx).key(TARGET),
    };
    let cell = PixelSize {
        width: 10,
        height: 20,
    };
    let app = App::new().focus_policy(FocusPolicy::Auto);
    let mut app = HostedApp::new(app, reader, (), HostProfile::new(12, 5, cell), ()).unwrap();
    let mut rows = Vec::new();
    let mut pump = |app: &mut HostedApp<Reader>| -> Vec<String> {
        while app.advance().unwrap() == Wait::Now {
            if let Some(frame) = app.frame().unwrap() {
                let generation = frame.generation;
                rows = frame.surfaces[0]
                    .cells
                    .rows()
                    .map(|row| row.map(|cell| cell.symbol()).collect())
                    .collect();
                app.presented(generation, PresentOutcome::Presented);
            }
        }
        rows.clone()
    };
    pump(&mut app);
    let positions = |app: &HostedApp<Reader>| {
        let tree = app.semantics();
        let node = tree.nodes().find(|n| n.text.is_some()).unwrap();
        let text = node.text.as_ref().unwrap();
        assert!(text.read_only);
        let at = |p: Option<SemanticTextPosition>| p.map(|p| (p.line, p.character));
        (node.id, at(text.caret), at(text.selection_anchor))
    };
    let place = |app: &mut HostedApp<Reader>, anchor, focus| {
        let id = positions(app).0;
        app.dispatch(HostEvent::SemanticAction(HostSemanticAction::new(
            id,
            HostSemanticActionKind::SetTextSelection { anchor, focus },
        )));
    };

    place(&mut app, 6, 6);
    app.dispatch(HostEvent::Key(KeyEvent::new(
        KeyCode::Right,
        KeyMods::SHIFT,
    )));
    pump(&mut app);
    let (_, caret, anchor) = positions(&app);
    assert_eq!((caret, anchor), (Some((1, 1)), Some((1, 0))));

    let end = numbered(30).chars().count();
    place(&mut app, end, end);
    let rows = pump(&mut app);
    assert_eq!(positions(&app).1, Some((29, 6)));
    assert!(rows.iter().any(|row| row.starts_with("row 29")), "{rows:?}");
}
