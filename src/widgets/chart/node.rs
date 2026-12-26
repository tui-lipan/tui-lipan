use std::sync::Arc;

use crate::core::node::WidgetNode;
use crate::style::{BorderStyle, Length, Padding, Style};

use super::{Chart, ChartAxis, ChartSeries, ChartThreshold};

/// Series in input order. Non-finite Y coordinates mark gaps.
#[derive(Clone, Debug, Default)]
pub(crate) struct ChartRenderOutput {
    pub(crate) points: Vec<Vec<(f64, f64)>>,
    pub(crate) y_min: f64,
    pub(crate) y_max: f64,
    pub(crate) sample_count: usize,
    pub(crate) full_count: usize,
}

#[derive(Clone)]
pub struct ChartNode {
    pub(crate) paint: crate::render::renderers::PaintDiagram<Self>,
    pub series: Arc<[ChartSeries]>,
    pub thresholds: Arc<[ChartThreshold]>,
    pub x_axis: ChartAxis,
    pub y_axis: ChartAxis,
    pub style: Style,
    pub axis_style: Style,
    pub grid_style: Style,
    pub legend_style: Style,
    pub show_grid: bool,
    pub show_legend: bool,
    pub legend_separator: Arc<str>,
    pub viewport_start: usize,
    pub viewport_len: Option<usize>,
    pub padding: Padding,
    pub border: bool,
    pub border_style: BorderStyle,
    pub width: Length,
    pub height: Length,
    pub(crate) output: Arc<ChartRenderOutput>,
}

impl Default for ChartNode {
    fn default() -> Self {
        Self {
            paint: crate::render::renderers::chart::render_chart,
            series: Arc::new([]),
            thresholds: Arc::new([]),
            x_axis: ChartAxis::default(),
            y_axis: ChartAxis::default(),
            style: Style::default(),
            axis_style: Style::default(),
            grid_style: Style::default(),
            legend_style: Style::default(),
            show_grid: true,
            show_legend: true,
            legend_separator: Arc::from("  "),
            viewport_start: 0,
            viewport_len: None,
            padding: Padding::default(),
            border: false,
            border_style: BorderStyle::Plain,
            width: Length::Flex(1),
            height: Length::Px(10),
            output: Arc::new(ChartRenderOutput {
                y_max: 1.0,
                ..Default::default()
            }),
        }
    }
}

impl From<Chart> for ChartNode {
    fn from(value: Chart) -> Self {
        let mut node = Self::default();
        super::reconcile_chart(&value, &mut node);
        node
    }
}

impl ChartNode {
    /// The samples of `series` inside the viewport window.
    pub(crate) fn visible_samples<'a>(&self, series: &'a ChartSeries) -> &'a [f64] {
        super::reconcile::visible_series_slice(series, self.viewport_start, self.viewport_len)
    }
}

impl WidgetNode for ChartNode {}
