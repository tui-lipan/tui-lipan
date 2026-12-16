//! List and Table keyboard and scroll-wheel handlers.

use crate::callback::KeyHandler;
use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::style::Rect;
use crate::widgets::internal::{ScrollAction, apply_scroll_action, has_command_modifier};
use crate::widgets::list::utils::{
    calc_list_window_for_items_with_indicators, visible_items_for_height,
};
use crate::widgets::list::{SeedDirection, selection_seed_direction};
use crate::widgets::{ListEvent, ScrollMetrics};

// ── Keyboard ────────────────────────────────────────────────────────────────

/// Handle keyboard input for a focused List node.
pub(crate) fn handle_list_key(tree: &mut NodeTree, id: NodeId, key: KeyEvent) -> bool {
    let handle_key = |handler: &KeyHandler| -> bool { handler.handle(key) };

    let NodeKind::List(node) = &tree.node(id).kind else {
        return false;
    };

    let len = node.items.len();
    let mut handled = false;

    if len == 0 {
        handled = node.on_key.as_ref().map(handle_key).unwrap_or(false);
    } else {
        let selected = node.selected;
        let scroll_keys_val = node.scroll_keys;
        let navigation_wrap = node.navigation_wrap;
        let on_select = node.on_select.clone();
        let on_activate = if key.mods == KeyMods::CTRL {
            node.on_ctrl_activate
                .clone()
                .or_else(|| node.on_activate.clone())
        } else {
            node.on_activate.clone()
        };
        let on_key = node.on_key.clone();
        let border_val = node.border;
        let padding_val = node.padding;
        let offset_val = node.offset;
        let items = node.items.clone();

        if let Some(cb) = on_select.as_ref() {
            let node_ref = tree.node(id);
            let inner = node_ref.rect.inner(border_val, padding_val);
            let page_size = visible_items_for_height(items.as_ref(), offset_val, inner.h)
                .saturating_sub(1)
                .max(1);
            if let Some(next) = crate::widgets::List::navigation_target(
                selected,
                items.as_ref(),
                &key,
                scroll_keys_val,
                navigation_wrap,
                page_size,
            ) {
                if Some(next) != selected {
                    cb.emit(ListEvent::key(next));
                    if let NodeKind::List(list_node) = &mut tree.node_mut(id).kind {
                        list_node.scroll_override = None;
                    }
                }
                handled = true;
            }
        }

        if !handled
            && matches!(key.code, KeyCode::Enter)
            && let Some(cb) = on_activate.as_ref()
            && let Some(selected) =
                selected.filter(|&index| crate::widgets::List::is_selectable_index(&items, index))
        {
            cb.emit(ListEvent::key(selected));
            handled = true;
        }

        if !handled {
            handled = on_key.as_ref().map(|h| h.handle(key)).unwrap_or(false);
        }
    }

    handled
}

