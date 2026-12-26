use std::sync::Arc;

use crate::core::node::WidgetNode;
use crate::style::{BorderStyle, Color, Padding, RowStylePolicy, Span, Style};
use crate::utils::gradient::ColorGradient;
use unicode_width::UnicodeWidthStr;

use super::{Heatmap, HeatmapCellMode, HeatmapLegendWidth};

use crate::widgets::common::number::{NumberFormat, normalize};

#[derive(Clone)]
struct Matrix(Arc<[Vec<f64>]>);

impl PartialEq for Matrix {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

// These are all the inputs available when building the cached spans.
#[derive(Clone, PartialEq)]
pub(super) struct SpanInputs {
    data: Matrix,
    column_labels: Arc<[Arc<str>]>,
    gradient: ColorGradient,
    range_min: Option<f64>,
    range_max: Option<f64>,
    cell_mode: HeatmapCellMode,
    cell_width: u16,
    gap_x: u16,
    gap_y: u16,
    show_values: bool,
    precision: Option<u8>,
}

impl From<&Heatmap> for SpanInputs {
    fn from(h: &Heatmap) -> Self {
        Self {
            data: Matrix(h.data.clone()),
            column_labels: h.column_labels.clone(),
            gradient: h.gradient,
            range_min: h.range_min,
            range_max: h.range_max,
            cell_mode: h.cell_mode.clone(),
            cell_width: h.effective_cell_width(),
            gap_x: h.gap_x,
            gap_y: h.gap_y,
            show_values: h.show_values,
            precision: h.precision,
        }
    }
}

/// Precomputed render output.
#[derive(Clone, Debug)]
pub(crate) struct HeatmapRenderOutput {
    pub data_lines: Vec<Vec<Span>>,
    pub header_line: Option<Vec<Span>>,
    pub total_data_rows: usize,
    pub value_min: f64,
    pub value_max: f64,
}

/// Runtime node for a heatmap widget.
#[derive(Clone)]
pub struct HeatmapNode {
    pub(crate) paint: crate::render::renderers::PaintDiagram<Self>,
    pub row_labels: Arc<[Arc<str>]>,
    pub column_labels: Arc<[Arc<str>]>,
    pub gradient: ColorGradient,
    pub cell_mode: HeatmapCellMode,
    pub cell_width: u16,
    pub gap_x: u16,
    pub gap_y: u16,
    pub legend_gap: u16,
    pub legend_spacing: u16,
    pub legend_width: HeatmapLegendWidth,
    pub show_values: bool,
    pub show_legend: bool,
    pub style: Style,
    pub label_style: Style,
    pub legend_style: Style,
    pub padding: Padding,
    pub border: bool,
    pub border_style: BorderStyle,
    pub(crate) output: Arc<HeatmapRenderOutput>,
    pub(super) inputs: Option<SpanInputs>,
    pub(crate) precision: Option<u8>,
}

impl Default for HeatmapNode {
    fn default() -> Self {
        Self {
            paint: crate::render::renderers::heatmap::render_heatmap,
            row_labels: Arc::from([]),
            column_labels: Arc::from([]),
            gradient: ColorGradient::new(Color::Rgb(60, 179, 113), Color::Rgb(226, 82, 87)),
            cell_mode: HeatmapCellMode::Background,
            cell_width: 4,
            gap_x: 0,
            gap_y: 0,
            legend_gap: 0,
            legend_spacing: 0,
            legend_width: HeatmapLegendWidth::Grid,
            show_values: false,
            show_legend: false,
            style: Style::default(),
            label_style: Style::default(),
            legend_style: Style::default(),
            padding: Padding::default(),
            border: false,
            border_style: BorderStyle::Plain,
            output: Arc::new(HeatmapRenderOutput {
                data_lines: Vec::new(),
                header_line: None,
                total_data_rows: 0,
                value_min: 0.0,
                value_max: 1.0,
            }),
            inputs: None,
            precision: None,
        }
    }
}

impl From<Heatmap> for HeatmapNode {
    fn from(heatmap: Heatmap) -> Self {
        let mut node = Self::default();
        super::reconcile_heatmap_node(&heatmap, &mut node);
        node
    }
}

impl HeatmapNode {
    pub(crate) fn matrix(&self) -> &[Vec<f64>] {
        self.inputs.as_ref().map_or(&[], |inputs| &inputs.data.0)
    }
}

impl WidgetNode for HeatmapNode {}

pub(super) fn build_render_output(heatmap: &SpanInputs) -> HeatmapRenderOutput {
    let rows = heatmap.data.0.len();
    let cols = heatmap
        .data
        .0
        .iter()
        .map(|row| row.len())
        .max()
        .unwrap_or(0);

    if rows == 0 || cols == 0 {
        return HeatmapRenderOutput {
            data_lines: Vec::new(),
            header_line: None,
            total_data_rows: 0,
            value_min: 0.0,
            value_max: 1.0,
        };
    }

    // Resolve range from data or explicit bounds.
    let (value_min, value_max) = resolve_range(heatmap);
    let cell_width = heatmap.cell_width;
    let row_stride = heatmap.gap_y as usize + 1;
    let mut data_lines = Vec::with_capacity(rows.saturating_mul(row_stride));
    for (row_idx, row) in heatmap.data.0.iter().enumerate() {
        let mut spans = Vec::with_capacity(cols.saturating_mul(2));
        for col_idx in 0..cols {
            if let Some(value) = row.get(col_idx).copied().filter(|v| v.is_finite()) {
                let t = normalize(value, value_min, value_max);
                let color = heatmap.gradient.color_at(t);
                spans.push(render_cell_span(heatmap, value, color, cell_width));
            } else {
                spans.push(Span::new(NumberFormat::default().fit(f64::NAN, cell_width)));
            }
            if col_idx + 1 < cols && heatmap.gap_x > 0 {
                spans.push(Span::new(" ".repeat(heatmap.gap_x as usize)));
            }
        }
        data_lines.push(spans);
        if row_idx + 1 < rows {
            for _ in 0..heatmap.gap_y {
                data_lines.push(Vec::new());
            }
        }
    }
    let header_line = build_header_line(&heatmap.column_labels, cell_width, cols, heatmap.gap_x);
    let total_data_rows = rows
        .saturating_mul(row_stride)
        .saturating_sub(heatmap.gap_y as usize);

    HeatmapRenderOutput {
        data_lines,
        header_line,
        total_data_rows,
        value_min,
        value_max,
    }
}

fn resolve_range(heatmap: &SpanInputs) -> (f64, f64) {
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    for row in heatmap.data.0.iter() {
        for &value in row {
            if value.is_finite() {
                min = min.min(value);
                max = max.max(value);
            }
        }
    }
    if let Some(explicit_min) = heatmap.range_min {
        min = explicit_min;
    }
    if let Some(explicit_max) = heatmap.range_max {
        max = explicit_max;
    }
    if !min.is_finite() || !max.is_finite() {
        return (0.0, 1.0);
    }
    if (max - min).abs() < f64::EPSILON {
        (min, min + 1.0)
    } else {
        (min, max)
    }
}

fn render_cell_span(heatmap: &SpanInputs, value: f64, color: Color, cell_width: u16) -> Span {
    match &heatmap.cell_mode {
        HeatmapCellMode::Background => Span {
            content: if heatmap.show_values {
                let digits = heatmap.precision.unwrap_or_else(|| {
                    if value.abs() >= 100.0 {
                        0
                    } else if value.abs() < 0.1 && value != 0.0 {
                        2
                    } else {
                        1
                    }
                });
                Arc::from(NumberFormat::fixed(digits).fit(value, cell_width))
            } else {
                Arc::from(" ".repeat(cell_width as usize))
            },
            style: Style {
                bg: Some(color.into()),
                ..Style::default()
            },
            row_style_policy: RowStylePolicy::Full,
        },
        HeatmapCellMode::Glyph(glyph) => Span {
            content: Arc::from(center_glyph(glyph.as_ref(), cell_width)),
            style: Style {
                bg: Some(color.into()),
                ..Style::default()
            },
            row_style_policy: RowStylePolicy::Full,
        },
        HeatmapCellMode::GlyphForeground(glyph) => Span {
            content: Arc::from(center_glyph(glyph.as_ref(), cell_width)),
            style: Style {
                fg: Some(color.into()),
                ..Style::default()
            },
            row_style_policy: RowStylePolicy::Full,
        },
    }
}

fn center_glyph(glyph: &str, width: u16) -> String {
    let width = width as usize;
    if width == 0 {
        return String::new();
    }

    let glyph_width = UnicodeWidthStr::width(glyph).max(1);
    let glyph_width = glyph_width.min(width);
    let left = (width.saturating_sub(glyph_width)) / 2;
    let right = width.saturating_sub(left + glyph_width);

    let mut out = String::with_capacity(width);
    out.push_str(&" ".repeat(left));
    out.push_str(glyph);
    out.push_str(&" ".repeat(right));
    out
}

fn build_header_line(
    labels: &[Arc<str>],
    cell_width: u16,
    cols: usize,
    gap_x: u16,
) -> Option<Vec<Span>> {
    if labels.is_empty() {
        return None;
    }

    let mut spans = Vec::with_capacity(cols.saturating_mul(2));
    for col_idx in 0..cols {
        let label = labels.get(col_idx).map(Arc::as_ref).unwrap_or("");
        spans.push(Span::new(fit_cell_text(label, cell_width)));
        if col_idx + 1 < cols && gap_x > 0 {
            spans.push(Span::new(" ".repeat(gap_x as usize)));
        }
    }
    Some(spans)
}

fn fit_cell_text(text: &str, width: u16) -> String {
    let width = width as usize;
    if width == 0 {
        return String::new();
    }

    let content = crate::utils::text::truncate_end_with_ellipsis(text, width);
    let padding = width.saturating_sub(content.width());
    format!("{content}{}", " ".repeat(padding))
}
