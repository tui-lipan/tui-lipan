//! Keyboard and scroll handlers for Tabs and DraggableTabBar.

use crate::callback::Callback;
use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::widgets::draggable_tab_bar::{
    DraggableTabBarNode, DraggableTabKind, is_closeable_tab, is_selectable_tab, reorderable_run,
};
use crate::widgets::{
    DraggableTabActionEvent, DraggableTabCloseEvent, DraggableTabReorderEvent, TabsEvent,
};

fn navigate(
    key: KeyEvent,
    selected: Option<usize>,
    len: usize,
    selectable: impl Fn(usize) -> bool,
    callback: Option<&Callback<TabsEvent>>,
) -> bool {
    let Some(cb) = callback else {
        return false;
    };
    if !key.mods.is_empty() {
        return false;
    }
    let next = match key.code {
        KeyCode::Left => (0..selected.unwrap_or(len)).rev().find(|&i| selectable(i)),
        KeyCode::Right => (selected.map_or(0, |i| i + 1)..len).find(|&i| selectable(i)),
        KeyCode::Home => (0..len).find(|&i| selectable(i)),
        KeyCode::End => (0..len).rev().find(|&i| selectable(i)),
        _ => return false,
    };
    if let Some(index) = next
        && Some(index) != selected
    {
        cb.emit(TabsEvent { index });
    }
    next.is_some() || selected.is_some()
}

fn workspace_key(bar: &DraggableTabBarNode, key: KeyEvent) -> bool {
    if let KeyCode::Char(digit @ '1'..='9') = key.code
        && key.mods == KeyMods::ALT
        && let Some(cb) = &bar.on_action
        && let Some((index, tab)) = bar
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.kind == DraggableTabKind::Action)
            .nth(digit as usize - '1' as usize)
        && !tab.disabled
    {
        cb.emit(DraggableTabActionEvent { index });
        return true;
    }
    let Some(index) = bar.selected else {
        return false;
    };
    if (key.is_with(KeyCode::Char('w'), KeyMods::CTRL)
        || key.is_with(KeyCode::Delete, KeyMods::NONE))
        && let Some(cb) = &bar.on_close
        && bar.tabs.get(index).is_some_and(is_closeable_tab)
    {
        cb.emit(DraggableTabCloseEvent { index });
        return true;
    }
    if key.mods == KeyMods::SHIFT
        && bar.draggable
        && let Some(cb) = &bar.on_reorder
        && let Some((first, last)) = reorderable_run(&bar.tabs, index)
    {
        let to = match key.code {
            KeyCode::Left if index > first => index - 1,
            KeyCode::Right if index < last => index + 1,
            _ => return false,
        };
        cb.emit(DraggableTabReorderEvent::new(index, to));
        return true;
    }
    false
}

pub(crate) fn handle_key(tree: &NodeTree, id: NodeId, key: KeyEvent) -> bool {
    match &tree.node(id).kind {
        NodeKind::Tabs(node) if !node.disabled => {
            navigate(
                key,
                node.selected,
                node.tabs.len(),
                |i| node.tabs[i].selectable(),
                node.on_select.as_ref(),
            ) || node.on_key.as_ref().is_some_and(|cb| cb.handle(key))
        }
        _ => false,
    }
}

pub(crate) fn handle_draggable_tab_bar_key(tree: &NodeTree, id: NodeId, key: KeyEvent) -> bool {
    match &tree.node(id).kind {
        NodeKind::DraggableTabBar(node) if !node.disabled => {
            navigate(
                key,
                node.selected,
                node.tabs.len(),
                |i| is_selectable_tab(&node.tabs[i]),
                node.on_select.as_ref(),
            ) || node.on_key.as_ref().is_some_and(|cb| cb.handle(key))
                || workspace_key(node, key)
        }
        _ => false,
    }
}

fn tab_bar_scroll_target(
    tree: &NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> Option<usize> {
    let node = tree.node(id);
    let rect = node.rect;
    let NodeKind::DraggableTabBar(tab_bar) = &node.kind else {
        return None;
    };

    if !tab_bar.scroll_wheel || tab_bar.disabled {
        return None;
    }

    let step_right = match action {
        crate::widgets::internal::ScrollAction::LineDown(_)
        | crate::widgets::internal::ScrollAction::LineRight(_) => true,
        crate::widgets::internal::ScrollAction::LineUp(_)
        | crate::widgets::internal::ScrollAction::LineLeft(_) => false,
        _ => return None,
    };

    let inner = rect.inner(tab_bar.border, tab_bar.padding);
    let tab_disp_opts = tab_bar.display_options();
    let tab_vp_opts = tab_bar.viewport_options(inner.w as usize);
    let layout = crate::widgets::DraggableTabBar::viewport_layout(
        &tab_bar.tabs,
        &tab_disp_opts,
        &tab_vp_opts,
    );

    if (step_right && layout.hidden_right == 0) || (!step_right && layout.hidden_left == 0) {
        return None;
    }

    let next = crate::widgets::DraggableTabBar::scroll_offset_for_step(
        &tab_bar.tabs,
        &tab_disp_opts,
        &crate::widgets::draggable_tab_bar::TabViewportOptions {
            scroll_offset: layout.offset,
            viewport_width: inner.w as usize,
            show_overflow_controls: tab_bar.show_overflow_controls,
            overflow_labels: tab_bar.overflow_labels.clone(),
        },
        step_right,
        crate::widgets::draggable_tab_bar::TAB_SCROLL_STEP_CHARS,
    );
    (next != tab_bar.scroll_offset).then_some(next)
}

/// Whether `handle_tab_bar_scroll` would consume `action` for this DraggableTabBar node.
pub(crate) fn can_scroll_tab_bar(
    tree: &NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> bool {
    tab_bar_scroll_target(tree, id, action).is_some()
}

/// Handle scroll-wheel events for a DraggableTabBar node.
pub(crate) fn handle_tab_bar_scroll(
    tree: &mut NodeTree,
    id: NodeId,
    action: crate::widgets::internal::ScrollAction,
) -> bool {
    let Some(next) = tab_bar_scroll_target(tree, id, action) else {
        return false;
    };
    let NodeKind::DraggableTabBar(tab_bar) = &mut tree.node_mut(id).kind else {
        return false;
    };
    tab_bar.scroll_offset = next;
    tab_bar.scroll_override = Some(next);
    true
}
