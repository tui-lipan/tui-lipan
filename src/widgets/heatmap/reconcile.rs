use std::sync::Arc;

use super::{
    Heatmap, HeatmapNode,
    node::{SpanInputs, build_render_output},
};

pub(crate) fn reconcile_heatmap_node(heatmap: &Heatmap, node: &mut HeatmapNode) {
    let inputs = SpanInputs::from(heatmap);
    if node.inputs.as_ref() != Some(&inputs) {
        node.output = Arc::new(build_render_output(&inputs));
        node.inputs = Some(inputs);
    }
    node.precision = heatmap.precision;
    node.row_labels = heatmap.row_labels.clone();
    node.column_labels = heatmap.column_labels.clone();
    node.gradient = heatmap.gradient;
    node.cell_mode = heatmap.cell_mode.clone();
    node.cell_width = heatmap.effective_cell_width();
    node.gap_x = heatmap.gap_x;
    node.gap_y = heatmap.gap_y;
    node.legend_gap = heatmap.legend_gap;
    node.legend_spacing = heatmap.legend_spacing;
    node.legend_width = heatmap.legend_width;
    node.show_values = heatmap.show_values;
    node.show_legend = heatmap.show_legend;
    node.style = heatmap.style;
    node.label_style = heatmap.label_style;
    node.legend_style = heatmap.legend_style;
    node.padding = heatmap.padding;
    node.border = heatmap.border;
    node.border_style = heatmap.border_style;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Color, Style};

    #[test]
    fn shared_matrix_with_missing_values_reuses_spans_until_headings_change() {
        let matrix: Arc<[Vec<f64>]> = Arc::from([vec![1.0, f64::NAN]]);
        let mut node = HeatmapNode::from(Heatmap::from_shared(Arc::clone(&matrix)));
        let first = Arc::clone(&node.output);
        let restyled = Heatmap::from_shared(matrix).label_style(Style::new().fg(Color::Green));
        reconcile_heatmap_node(&restyled, &mut node);
        assert!(Arc::ptr_eq(&first, &node.output));
        reconcile_heatmap_node(&restyled.column_labels(["A", "B"]), &mut node);
        assert!(node.output.header_line.is_some());
        assert!(!Arc::ptr_eq(&first, &node.output));
    }
}
