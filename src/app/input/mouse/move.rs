use crate::callback::Callback;
use crate::core::event::{KeyMods, MouseMoveEvent};
use crate::core::node::{NodeId, NodeKind, NodeTree};

pub(crate) struct MouseMoveAction {
    pub cb: Callback<MouseMoveEvent>,
    pub event: MouseMoveEvent,
}

pub(crate) fn gather_mouse_move_action(
    tree: &NodeTree,
    id: NodeId,
    x: u16,
    y: u16,
    mods: KeyMods,
) -> Option<MouseMoveAction> {
    if !tree.is_valid(id) {
        return None;
    }
    let node = tree.node(id);

    let cb = match &node.kind {
        NodeKind::MouseRegion(region) if region.enabled => region.on_mouse_move.clone()?,
        NodeKind::CustomWidget(custom) if !custom.widget.disabled => {
            custom.widget.on_mouse_move.clone()?
        }
        _ => return None,
    };
    let (local_x, local_y) = node.rect.local_point(x, y);
    Some(MouseMoveAction {
        cb,
        event: MouseMoveEvent {
            x,
            y,
            local_x,
            local_y,
            target_w: node.rect.w,
            target_h: node.rect.h,
            mods,
        },
    })
}
