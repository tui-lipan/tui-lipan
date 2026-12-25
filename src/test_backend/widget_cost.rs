//! Count work in the mounted tree, including portal content, without wall-clock thresholds.
use std::sync::Arc;
use std::time::Duration;

use super::TestBackend;
use crate::TabsOverflow;
use crate::core::event::{MouseEvent, MouseKind};
use crate::core::node::NodeKind;
use crate::prelude::*;

struct Subject(Element);

impl Component for Subject {
    type Properties = ();
    type State = ();
    type Message = Element;

    fn create_state(&self, _: &()) {}

    fn update(&mut self, next: Element, _: &mut Context<Self>) -> Update {
        self.0 = next;
        Update::full()
    }

    fn view(&self, _: &Context<Self>) -> Element {
        self.0.clone()
    }
}

fn mount(widget: impl Into<Element>, w: u16) -> TestBackend<Subject> {
    TestBackend::new_with_viewport(
        Subject(widget.into()),
        Rect {
            x: 0,
            y: 0,
            w,
            h: 12,
        },
    )
}

fn mounted(backend: &TestBackend<Subject>) -> usize {
    backend.runner.core.tree.iter_with_overlays().count()
}

#[test]
fn collapsed_paths_mount_only_visible_segments_and_refresh_the_leaf() {
    let path = |depth, leaf: &str| {
        Breadcrumb::new()
            .segments(
                std::iter::once("Root")
                    .chain(std::iter::repeat_n("Ancestor", depth))
                    .chain([leaf]),
            )
            .overflow_menu(17)
            .on_select(Callback::new(|_| {}))
    };
    let mut backend = mount(path(3, "Old"), 17);
    assert!(
        backend
            .capture_frame()
            .plain_text()
            .contains("Root / … / Old")
    );
    let short = mounted(&backend);
    backend.dispatch(path(500, "New").into()).unwrap();
    assert!(
        backend
            .capture_frame()
            .plain_text()
            .contains("Root / … / New")
    );
    assert_eq!(mounted(&backend), short);
}

#[test]
fn low_priority_status_items_do_not_mount_in_a_full_lane() {
    let status = |extras| {
        (0..extras).fold(
            StatusBar::new().left_priority(100, Text::new("SAVE")),
            |bar, _| bar.left_priority(1, Button::new("Other")),
        )
    };
    let mut backend = mount(status(1), 6);
    let small = mounted(&backend);
    backend.dispatch(status(100).into()).unwrap();
    assert!(backend.capture_frame().plain_text().contains("SAVE"));
    assert_eq!(mounted(&backend), small);
    assert!(
        !backend
            .runner
            .core
            .tree
            .iter()
            .any(|n| matches!(n.kind, NodeKind::Button(_)))
    );
}

#[test]
fn page_count_does_not_multiply_navigation_controls() {
    let pages = |total, index| {
        let mut state = PaginationState::new(total, 10);
        state.set_page(index);
        PaginationBar::new(state).compact(true)
    };
    let mut backend = mount(pages(20, 0), 40);
    let small = mounted(&backend);
    backend.dispatch(pages(1_000_000, 99_999).into()).unwrap();
    assert!(
        backend
            .capture_frame()
            .plain_text()
            .contains("100000/100000")
    );
    assert_eq!(mounted(&backend), small);
}

#[test]
fn widening_a_badge_reuses_its_focusable_child() {
    let badge = |text| Badge::new(text).child(Button::new("Inbox").key("inbox"));
    let mut backend = mount(badge("9"), 24);
    assert!(backend.focus_key(&"inbox".into()));
    let child = backend.focused().unwrap();
    let before = backend.capture_frame().plain_text();
    backend.dispatch(badge("100+").into()).unwrap();
    let after = backend.capture_frame().plain_text();
    assert!(after.contains("100+") && !after.contains('9'), "{after}");
    assert_eq!(before.find('9').unwrap(), after.find("100+").unwrap() + 3);
    assert_eq!(backend.focused(), Some(child));
}

#[test]
fn a_precision_change_reuses_the_bar_node_and_matches_a_fresh_mount() {
    let bar = |digits| {
        ProgressBar::new(0.1234)
            .show_percentage(true)
            .filled_gradient(ColorGradient::new(Color::Red, Color::Blue))
            .precision(digits)
    };
    let mut backend = mount(bar(0), 30);
    let bar_node = |b: &TestBackend<Subject>| {
        b.runner
            .core
            .tree
            .iter()
            .find(|n| matches!(n.kind, NodeKind::ProgressBar(_)))
            .unwrap()
            .id
    };
    let original = bar_node(&backend);
    assert!(backend.capture_frame().plain_text().contains("12%"));
    backend.dispatch(bar(2)).unwrap();
    let actual = backend.capture_frame();
    assert!(actual.plain_text().contains("12.34%"));
    assert_eq!(actual.cells, mount(bar(2), 30).capture_frame().cells);
    assert_eq!(bar_node(&backend), original);
}

