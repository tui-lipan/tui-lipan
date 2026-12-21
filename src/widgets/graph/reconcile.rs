use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::state::{resolve_rect_with_auto, reuse_or_replace_kind};
use crate::style::{LayoutConstraints, Rect};
use std::sync::Arc;

use super::Graph;
use super::layout::build_graph_output;
use super::{GraphNode, GraphRenderNode};

// The layout contains paths, wrapped labels and boxes. Presentation stays on
// the current root. A shared subtree can be skipped without reading its nodes.
fn same_shape(old: &GraphNode, new: &GraphNode) -> bool {
    old.label == new.label
        && old.border == new.border
        && (Arc::ptr_eq(&old.children, &new.children)
            || old.children.len() == new.children.len()
                && old
                    .children
                    .iter()
                    .zip(new.children.iter())
                    .all(|(a, b)| same_shape(a, b)))
}

fn same_layout(node: &GraphRenderNode, graph: &Graph) -> bool {
    node.direction == graph.direction
        && node.layout == graph.layout
        && node.gap_x == graph.gap_x
        && node.gap_y == graph.gap_y
        && node.max_node_width == graph.max_node_width
        && node.node_padding == graph.node_padding
        && node.node_border == graph.node_border
        && node.edge_border_style == graph.edge_border_style
        && match (&node.root, &graph.root) {
            (Some(old), Some(new)) => same_shape(old, new),
            (None, None) => true,
            _ => false,
        }
}

pub fn reconcile_graph(graph: &Graph, node: &mut GraphRenderNode) {
    node.on_context_menu = graph.on_context_menu.clone();
    node.on_node_click = graph.on_node_click.clone();
    node.on_node_hover = graph.on_node_hover.clone();
    node.on_node_focus = graph.on_node_focus.clone();
    node.on_node_activate = graph.on_node_activate.clone();
    let focused_path = graph
        .focused_path
        .clone()
        .or_else(|| node.focused_path.clone());

    let output = if same_layout(node, graph) {
        #[cfg(feature = "profiling-tracing")]
        tracing::debug!(target: "tui_lipan::widgets::graph", "graph layout cache hit");
        node.output.clone()
    } else {
        #[cfg(feature = "profiling-tracing")]
        tracing::debug!(target: "tui_lipan::widgets::graph", "graph layout cache miss");
        Arc::new(build_graph_output(graph))
    };

    node.root = graph.root.clone();
    node.direction = graph.direction;
    node.layout = graph.layout;
    node.gap_x = graph.gap_x;
    node.gap_y = graph.gap_y;
    node.max_node_width = graph.max_node_width;
    node.node_padding = graph.node_padding;
    node.node_border = graph.node_border;
    node.node_border_style = graph.node_border_style;
    node.style = graph.style;
    node.node_style = graph.node_style;
    node.node_hover_style = graph.node_hover_style;
    node.focusable = graph.focusable;
    node.focused_path = focused_path;
    node.node_focus_style = graph.node_focus_style;
    node.edge_style = graph.edge_style;
    node.edge_border_style = graph.edge_border_style;
    node.padding = graph.padding;
    node.border = graph.border;
    node.border_style = graph.border_style;
    node.width = graph.width;
    node.height = graph.height;
    node.output = output;
    node.normalize_focused_path();
}

pub(super) fn reconcile_element(
    tree: &mut NodeTree,
    id: NodeId,
    graph: &Graph,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let (w, h) = super::measure_graph(graph);
    let rect = resolve_rect_with_auto(rect, constraints, graph.width, graph.height, w, h);

    let node = tree.node_mut(id);
    node.rect = rect;
    node.children.clear();

    reuse_or_replace_kind(
        &mut node.kind,
        |existing| {
            if let NodeKind::Graph(existing_node) = existing {
                reconcile_graph(graph, existing_node);
                true
            } else {
                false
            }
        },
        || NodeKind::from(graph.clone()),
    );

    id
}
