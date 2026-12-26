//! Bind diagram and chart layout when the widget becomes an element. Direct calls
//! from the shared dispatchers would retain every implementation in every app.
//! The corresponding paint function is bound when creating the runtime node.

use crate::core::node::{NodeId, NodeTree};
use crate::style::{LayoutConstraints, Rect};

type Reconcile<W> = fn(&mut NodeTree, NodeId, &W, Rect, &LayoutConstraints) -> NodeId;

#[derive(Clone)]
pub(crate) struct Diagram<W> {
    widget: W,
    measure: fn(&W) -> (u16, u16),
    reconcile: Reconcile<W>,
}

impl<W> Diagram<W> {
    pub(crate) fn new(widget: W, measure: fn(&W) -> (u16, u16), reconcile: Reconcile<W>) -> Self {
        Self {
            widget,
            measure,
            reconcile,
        }
    }

    pub(crate) fn measure(&self) -> (u16, u16) {
        (self.measure)(&self.widget)
    }

    pub(crate) fn reconcile(
        &self,
        tree: &mut NodeTree,
        id: NodeId,
        rect: Rect,
        constraints: &LayoutConstraints,
    ) -> NodeId {
        (self.reconcile)(tree, id, &self.widget, rect, constraints)
    }
}

// Let the widget manifest read dimensions and hash the original widget as usual.
impl<W> std::ops::Deref for Diagram<W> {
    type Target = W;

    fn deref(&self) -> &W {
        &self.widget
    }
}