#[test]
fn repeated_modal_cycles_retire_the_previous_overlay_nodes() {
    let mut backend = mount(Text::new("base"), 40);
    let base = mounted(&backend);
    for _ in 0..8 {
        backend
            .dispatch(Modal::new().child(Button::new("close").key("close")).into())
            .unwrap();
        assert!(backend.focus_key(&"close".into()));
        let button = backend.focused().unwrap();
        assert_eq!(backend.runner.core.tree.overlay_roots().len(), 1);
        backend.dispatch(Text::new("base").into()).unwrap();
        assert!(!backend.runner.core.tree.is_valid(button));
        assert_eq!(mounted(&backend), base);
    }
}

const WAIT: Duration = Duration::from_millis(200);

fn assert_one_reveal(mut backend: TestBackend<Subject>, trigger: &str, content: &str) {
    let lines = backend.capture_frame().to_fixed_grid_lines();
    let (x, y) = lines
        .iter()
        .enumerate()
        .find_map(|(y, line)| {
            line.find(trigger)
                .map(|byte| (line[..byte].chars().count() as u16, y as u16))
        })
        .expect("visible trigger");
    for i in 0..16 {
        backend
            .send_mouse(MouseEvent {
                x: x + i % 3,
                y,
                kind: MouseKind::Moved,
                mods: KeyMods::NONE,
            })
            .unwrap();
    }
    assert_eq!(backend.runner.core.deferred_timer_counts(), (0, 1));
    assert!(!backend.capture_frame().plain_text().contains(content));
    backend.advance(WAIT);
    backend.pump().unwrap();
    backend.render();
    let frame = backend.capture_frame().plain_text();
    assert!(frame.contains(content), "{frame}");
    assert_eq!(backend.runner.core.deferred_timer_counts(), (0, 0));
}

#[test]
fn moving_within_a_tooltip_trigger_schedules_one_reveal() {
    let tip = Tooltip::new("Help")
        .delay(WAIT)
        .show_on_focus(false)
        .child(Button::new("Hover"));
    assert_one_reveal(mount(tip, 40), "Hover", "Help");
}

#[test]
fn moving_within_a_submenu_row_schedules_one_reveal() {
    let menu = ContextMenu::new(Text::new("Host"))
        .open(true)
        .anchor(Some((2, 2)))
        .submenu_delay(WAIT)
        .entries([ContextMenuEntry::submenu(
            "copy",
            "Copy",
            [ContextMenuEntry::action("id", "Thread ID")],
        )]);
    assert_one_reveal(mount(menu, 40), "Copy", "Thread ID");
}

#[test]
fn overflow_resizes_keep_the_shared_tab_slice() {
    let tabs: Arc<[Tab]> = (0..100).map(|i| Tab::new(format!("Tab{i}"))).collect();
    let mut backend = mount(
        Tabs::new()
            .tabs_arc(tabs.clone())
            .overflow(TabsOverflow::Ellipsis),
        20,
    );
    for w in [12, 80, 14] {
        backend.set_viewport(Rect {
            w,
            ..backend.viewport()
        });
        backend.render();
        backend.capture_frame();
        let tree = &backend.runner.core.tree;
        let NodeKind::Tabs(node) = &tree.node(tree.root).kind else {
            panic!("tabs expected")
        };
        assert!(Arc::ptr_eq(&tabs, &node.tabs));
    }
}

#[test]
fn restacking_does_not_accumulate_dismissed_toasts() {
    let mut backend = mount(Text::new("base"), 40);
    let toasts = backend.runner.core.ctx.toast();
    let toast = |message| {
        Toast::new(message)
            .duration(30.0)
            .restack(TransitionConfig::default())
    };
    let settle = |b: &mut TestBackend<Subject>| {
        b.render();
        b.advance(Duration::from_secs(1));
    };
    toasts.push(toast("First"));
    settle(&mut backend);
    let single = mounted(&backend);
    for _ in 0..4 {
        let id = toasts.push(toast("Second"));
        settle(&mut backend);
        assert!(mounted(&backend) > single);
        toasts.dismiss(id);
        settle(&mut backend);
        assert_eq!(mounted(&backend), single);
        let frame = backend.capture_frame().plain_text();
        assert!(frame.contains("First") && !frame.contains("Second"));
    }
}
