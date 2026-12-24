//! Rebind interaction state to the new process's mounted tree before the first draw.
//! No arena ids, text, callbacks, drags or pending input cross that boundary.

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::AppRunner;
use super::render_service::RENDER_STABILITY_MAX_PASSES;
use crate::core::component::Component;
use crate::core::node::{Node, NodeId, NodeKind, NodeTree};
use crate::layout::tag::tag_of_node;

#[derive(Default, Deserialize, Serialize)]
struct Interaction {
    focus: Option<Focus>,
    scroll: BTreeMap<String, Scroll>,
}

#[derive(Default, Serialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
enum FocusOutcome {
    #[default]
    None,
    Restored,
    Missing,
    Incompatible,
    Invalid,
}

#[derive(Default, Serialize)]
pub(super) struct InteractionReport {
    focus: FocusOutcome,
    scroll_restored: usize,
    scroll_missing: usize,
    scroll_incompatible: usize,
}

#[derive(Deserialize, Serialize)]
struct Focus {
    key: String,
    widget: String,
}

#[derive(Deserialize, Serialize)]
enum Scroll {
    View { x: usize, y: usize },
    List(Rows),
    Table(Rows),
    Document { x: usize, y: usize },
    TextArea { x: Option<usize>, y: Option<usize> },
}

/// The selected row is a guard, never a request to change selection. The
/// application may have deliberately chosen a different row in the new build.
#[derive(Deserialize, Serialize)]
struct Rows {
    selected: Option<usize>,
    offset: usize,
    pinned: bool,
}

// Non-focusable keys are only sibling-scoped. Skip ambiguous keys on both
// sides of the handoff. Overlay nodes can appear twice with the same id.
fn unique_keys(tree: &NodeTree) -> FxHashMap<String, Option<NodeId>> {
    let mut keys = FxHashMap::default();
    for node in tree.iter_with_overlays() {
        if let Some(key) = &node.key
            && !node.inert
        {
            keys.entry(key.to_string())
                .and_modify(|id| {
                    if *id != Some(node.id) {
                        *id = None;
                    }
                })
                .or_insert(Some(node.id));
        }
    }
    keys
}

impl<C: Component> AppRunner<C> {
    pub(super) fn save_reload_interaction(&self) -> Value {
        let tree = &self.core.tree;
        let mut state = Interaction::default();
        for (key, id) in unique_keys(tree) {
            let Some(id) = id else { continue };
            let node = tree.node(id);
            if Some(id) == self.focus.focused && node.is_focusable() {
                state.focus = Some(Focus {
                    key: key.clone(),
                    widget: format!("{:?}", tag_of_node(node)),
                });
            }
            if let Some(scroll) = Scroll::capture(node) {
                state.scroll.insert(key, scroll);
            }
        }
        serde_json::to_value(state).unwrap_or_default()
    }

    pub(super) fn restore_reload_interaction(&mut self, state: Value) -> InteractionReport {
        let mut report = InteractionReport::default();
        let Ok(mut state) = serde_json::from_value::<Interaction>(state) else {
            report.focus = FocusOutcome::Invalid;
            return report;
        };
        let mut keys = unique_keys(&self.core.tree);
        // Scrolling can materialize another keyed scroller or the focused
        // widget. Resolve those against the new window, with a bounded cost.
        for _ in 0..RENDER_STABILITY_MAX_PASSES {
            let mut moved_window = false;
            state.scroll.retain(|key, scroll| {
                let Some(id) = keys.get(key) else { return true };
                if let Some(moved) = id.and_then(|id| scroll.apply(self.core.tree.node_mut(id))) {
                    report.scroll_restored += 1;
                    moved_window |= moved;
                } else {
                    report.scroll_incompatible += 1;
                }
                false
            });
            if !moved_window || (state.scroll.is_empty() && state.focus.is_none()) {
                break;
            }
            self.core.render_element(
                self.last_bounds,
                self.focus.focused,
                self.focus.focused_key.as_ref(),
                self.mouse.hovered,
            );
            keys = unique_keys(&self.core.tree);
        }

        report.scroll_missing = state.scroll.len();
        let tree = &self.core.tree;
        if let Some(focus) = state.focus {
            report.focus = match keys.get(&focus.key) {
                None => FocusOutcome::Missing,
                Some(&Some(id))
                    if tree.node(id).is_focusable()
                        && format!("{:?}", tag_of_node(tree.node(id))) == focus.widget
                        && tree
                            .top_capturing_overlay()
                            .is_none_or(|root| tree.is_descendant(root.id, id)) =>
                {
                    self.set_focus(id);
                    FocusOutcome::Restored
                }
                _ => FocusOutcome::Incompatible,
            };
        }
        report
    }
}