/// Handle keyboard input for a focused Table node.
///
/// `rect` is the node's outer rectangle (from `tree.node(id).rect`), passed in
/// because the original dispatch reads it before entering the per-widget branch.
pub(crate) fn handle_table_key(tree: &mut NodeTree, id: NodeId, key: KeyEvent, rect: Rect) -> bool {
    let parent = tree.ancestor_frame_integrated_vscrollbar_x(tree.node(id).parent);
    let NodeKind::Table(node) = &mut tree.node_mut(id).kind else {
        return false;
    };
    if node.disabled {
        return false;
    }
    let cursor = node.grid.cursor();
    // A cursor column that is unset or no longer exists starts cell navigation in the
    // first column, so the keyboard can still reach a cell and report it to the app.
    let cell_column = cursor.or_else(|| {
        (node.grid.on_cell_select.is_some() && !node.grid.columns.is_empty()).then_some(0)
    });
    // Preserve index navigation when the rows shrink. Unresolved IDs already
    // have no selection, so they never activate the last row as a fallback.
    let selected = node
        .selected
        .zip(node.rows.len().checked_sub(1))
        .map(|(index, last)| index.min(last));
    if let Some(column) = cursor
        && key.mods == KeyMods::CTRL
    {
        match key.code {
            KeyCode::Enter if node.grid.header(column) => return true,
            KeyCode::Left | KeyCode::Right if node.grid.resize_enabled(column) => {
                let geometry = node.geometry(rect, parent);
                let Some(width) = geometry.column_width(column) else {
                    return false;
                };
                let next = if key.code == KeyCode::Right {
                    width.saturating_add(1)
                } else {
                    width.saturating_sub(1)
                };
                return node.grid.resize(column, width, next);
            }
            _ => {}
        }
    }
    if let Some(column) = cell_column
        && let Some(index) = selected
        && key.mods == KeyMods::NONE
        && matches!(key.code, KeyCode::Left | KeyCode::Right)
        && node.grid.on_cell_select.is_some()
    {
        let next = if key.code == KeyCode::Right {
            column + 1
        } else {
            column.saturating_sub(1)
        };
        if next != column && next < node.grid.columns.len() {
            let bounds = node.geometry(rect, parent).visible_cell(node, index, next);
            if node.emit_cell(index, next, bounds, false) {
                node.scroll_override = None;
            }
        }
        return true;
    }
    if node.can_select() && !node.rows.is_empty() {
        let len = node.rows.len();
        let seed = selection_seed_direction(&key, node.scroll_keys);
        let target = match selected {
            Some(index)
                if !has_command_modifier(&key)
                    && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown) =>
            {
                let visible = node.geometry(rect, parent).visible_rows(node).count();
                let page = visible.saturating_sub(1).max(1);
                Some(if key.code == KeyCode::PageDown {
                    (index + page).min(len - 1)
                } else {
                    index.saturating_sub(page)
                })
            }
            Some(index) => {
                crate::widgets::Table::next_selection(index, len, &key, node.scroll_keys)
            }
            None => seed.map(|dir| match dir {
                SeedDirection::Forward => 0,
                SeedDirection::Backward => len - 1,
            }),
        };
        if let Some(next) = target {
            // Home and its configured aliases search forward from the first
            // row. End and its aliases search backward from the last row.
            let forward = seed == Some(SeedDirection::Forward);
            let valid = |&i: &usize| {
                let row = &node.rows[i];
                node.row_enabled(i)
                    && cell_column.is_none_or(|c| {
                        c < row.cells.len() && row.role == crate::TableRowRole::Normal
                    })
            };
            let eligible = if forward {
                (next..len).find(valid)
            } else {
                (0..=next).rev().find(valid)
            };
            if let Some(next) = eligible
                && Some(next) != selected
            {
                node.emit_row(next, false);
                if let Some(column) = cell_column {
                    let bounds = node.geometry(rect, parent).visible_cell(node, next, column);
                    node.emit_cell(next, column, bounds, false);
                }
                node.scroll_override = None;
            }
            return true;
        }
    }
    if key.code == KeyCode::Enter
        && node.can_activate()
        && let Some(index) = selected
        && node.row_enabled(index)
    {
        node.emit_row(index, true);
        if let Some(column) = cursor {
            let bounds = node
                .geometry(rect, parent)
                .visible_cell(node, index, column);
            node.emit_cell(index, column, bounds, true);
        }
        return true;
    }
    node.on_key
        .as_ref()
        .is_some_and(|handler| handler.handle(key))
}

// ── Scroll wheel ────────────────────────────────────────────────────────────

struct ListScrollTarget {
    next: usize,
    viewport_h: usize,
    total: usize,
}

fn list_scroll_target(
    tree: &NodeTree,
    id: NodeId,
    action: ScrollAction,
) -> Option<ListScrollTarget> {
    let node = tree.node(id);
    let rect = node.rect;
    let NodeKind::List(list_node) = &node.kind else {
        return None;
    };

    if !list_node.scroll_wheel || list_node.disabled {
        return None;
    }

    let total = list_node.items.len();
    let inner = rect.inner(list_node.border, list_node.padding);
    let viewport_h = inner.h as usize;

    if viewport_h == 0 || total == 0 {
        return None;
    }

    let visible_items = visible_items_for_height(&list_node.items, list_node.offset, inner.h);
    // Mirror layout/scrollbar behavior: when indicators are enabled
    // and the list overflows, we reserve 1 row from the viewport
    // for the "N more" line(s) from a metrics perspective.
    let visible_for_scroll =
        if list_node.show_scroll_indicators && total > visible_items && visible_items > 0 {
            visible_items.saturating_sub(1)
        } else {
            visible_items
        }
        .min(total);

    let metrics = ScrollMetrics {
        len: total,
        visible: visible_for_scroll,
        max_offset: total.saturating_sub(visible_for_scroll),
    };
    let next = apply_scroll_action(list_node.offset, metrics, action).min(metrics.max_offset);
    (next != list_node.offset).then_some(ListScrollTarget {
        next,
        viewport_h,
        total,
    })
}

