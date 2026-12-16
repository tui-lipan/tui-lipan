use std::time::Duration;

use tui_lipan::prelude::*;
use tui_lipan::{
    AutomationOptions, AutomationSession, AutomationStep, FileTreeChangeSource,
    FileTreeDirectoryListing, LogFilterMode, Selector, SemanticRole,
};

struct SearchView(Element);

impl Component for SearchView {
    type Message = ();
    type Properties = ();
    type State = ();

    fn create_state(&self, _: &()) {}

    fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
        Update::none()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone()
    }
}

// Wait for any worker results before checking the rows.
fn filtered(view: impl Into<Element>, steps: impl IntoIterator<Item = AutomationStep>) -> String {
    let mut session = AutomationSession::new(
        SearchView(view.into()),
        AutomationOptions::default().viewport(44, 9),
    )
    .unwrap();
    session.execute_all(steps).unwrap();
    settled_rows(&mut session)
}

fn settled_rows(session: &mut AutomationSession<SearchView>) -> String {
    session
        .wait_for_idle(Duration::from_secs(2), Duration::ZERO)
        .unwrap();
    // The final message can arrive between the last drain and the idle check.
    session.drain_ready().unwrap();
    session.snapshot().frame.plain_text()
}

#[test]
fn explorer_combines_anchors_substring_and_exclusion_in_one_query() {
    let candidates = [
        ("Café.rs", true),
        // The exclusion only rejects a contiguous "test".
        ("cafe_theme_set.rs", true),
        ("decafeteria.rs", false),
        ("cafe.rs.bak", false),
        ("caf-e.rs", false),
        ("cafe_test.rs", false),
    ];
    let tree = FileTree::new("/repo")
        .entry_source(FileTreeEntrySource::provided([
            FileTreeDirectoryListing::new(
                ".",
                candidates.map(|(name, _)| FileTreeEntry::file(name)),
            ),
        ]))
        .change_source(FileTreeChangeSource::Provided(Vec::new()))
        .explorer(true);
    let text = filtered(
        tree,
        [
            AutomationStep::focus(Selector::role(SemanticRole::TextBox)),
            AutomationStep::type_text("^ca 'fe .rs$ !test"),
        ],
    );
    for (name, visible) in candidates {
        assert_eq!(text.contains(name), visible, "{name} in {text}");
    }
}

#[test]
fn log_filter_treats_operators_literally_and_preserves_source_order() {
    use LogFilterMode::{Exact, Fuzzy, Substring};

    let rows = |mode, case_sensitive| {
        let view = LogView::new()
            .entries(["!E.R", "ERR", "prefix !er", "!ER", "!er"].map(LogEntry::info))
            .show_level(false)
            .filter("!ER")
            .filter_mode(mode)
            .case_sensitive(case_sensitive);
        filtered(view, [])
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(Fuzzy, false), ["!E.R", "prefix !er", "!ER", "!er"]);
    assert_eq!(rows(Substring, false), ["prefix !er", "!ER", "!er"]);
    assert_eq!(rows(Exact, false), ["!ER", "!er"]);
    assert_eq!(rows(Exact, true), ["!ER"]);
}

#[test]
fn palette_refinement_revisits_rows_when_a_query_broadens() {
    // All interesting rows are beyond the first asynchronous page.
    for limit in [1, 200] {
        let items = (0..100)
            .map(|i| SearchItem::new(format!("row {i}"), i))
            .chain([
                SearchItem::new("Café", 100),
                SearchItem::new("Second", 101).alias("calendar"),
                SearchItem::new("Third", 102).description("cab"),
            ]);
        let palette = SearchPalette::new()
            .items(items)
            .sync_match_limit(limit)
            .typo_tolerance(true)
            .preserve_item_order(true);
        let mut session = AutomationSession::new(
            SearchView(palette.into()),
            AutomationOptions::default().viewport(44, 9),
        )
        .unwrap();
        session
            .execute(AutomationStep::focus(Selector::role(SemanticRole::TextBox)))
            .unwrap();

        let mut edit = |step| {
            session.execute(step).unwrap();
            let text = settled_rows(&mut session);
            ["Café", "Second", "Third"].map(|name| text.contains(name))
        };
        let backspace = || AutomationStep::key(KeyEvent::new(KeyCode::Backspace, KeyMods::NONE));
        assert_eq!(edit(AutomationStep::type_text("ca")), [true, true, true]);
        assert_eq!(edit(AutomationStep::type_text("l")), [false, true, false]);
        assert_eq!(edit(backspace()), [true, true, true]);
        assert_eq!(edit(backspace()), [true, true, true]);
        assert_eq!(edit(AutomationStep::type_text("xf")), [false; 3]);
        // Four characters enable one typo. An empty "cxf" result cannot
        // rule out "Café" for the longer query.
        assert_eq!(edit(AutomationStep::type_text("e")), [true, false, false]);
    }
}

#[derive(Clone, Copy)]
struct LogColors {
    level: Color,
    hit: Option<Color>,
    theme: Color,
}
struct LogPalette(std::sync::Arc<[LogEntry]>, LogColors);

impl Component for LogPalette {
    type Properties = ();
    type State = LogColors;
    type Message = LogColors;
    fn create_state(&self, _: &()) -> Self::State {
        self.1
    }
    fn update(&mut self, colors: LogColors, ctx: &mut Context<Self>) -> Update {
        ctx.state = colors;
        Update::render()
    }
    fn view(&self, ctx: &Context<Self>) -> Element {
        let mut view = LogView::new()
            .entries_arc(self.0.clone())
            .filter("hit")
            .substring()
            .info_style(Style::new().fg(ctx.state.level));
        if let Some(color) = ctx.state.hit {
            view = view.match_style(Style::new().fg(color));
        }
        ThemeProvider::new(Theme::default().selection(Style::new().fg(ctx.state.theme)))
            .child(view)
            .into()
    }
}

#[test]
fn log_style_updates_match_fresh_mount_with_the_same_entries() {
    use tui_lipan::TestBackend;
    let entries: std::sync::Arc<[LogEntry]> = [LogEntry::info("a hit")].into();
    let mount = |colors| {
        let mut b = TestBackend::new(LogPalette(entries.clone(), colors));
        b.render();
        let start = std::time::Instant::now();
        loop {
            b.pump().unwrap();
            if b.capture_frame().plain_text().contains("a hit") {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::yield_now();
        }
        b
    };
    let mut colors = LogColors {
        level: Color::Red,
        hit: Some(Color::Blue),
        theme: Color::Yellow,
    };
    let mut b = mount(colors);
    for change in 0..4 {
        match change {
            0 => colors.level = Color::Green,
            1 => colors.hit = Some(Color::Magenta),
            2 => colors.hit = None,
            _ => colors.theme = Color::Cyan,
        }
        b.dispatch(colors).unwrap();
        let frame = b.capture_frame();
        let fresh = mount(colors).capture_frame();
        let line = &frame.to_fixed_grid_lines()[0];
        for (text, color) in [
            ("INFO", colors.level),
            ("hit", colors.hit.unwrap_or(colors.theme)),
        ] {
            let x = line.find(text).unwrap() as u16;
            assert_eq!(frame.cell(x, 0), fresh.cell(x, 0));
            assert_eq!(frame.cell(x, 0).fg, color);
        }
    }
}
