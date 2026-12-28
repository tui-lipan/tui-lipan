//! KeyCapture keyboard handler.

use crate::callback::Callback;
use crate::core::event::KeyEvent;
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::input::KeyBinding;
use crate::widgets::internal::KeyCaptureNode;

/// Offers a key to the focused KeyCapture, if one holds focus.
///
/// Dispatchers call this before any other key handling (pending chords, clipboard shortcuts,
/// overlay dismissal, app commands) so a shortcut recorder can record keys the framework would
/// otherwise claim. When it returns `true` the key is spent and the caller must drop any chord
/// state; declined keys continue through the normal pipeline, which does not offer them to the
/// KeyCapture a second time.
pub(crate) fn preflight(tree: &NodeTree, focused: Option<NodeId>, key: KeyEvent) -> bool {
    focused_capture(tree, focused)
        .and_then(|capture| capture.on_key.as_ref())
        .is_some_and(|handler| handler.handle(key))
}

/// Who records mouse input as shortcuts, if the focused KeyCapture does.
pub(crate) fn mouse_recorder(
    tree: &NodeTree,
    focused: Option<NodeId>,
) -> Option<&Callback<KeyBinding>> {
    focused_capture(tree, focused)?.on_mouse_binding.as_ref()
}

fn focused_capture(tree: &NodeTree, focused: Option<NodeId>) -> Option<&KeyCaptureNode> {
    match &tree.node(focused.filter(|id| tree.is_valid(*id))?).kind {
        NodeKind::KeyCapture(capture) if !capture.disabled => Some(capture),
        _ => None,
    }
}
