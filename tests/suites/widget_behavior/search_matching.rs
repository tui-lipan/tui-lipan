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

// Both filters run on workers. Wait for their results before checking the rows.
fn filtered(view: impl Into<Element>, steps: impl IntoIterator<Item = AutomationStep>) -> String {
    let mut session = AutomationSession::new(
        SearchView(view.into()),
        AutomationOptions::default().viewport(44, 9),
    )
    .unwrap();
    session.execute_all(steps).unwrap();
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
