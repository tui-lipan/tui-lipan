use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::{SimpleLeafReconcile, reconcile_simple_leaf};
use crate::style::{LayoutConstraints, Rect};

use super::{Scrollbar, ScrollbarNode, measure_scrollbar};

pub fn reconcile_scrollbar(
    tree: &mut NodeTree,
    id: NodeId,
    scrollbar: &Scrollbar,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let id = reconcile_simple_leaf(
        tree,
        SimpleLeafReconcile {
            id,
            rect,
            constraints,
            width: scrollbar.width,
            height: scrollbar.height,
            measured: measure_scrollbar(scrollbar),
        },
        || NodeKind::Scrollbar(ScrollbarNode::from(scrollbar.clone())),
    );
    tree.register_scrollbar_zone(id);
    id
}