/// Whether `handle_list_scroll` would consume `action` for this List node.
pub(crate) fn can_scroll_list(tree: &NodeTree, id: NodeId, action: ScrollAction) -> bool {
    list_scroll_target(tree, id, action).is_some()
}

/// Handle scroll-wheel events for a List node.
pub(crate) fn handle_list_scroll(tree: &mut NodeTree, id: NodeId, action: ScrollAction) -> bool {
    let Some(target) = list_scroll_target(tree, id, action) else {
        return false;
    };

    let NodeKind::List(list_node) = &mut tree.node_mut(id).kind else {
        return false;
    };
    list_node.offset = target.next;
    list_node.scroll_override = Some(target.next);

    // Keep indicator flags in sync for immediate hit-testing.
    let (_s, e, t, b) = calc_list_window_for_items_with_indicators(
        list_node.offset,
        &list_node.items,
        target.viewport_h,
        list_node.show_scroll_indicators,
    );
    list_node.top_indicator = list_node.show_scroll_indicators && t;
    list_node.bottom_indicator = list_node.show_scroll_indicators && b;
    list_node.bottom_count = target.total.saturating_sub(e);
    if let Some(cb) = list_node.on_scroll_to.clone() {
        cb.emit(target.next);
    }
    true
}

struct TableScrollTarget {
    next: usize,
    available_h: u16,
}

fn table_scroll_target(
    tree: &NodeTree,
    id: NodeId,
    action: ScrollAction,
) -> Option<TableScrollTarget> {
    let node = tree.node(id);
    let rect = node.rect;
    let NodeKind::Table(table_node) = &node.kind else {
        return None;
    };

    if !table_node.scroll_wheel || table_node.disabled {
        return None;
    }

    let total = table_node.rows.len();
    let available_h = table_node.body_rect(rect).h;
    if available_h == 0 || total == 0 {
        return None;
    }
    let max_offset = table_node.max_offset(available_h);
    let metrics = ScrollMetrics {
        len: total,
        visible: total.saturating_sub(max_offset),
        max_offset,
    };
    let next = apply_scroll_action(table_node.offset, metrics, action).min(metrics.max_offset);
    (next != table_node.offset).then_some(TableScrollTarget { next, available_h })
}

/// Whether `handle_table_scroll` would consume `action` for this Table node.
pub(crate) fn can_scroll_table(tree: &NodeTree, id: NodeId, action: ScrollAction) -> bool {
    table_scroll_target(tree, id, action).is_some()
}

