use super::{Chart, ChartNode, ChartSeries, measure_chart, node::ChartRenderOutput};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::state::{resolve_rect_with_auto, reuse_or_replace_kind};
use crate::style::{LayoutConstraints, Rect};
use std::sync::Arc;

// Keep the owning slices on the node. Cloned series can share the projection
// even when their labels, modes, glyphs or colors have changed.
struct Projection<'a> {
    series: &'a Arc<[ChartSeries]>,
    start: usize,
    len: Option<usize>,
    min: Option<f64>,
    max: Option<f64>,
}

impl PartialEq for Projection<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.start == other.start
            && self.len == other.len
            && self.min == other.min
            && self.max == other.max
            && (Arc::ptr_eq(self.series, other.series)
                || self.series.len() == other.series.len()
                    && self
                        .series
                        .iter()
                        .zip(other.series.iter())
                        .all(|(a, b)| Arc::ptr_eq(&a.data, &b.data) || a.data == b.data))
    }
}

pub fn reconcile_chart(chart: &Chart, node: &mut ChartNode) {
    let old = Projection {
        series: &node.series,
        start: node.viewport_start,
        len: node.viewport_len,
        min: node.y_axis.min,
        max: node.y_axis.max,
    };
    let next = Projection {
        series: &chart.series,
        start: chart.viewport_start,
        len: chart.viewport_len,
        min: chart.y_axis.min,
        max: chart.y_axis.max,
    };
    if old != next {
        node.output = Arc::new(next.project());
    }
    node.series = chart.series.clone();
    node.thresholds = chart.thresholds.clone();
    node.x_axis = chart.x_axis.clone();
    node.y_axis = chart.y_axis.clone();
    node.style = chart.style;
    node.axis_style = chart.axis_style;
    node.grid_style = chart.grid_style;
    node.legend_style = chart.legend_style;
    node.show_grid = chart.show_grid;
    node.show_legend = chart.show_legend;
    node.legend_separator = chart.legend_separator.clone();
    node.viewport_start = chart.viewport_start;
    node.viewport_len = chart.viewport_len;
    node.padding = chart.padding;
    node.border = chart.border;
    node.border_style = chart.border_style;
    node.width = chart.width;
    node.height = chart.height;
}

pub(super) fn reconcile_element(
    tree: &mut NodeTree,
    id: NodeId,
    chart: &Chart,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let (w, h) = measure_chart(chart);
    let rect = resolve_rect_with_auto(rect, constraints, chart.width, chart.height, w, h);

    let node = tree.node_mut(id);
    node.rect = rect;
    node.children.clear();

    reuse_or_replace_kind(
        &mut node.kind,
        |existing| {
            if let NodeKind::Chart(existing_node) = existing {
                reconcile_chart(chart, existing_node);
                true
            } else {
                false
            }
        },
        || NodeKind::from(chart.clone()),
    );

    id
}

impl Projection<'_> {
    fn project(&self) -> ChartRenderOutput {
        let full_count = self.series.iter().map(|s| s.data.len()).max().unwrap_or(0);
        let sample_count = full_count
            .saturating_sub(self.start)
            .min(self.len.unwrap_or(usize::MAX));
        let visible = |series| visible_series_slice(series, self.start, self.len);
        let mut y_min = f64::INFINITY;
        let mut y_max = f64::NEG_INFINITY;
        for value in self
            .series
            .iter()
            .flat_map(visible)
            .filter(|v| v.is_finite())
        {
            y_min = y_min.min(*value);
            y_max = y_max.max(*value);
        }
        y_min = self.min.unwrap_or(y_min);
        y_max = self.max.unwrap_or(y_max);
        if !y_min.is_finite() || !y_max.is_finite() {
            (y_min, y_max) = (0.0, 1.0);
        } else if y_min == y_max {
            y_max = y_min + 1.0;
        }
        let width = sample_count.saturating_sub(1).max(1) as f64;
        let points = self
            .series
            .iter()
            .map(|series| {
                visible(series)
                    .iter()
                    .enumerate()
                    .map(|(i, &y)| {
                        let norm = if y.is_finite() {
                            crate::widgets::common::number::normalize(y, y_min, y_max)
                        } else {
                            f64::NAN
                        };
                        (i as f64 / width, norm)
                    })
                    .collect()
            })
            .collect();
        ChartRenderOutput {
            points,
            y_min,
            y_max,
            sample_count,
            full_count,
        }
    }
}

pub(super) fn visible_series_slice(
    series: &ChartSeries,
    viewport_start: usize,
    viewport_len: Option<usize>,
) -> &[f64] {
    let len = series.data.len();
    if viewport_start >= len {
        return &[];
    }
    let end = viewport_len
        .map(|window| viewport_start.saturating_add(window))
        .unwrap_or(len)
        .min(len);
    &series.data[viewport_start..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Color, Style};

    #[test]
    fn shared_samples_with_gaps_reuse_projection_until_the_window_moves() {
        let series = ChartSeries::new("x", [1.0, f64::NAN, 4.0]);
        let mut node = ChartNode::from(Chart::new().series([series.clone()]));
        let first = Arc::clone(&node.output);
        let restyled = Chart::new().series([series.style(Style::new().fg(Color::Green))]);
        reconcile_chart(&restyled, &mut node);
        assert!(Arc::ptr_eq(&first, &node.output));
        reconcile_chart(&restyled.viewport_start(1), &mut node);
        assert_eq!(node.output.sample_count, 2);
        assert!(!Arc::ptr_eq(&first, &node.output));
    }
}