impl Scroll {
    fn capture(node: &Node) -> Option<Self> {
        match &node.kind {
            NodeKind::ScrollView(view) if view.offset != 0 || view.h_offset != 0 => {
                Some(Self::View {
                    x: view.h_offset,
                    y: view.offset,
                })
            }
            NodeKind::List(list) if list.offset != 0 || list.scroll_override.is_some() => {
                Some(Self::List(Rows {
                    selected: list.selected,
                    offset: list.offset,
                    pinned: list.scroll_override.is_some(),
                }))
            }
            NodeKind::Table(table) if table.offset != 0 || table.scroll_override.is_some() => {
                Some(Self::Table(Rows {
                    selected: table.selected,
                    offset: table.offset,
                    pinned: table.scroll_override.is_some(),
                }))
            }
            NodeKind::DocumentView(doc) if doc.scroll_offset != 0 || doc.h_scroll_offset != 0 => {
                Some(Self::Document {
                    x: doc.h_scroll_offset,
                    y: doc.scroll_offset,
                })
            }
            // Only transfer deliberate scrolling. A caret-following editor
            // needs to follow the new cursor, even when the file changed.
            NodeKind::TextArea(area)
                if area.scroll_override.is_some() || area.h_scroll_override.is_some() =>
            {
                Some(Self::TextArea {
                    x: area.h_scroll_override,
                    y: area.scroll_override,
                })
            }
            _ => None,
        }
    }

    /// Seed the next reconciliation without synthesizing input callbacks.
    /// For compatible targets, return whether a virtualized child window may have changed.
    fn apply(&self, node: &mut Node) -> Option<bool> {
        match (self, &mut node.kind) {
            (Self::View { x, y }, NodeKind::ScrollView(view)) => {
                let horizontal = view.horizontal_reveal_range.is_none();
                let vertical = view.element_offset.is_none()
                    && view.scroll_target.is_none()
                    && view.element_scroll_request.is_none();
                if horizontal {
                    view.h_offset = (*x).min(view.h_max_offset);
                }
                if vertical {
                    let offset = (*y).min(view.max_offset);
                    if offset != view.offset {
                        view.offset = offset;
                        view.scroll_override = Some(offset);
                        view.scroll_handler_dirty = true;
                        return Some(true);
                    }
                }
                // A controlled view can override both saved axes.
                if (!horizontal || *x == 0) && (!vertical || *y == 0) {
                    return None;
                }
            }
            (Self::List(rows), NodeKind::List(list)) if list.selected == rows.selected => {
                let height = node.rect.inner(list.border, list.padding).h;
                list.offset = crate::widgets::list::utils::clamp_bottom_glued_offset_for_items(
                    rows.offset,
                    &list.items,
                    usize::from(height),
                    list.show_scroll_indicators,
                );
                list.scroll_override = rows.pinned.then_some(list.offset);
            }
            (Self::Table(rows), NodeKind::Table(table)) if table.selected == rows.selected => {
                table.offset = rows
                    .offset
                    .min(table.max_offset(table.body_rect(node.rect).h));
                table.scroll_override = rows.pinned.then_some(table.offset);
            }
            // These widgets clamp overrides and give controlled offsets and
            // line targets precedence when they reconcile.
            (Self::Document { x, y }, NodeKind::DocumentView(doc)) => {
                doc.scroll_override = Some(*y);
                doc.h_scroll_override = Some(*x);
            }
            (Self::TextArea { x, y }, NodeKind::TextArea(area)) => {
                area.scroll_override = *y;
                area.h_scroll_override = *x;
            }
            _ => return None,
        }
        Some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestBackend;
    use crate::core::event::MouseKind;
    use crate::prelude::*;

    const BOUNDS: Rect = Rect {
        x: 0,
        y: 0,
        w: 40,
        h: 6,
    };

    struct Screen(fn() -> Element);

    impl Component for Screen {
        type Properties = ();
        type State = ();
        type Message = ();
        fn create_state(&self, _: &()) {}
        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }
        fn view(&self, _: &Context<Self>) -> Element {
            (self.0)()
        }
    }

    fn scrolled(view: fn() -> Element) -> TestBackend<Screen> {
        let mut app = TestBackend::new_with_app_and_viewport(
            App::new().scroll_wheel_multiplier(12),
            Screen(view),
            (),
            BOUNDS,
        );
        assert!(
            app.send_mouse(MouseEvent {
                x: 1,
                y: 1,
                kind: MouseKind::ScrollDown,
                mods: KeyMods::NONE,
            })
            .unwrap()
        );
        app
    }

    fn reloaded(state: Value, view: fn() -> Element) -> AppRunner<Screen> {
        reloaded_with_report(state, view).0
    }

    fn reloaded_with_report(
        state: Value,
        view: fn() -> Element,
    ) -> (AppRunner<Screen>, InteractionReport) {
        let mut runner = AppRunner::new(
            App::new().mouse(false).focus_policy(FocusPolicy::Auto),
            Screen(view),
            (),
        );
        runner.mount(BOUNDS);
        let report = runner.restore_reload_interaction(state);
        let mut terminal = crate::backend::create_test_terminal(BOUNDS.w, BOUNDS.h).unwrap();
        runner.render(&mut terminal).unwrap();
        (runner, report)
    }

    fn buttons() -> Element {
        ScrollView::new()
            .children((0..100).map(|i| Button::new(format!("row-{i}")).key(format!("button-{i}"))))
            .key("scroller")
    }