/// Handle scroll-wheel events for a Table node.
pub(crate) fn handle_table_scroll(tree: &mut NodeTree, id: NodeId, action: ScrollAction) -> bool {
    let Some(target) = table_scroll_target(tree, id, action) else {
        return false;
    };

    let NodeKind::Table(table_node) = &mut tree.node_mut(id).kind else {
        return false;
    };
    table_node.update_window(target.next, target.available_h, None);
    table_node.scroll_override = Some(table_node.offset);
    if let Some(cb) = &table_node.on_scroll_to {
        cb.emit(table_node.offset);
    }
    true
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use super::{handle_list_key, handle_table_key};
    use crate::callback::{Callback, KeyHandler};
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};
    use crate::core::node::{NodeKind, NodeTree};
    use crate::layout::LayoutEngine;
    use crate::style::Rect;
    use crate::widgets::{List, ListEvent, ListItem, Table, TableEvent, TableRow};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyMods::default())
    }

    fn chord(code: KeyCode, mods: KeyMods) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    fn reconcile_list(list: List) -> (NodeTree, crate::core::node::NodeId) {
        let root: crate::Element = list.into();
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &root,
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 10,
            },
            None,
        );
        let id = tree.root;
        (tree, id)
    }

    #[test]
    fn down_from_none_adopts_first_selectable_row() {
        let selected = Rc::new(RefCell::new(None::<usize>));
        let selected_cb = selected.clone();
        let list = List::new()
            .items([
                ListItem::header("Section"),
                ListItem::new("Alpha"),
                ListItem::new("Beta"),
            ])
            .selected(None)
            .on_select(Callback::new(move |event: ListEvent| {
                *selected_cb.borrow_mut() = Some(event.index);
            }));

        let (mut tree, id) = reconcile_list(list);
        assert!(matches!(
            &tree.node(id).kind,
            NodeKind::List(node) if node.selected.is_none()));

        assert!(handle_list_key(&mut tree, id, key(KeyCode::Down)));
        assert_eq!(*selected.borrow(), Some(1));
    }

    #[test]
    fn up_from_none_adopts_last_selectable_row() {
        let selected = Rc::new(RefCell::new(None::<usize>));
        let selected_cb = selected.clone();
        let list = List::new()
            .items([
                ListItem::header("Section"),
                ListItem::new("Alpha"),
                ListItem::new("Beta"),
            ])
            .selected(None)
            .on_select(Callback::new(move |event: ListEvent| {
                *selected_cb.borrow_mut() = Some(event.index);
            }));

        let (mut tree, id) = reconcile_list(list);
        assert!(handle_list_key(&mut tree, id, key(KeyCode::Up)));
        assert_eq!(*selected.borrow(), Some(2));
    }

    /// `PageUp`/`PageDown` bypass `ScrollKeymap`, so they need their own seeding
    /// path; otherwise `Down` establishes a cursor while `PageDown` does nothing.
    fn seeded_index_for(code: KeyCode) -> Option<usize> {
        let selected = Rc::new(RefCell::new(None::<usize>));
        let selected_cb = selected.clone();
        let list = List::new()
            .items([
                ListItem::header("Section"),
                ListItem::new("Alpha"),
                ListItem::new("Beta"),
            ])
            .selected(None)
            .on_select(Callback::new(move |event: ListEvent| {
                *selected_cb.borrow_mut() = Some(event.index);
            }));

        let (mut tree, id) = reconcile_list(list);
        assert!(
            handle_list_key(&mut tree, id, key(code)),
            "{code:?} should be handled when seeding an empty selection"
        );
        *selected.borrow()
    }

    #[test]
    fn page_keys_seed_an_empty_selection_like_arrows() {
        assert_eq!(seeded_index_for(KeyCode::PageDown), Some(1));
        assert_eq!(seeded_index_for(KeyCode::PageUp), Some(2));
    }

    fn reconcile_table(table: Table) -> (NodeTree, crate::core::node::NodeId) {
        let root: crate::Element = table.into();
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &root,
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 10,
            },
            None,
        );
        let id = tree.root;
        (tree, id)
    }

    fn long_list(selected: Option<usize>, emitted: Rc<RefCell<Vec<usize>>>) -> List {
        List::new()
            .items((0..30).map(|i| ListItem::new(format!("item {i}"))))
            .selected(selected)
            .on_select(Callback::new(move |event: ListEvent| {
                emitted.borrow_mut().push(event.index);
            }))
    }

    /// Page keys bypass `ScrollKeymap`, so they need their own command-modifier guard.
    #[test]
    fn modified_page_keys_leave_list_selection_alone() {
        for mods in [KeyMods::CTRL, KeyMods::ALT, KeyMods::SUPER] {
            for code in [KeyCode::PageDown, KeyCode::PageUp] {
                let emitted = Rc::new(RefCell::new(Vec::new()));
                let (mut tree, id) = reconcile_list(long_list(Some(10), emitted.clone()));
                assert!(
                    !handle_list_key(&mut tree, id, chord(code, mods)),
                    "{mods:?}+{code:?} should not be consumed by a selected List"
                );
                assert!(
                    emitted.borrow().is_empty(),
                    "{mods:?}+{code:?} moved the selection"
                );
            }
        }
    }

    #[test]
    fn modified_page_keys_do_not_seed_an_empty_list_selection() {
        for mods in [KeyMods::CTRL, KeyMods::ALT, KeyMods::SUPER] {
            let emitted = Rc::new(RefCell::new(Vec::new()));
            let (mut tree, id) = reconcile_list(long_list(None, emitted.clone()));
            assert!(!handle_list_key(
                &mut tree,
                id,
                chord(KeyCode::PageDown, mods)
            ));
            assert!(
                emitted.borrow().is_empty(),
                "{mods:?}+PageDown seeded a selection"
            );
        }
    }

    #[test]
    fn modified_page_keys_still_reach_list_on_key() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let seen_cb = seen.clone();
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let list = long_list(Some(10), emitted.clone()).on_key(KeyHandler::new(move |key| {
            seen_cb.borrow_mut().push(key);
            true
        }));
        let (mut tree, id) = reconcile_list(list);

        let ctrl_page_down = chord(KeyCode::PageDown, KeyMods::CTRL);
        assert!(handle_list_key(&mut tree, id, ctrl_page_down));
        assert_eq!(*seen.borrow(), vec![ctrl_page_down]);
        assert!(emitted.borrow().is_empty());
    }

    #[test]
    fn shift_page_down_still_pages_the_list() {
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let (mut tree, id) = reconcile_list(long_list(Some(10), emitted.clone()));
        assert!(handle_list_key(
            &mut tree,
            id,
            chord(KeyCode::PageDown, KeyMods::SHIFT)
        ));
        std::assert_matches!(emitted.borrow().as_slice(), [next] if *next > 10);
    }

    fn table_selection_after(selected: Option<usize>, key: KeyEvent) -> (bool, Vec<usize>) {
        let emitted = Rc::new(RefCell::new(Vec::new()));
        let emitted_cb = emitted.clone();
        let table = Table::new()
            .rows((0..30).map(|i| TableRow::new([format!("row {i}")])))
            .selected(selected)
            .on_select(Callback::new(move |event: TableEvent| {
                emitted_cb.borrow_mut().push(event.index);
            }));
        let (mut tree, id) = reconcile_table(table);
        let rect = tree.node(id).rect;
        let handled = handle_table_key(&mut tree, id, key, rect);
        let emitted = emitted.borrow().clone();
        (handled, emitted)
    }

    #[test]
    fn table_index_navigation_after_shrinking_starts_at_last_row() {
        let (handled, emitted) = table_selection_after(Some(99), key(KeyCode::Up));
        assert!(handled);
        assert_eq!(emitted, [28]);
    }

    #[test]
    fn modified_page_keys_leave_table_selection_alone() {
        for mods in [KeyMods::CTRL, KeyMods::ALT, KeyMods::SUPER] {
            for code in [KeyCode::PageUp, KeyCode::PageDown] {
                for selected in [Some(10), None] {
                    let (handled, emitted) = table_selection_after(selected, chord(code, mods));
                    assert!(
                        !handled,
                        "{mods:?}+{code:?} consumed by Table ({selected:?})"
                    );
                    assert!(
                        emitted.is_empty(),
                        "{mods:?}+{code:?} moved Table ({selected:?})"
                    );
                }
            }
        }
        let (handled, emitted) = table_selection_after(Some(10), key(KeyCode::PageUp));
        assert!(handled);
        std::assert_matches!(emitted.as_slice(), [next] if *next < 10);
    }

    struct FocusedListApp {
        emitted: Rc<RefCell<Vec<usize>>>,
    }

    impl crate::core::component::Component for FocusedListApp {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(
            &mut self,
            _msg: Self::Message,
            _ctx: &mut crate::core::component::Context<Self>,
        ) -> crate::core::component::Update {
            crate::core::component::Update::none()
        }

        fn view(&self, _ctx: &crate::core::component::Context<Self>) -> crate::Element {
            crate::Element::from(long_list(Some(10), self.emitted.clone())).key("list")
        }
    }

    /// The contract end to end: under `WidgetFirst`, a focused List must not swallow an
    /// app shortcut bound to a modified page key.
    #[test]
    fn app_command_on_ctrl_page_down_fires_over_focused_list() {
        use std::cell::Cell;
        use std::str::FromStr;

        use crate::{App, CommandEntry, KeyBinding, KeyDispatchPolicy, TestBackend};

        let emitted = Rc::new(RefCell::new(Vec::new()));
        let command_hit = Rc::new(Cell::new(false));
        let app = App::new()
            .mouse(false)
            .key_dispatch_policy(KeyDispatchPolicy::WidgetFirst);
        let mut backend = TestBackend::new_with_app(
            app,
            FocusedListApp {
                emitted: emitted.clone(),
            },
            (),
        );
        backend.runner.core.ctx.command_registry().register(
            CommandEntry::builder("app.next_tab")
                .shortcut(KeyBinding::from_str("ctrl-pagedown").expect("binding"))
                .handler(Callback::new({
                    let command_hit = command_hit.clone();
                    move |_| command_hit.set(true)
                }))
                .build(),
        );
        let list_id = backend
            .runner
            .core
            .tree
            .iter()
            .find(|node| node.key.as_ref().is_some_and(|key| key.as_ref() == "list"))
            .map(|node| node.id)
            .expect("list node");
        backend.set_focused(list_id);

        assert!(
            backend
                .send_key(chord(KeyCode::PageDown, KeyMods::CTRL))
                .expect("send_key succeeds")
        );
        assert!(
            command_hit.get(),
            "Ctrl+PageDown should reach the app command"
        );
        assert!(emitted.borrow().is_empty(), "the List should not page");
    }
}
