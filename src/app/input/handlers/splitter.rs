//! One focus stop per splitter. The selected handle survives reconciliation.
use crate::app::input::drag::resize_splitter;
use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::widgets::Orientation;

pub(crate) fn handle_key(tree: &mut NodeTree, id: NodeId, key: KeyEvent) -> bool {
    if !matches!(key.mods, KeyMods::NONE | KeyMods::SHIFT) || !tree.node(id).is_focusable() {
        return false;
    }
    let NodeKind::Splitter(split) = &mut tree.node_mut(id).kind else {
        return false;
    };
    let handle = split.selected_handle;
    if split.active_handle.is_some() || handle + 1 >= split.pane_sizes.len() {
        return false;
    }

    let changed = if key.is(KeyCode::Home) {
        let Some(seed) = &split.reset_weights else {
            return false;
        };
        if seed.as_ref() == split.weights {
            return true;
        }
        split.weights = seed.to_vec();
        true
    } else {
        let (horizontal, direction) = match key.code {
            KeyCode::Left => (true, -1),
            KeyCode::Right => (true, 1),
            KeyCode::Up => (false, -1),
            KeyCode::Down => (false, 1),
            _ => return false,
        };
        if horizontal != (split.orientation == Orientation::Vertical) {
            if split.handle_rects.len() < 2 || key.mods.shift {
                return false;
            }
            split.selected_handle = handle
                .saturating_add_signed(direction)
                .min(split.handle_rects.len() - 1);
            return true;
        }
        let delta = direction as i16 * if key.mods.shift { 10 } else { 1 };
        let sizes = split.pane_sizes.clone();
        resize_splitter(split, handle, &sizes, delta)
    };
    if changed {
        split.emit_resize(&split.on_resize_live);
        split.emit_resize(&split.on_resize);
    }
    true
}