    #[test]
    fn first_frame_restores_focus_inside_the_scrolled_window() {
        let mut old = scrolled(buttons);
        assert!(old.focus_key(&"button-13".into()));
        let state = old.runner.save_reload_interaction();
        let (new, report) = reloaded_with_report(state.clone(), buttons);
        assert_eq!(report.focus, FocusOutcome::Restored);
        assert_eq!(report.scroll_restored, 1);
        assert_eq!(
            new.focus.focused_key.as_ref().map(AsRef::as_ref),
            Some("button-13")
        );
        assert_eq!(
            old.capture_frame().plain_text(),
            new.capture_off_screen(BOUNDS).plain_text()
        );

        let (controlled, report) = reloaded_with_report(state, || {
            ScrollView::new()
                .offset(2)
                .children((0..100).map(|i| Text::new(format!("row-{i}")).into()))
                .key("scroller")
        });
        assert_eq!(report.focus, FocusOutcome::Missing);
        assert_eq!(report.scroll_incompatible, 1);
        assert!(
            controlled
                .capture_off_screen(BOUNDS)
                .plain_text()
                .contains("row-2")
        );
    }

    #[test]
    fn restored_viewport_obeys_new_row_count_and_selection() {
        fn list(count: usize) -> List {
            List::new().items((0..count).map(|i| ListItem::new(format!("row-{i}"))))
        }
        let old = scrolled(|| list(50).key("list"));
        let saved = old.runner.save_reload_interaction();
        let shorter = reloaded(saved.clone(), || list(9).key("list"));
        let visible = shorter.capture_off_screen(BOUNDS).plain_text();
        assert!(
            visible.contains("row-8") && !visible.contains("row-0"),
            "{visible}"
        );
        let changed = reloaded(saved, || list(50).selected(2).key("list"));
        assert!(
            changed
                .capture_off_screen(BOUNDS)
                .plain_text()
                .contains("row-2")
        );

        let table = || {
            Table::new()
                .rows((0..50).map(|i| TableRow::new([format!("row-{i}")])))
                .widths([ColumnWidth::Fill(1)])
                .key("table")
        };
        let old = scrolled(table);
        let new = reloaded(old.runner.save_reload_interaction(), table);
        assert_eq!(
            old.capture_frame().plain_text(),
            new.capture_off_screen(BOUNDS).plain_text()
        );
    }

    #[test]
    fn text_windows_restore_scroll_without_copying_text() {
        fn lines() -> String {
            (0..100)
                .map(|i| format!("sensitive-{i}"))
                .collect::<Vec<_>>()
                .join("\n")
        }
        let text_views: [fn() -> Element; 2] = [
            || DocumentView::new(lines()).key("doc"),
            || TextArea::new(lines()).key("editor"),
        ];
        for view in text_views {
            let old = scrolled(view);
            let state = old.runner.save_reload_interaction();
            assert!(!state.to_string().contains("sensitive"));
            let new = reloaded(state, view);
            assert_eq!(
                old.capture_frame().plain_text(),
                new.capture_off_screen(BOUNDS).plain_text()
            );
        }
    }

    #[test]
    fn restored_focus_respects_modal_capture() {
        let modal = || {
            VStack::new()
                .child(Button::new("Outside").key("outside"))
                .child(
                    Modal::new().child(
                        VStack::new()
                            .child(Button::new("First").key("first"))
                            .child(Button::new("Second").key("second")),
                    ),
                )
                .into()
        };
        let mut old = TestBackend::new(Screen(modal));
        assert!(old.focus_key(&"second".into()));
        let new = reloaded(old.runner.save_reload_interaction(), modal);
        assert_eq!(
            new.focus.focused_key.as_ref().map(AsRef::as_ref),
            Some("second")
        );

        let mut old = TestBackend::new(Screen(|| Button::new("Outside").key("outside")));
        assert!(old.focus_key(&"outside".into()));
        let new = reloaded(old.runner.save_reload_interaction(), modal);
        assert_eq!(
            new.focus.focused_key.as_ref().map(AsRef::as_ref),
            Some("first")
        );
    }

    #[test]
    fn ambiguous_or_reused_keys_keep_the_new_focus_default() {
        let mut old = TestBackend::new(Screen(|| Button::new("Previous").key("old")));
        assert!(old.focus_key(&"old".into()));
        let state = old.runner.save_reload_interaction();
        let duplicate = reloaded(state.clone(), || {
            VStack::new()
                .child(Button::new("Default").key("default"))
                .child(Button::new("A").key("old"))
                .child(VStack::new().child(Text::new("B").key("old")))
                .into()
        });
        let replaced = reloaded(state, || {
            VStack::new()
                .child(Button::new("Default").key("default"))
                .child(List::new().key("old"))
                .into()
        });
        for runner in [duplicate, replaced] {
            assert_eq!(
                runner.focus.focused_key.as_ref().map(AsRef::as_ref),
                Some("default")
            );
        }
    }
}
