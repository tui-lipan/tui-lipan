use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::state::{resolve_rect_with_auto, reuse_or_replace_kind};
use crate::style::{LayoutConstraints, Rect};
use std::sync::Arc;

use super::Flowchart;
use super::layout::build_flowchart_output;
use super::node::{FlowchartCacheKey, FlowchartNode, FlowchartWidgetKey};

pub fn reconcile_flowchart(flowchart: &Flowchart, node: &mut FlowchartNode) -> bool {
    let cache_key = FlowchartCacheKey::new(flowchart);
    let widget_key = FlowchartWidgetKey::new(flowchart);
    let mut focus = flowchart.focus.clone();
    focus.target = focus.target.or_else(|| node.focus.target.clone());
    let focus_changed = focus != node.focus;
    node.focus = focus;
    let callbacks_changed = node.on_context_menu != flowchart.on_context_menu
        || node.on_node_click != flowchart.on_node_click
        || node.on_edge_click != flowchart.on_edge_click
        || node.on_subgraph_click != flowchart.on_subgraph_click
        || node.on_node_hover != flowchart.on_node_hover
        || node.on_edge_hover != flowchart.on_edge_hover
        || node.on_subgraph_hover != flowchart.on_subgraph_hover;

    node.on_context_menu = flowchart.on_context_menu.clone();
    node.on_node_click = flowchart.on_node_click.clone();
    node.on_edge_click = flowchart.on_edge_click.clone();
    node.on_subgraph_click = flowchart.on_subgraph_click.clone();
    node.on_node_hover = flowchart.on_node_hover.clone();
    node.on_edge_hover = flowchart.on_edge_hover.clone();
    node.on_subgraph_hover = flowchart.on_subgraph_hover.clone();

    if widget_key == node.widget_key {
        if focus_changed {
            node.normalize_focus();
        }
        return callbacks_changed || focus_changed;
    }

    let output = if cache_key == node.cache_key {
        #[cfg(feature = "profiling-tracing")]
        tracing::debug!(target: "tui_lipan::widgets::flowchart", "flowchart layout cache hit");
        node.output.clone()
    } else {
        #[cfg(feature = "profiling-tracing")]
        tracing::debug!(target: "tui_lipan::widgets::flowchart", "flowchart layout cache miss");
        Arc::new(build_flowchart_output(flowchart))
    };

    node.direction = flowchart.direction;
    node.nodes = flowchart.nodes.clone();
    node.edges = flowchart.edges.clone();
    node.subgraphs = flowchart.subgraphs.clone();
    node.class_defs = flowchart.class_defs.clone();
    node.class_assignments = flowchart.class_assignments.clone();
    node.style = flowchart.style;
    node.node_style = flowchart.node_style;
    node.edge_style = flowchart.edge_style;
    node.subgraph_style = flowchart.subgraph_style;
    node.label_style = flowchart.label_style;
    node.item_hover_style = flowchart.item_hover_style;
    node.border = flowchart.border;
    node.border_style = flowchart.border_style;
    node.padding = flowchart.padding;
    node.node_gap = flowchart.node_gap;
    node.layer_gap = flowchart.layer_gap;
    node.subgraph_padding = flowchart.subgraph_padding;
    node.max_node_width = flowchart.max_node_width;
    node.theme = flowchart.theme.clone();
    node.width = flowchart.width;
    node.height = flowchart.height;
    node.output = output;
    node.normalize_focus();
    node.cache_key = cache_key;
    node.widget_key = widget_key;

    true
}

pub(super) fn reconcile_element(
    tree: &mut NodeTree,
    id: NodeId,
    flowchart: &Flowchart,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let (w, h) = super::measure_flowchart(flowchart);
    let rect = resolve_rect_with_auto(rect, constraints, flowchart.width, flowchart.height, w, h);

    let node = tree.node_mut(id);
    node.rect = rect;
    node.children.clear();

    reuse_or_replace_kind(
        &mut node.kind,
        |existing| {
            if let NodeKind::Flowchart(existing_node) = existing {
                reconcile_flowchart(flowchart, existing_node);
                true
            } else {
                false
            }
        },
        || NodeKind::from(flowchart.clone()),
    );

    id
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::callback::Callback;
    use crate::style::{Color, Padding, Style};
    use crate::widgets::flowchart::{FlowDirection, FlowchartEdge, NodeShape};

    fn sample_flowchart() -> Flowchart {
        Flowchart::new(FlowDirection::TopDown)
            .node("start", "Start", NodeShape::Rect)
            .subgraph("work", "Work", |sub| {
                sub.node("check", "Check", NodeShape::Diamond)
                    .node("ok", "Ship", NodeShape::Rect)
                    .node("retry", "Retry", NodeShape::Rect)
            })
            .edge(FlowchartEdge::solid("start", "check").label("run"))
            .edge(FlowchartEdge::solid("check", "ok").label("pass"))
            .edge(FlowchartEdge::dashed("check", "retry").label("fail"))
            .edge(FlowchartEdge::solid("retry", "check").label("loop"))
    }

    #[test]
    fn edge_layout_reuses_routed_output_until_structure_or_glyphs_change() {
        let base = sample_flowchart();
        let mut node = FlowchartNode::from(base.clone());
        let first = Arc::clone(&node.output);

        assert_eq!(first.nodes.len(), 4);
        assert_eq!(first.edges.len(), 4);
        let max_cells = usize::from(first.width) + usize::from(first.height) * 3;
        for edge in &first.edges {
            assert!(!edge.cells.is_empty());
            assert!(edge.cells.len() <= max_cells);
            let mut coords = HashSet::new();
            for cell in &edge.cells {
                assert!(cell.x >= 0 && cell.x < first.width as i16);
                assert!(cell.y >= 0 && cell.y < first.height as i16);
                assert!(coords.insert((cell.x, cell.y)));
            }
        }

        assert!(!reconcile_flowchart(&base, &mut node));
        assert!(Arc::ptr_eq(&first, &node.output));

        let restyled = base
            .clone()
            .edge_style(Style::new().fg(Color::Yellow))
            .node_style(Style::new().fg(Color::Cyan))
            .item_hover_style(Style::new().bg(Color::Blue))
            .padding(Padding::from(1))
            .border(true)
            .focus_node("ok")
            .on_node_click(Callback::new(|_| {}));
        assert!(reconcile_flowchart(&restyled, &mut node));
        assert!(Arc::ptr_eq(&first, &node.output));

        let reshaped = restyled
            .clone()
            .edge(FlowchartEdge::solid("ok", "start").label("reset"));
        assert!(reconcile_flowchart(&reshaped, &mut node));
        assert!(!Arc::ptr_eq(&first, &node.output));
        assert_eq!(node.output.edges.len(), 5);
    }
}
