use tui_lipan::prelude::*;

use super::{PreviewHooks, PropControl, PropSpec, WidgetDemo, WidgetId, WidgetMeta, cycle_index};

const SPARKLINE_VARIANTS: &[(&str, &str, SparklineVariant)] = &[
    ("Bars", "SparklineVariant::Bars", SparklineVariant::Bars),
    (
        "Braille",
        "SparklineVariant::Braille",
        SparklineVariant::Braille,
    ),
    ("Line", "SparklineVariant::Line", SparklineVariant::Line),
];

const SPARKLINE_VARIANT_LABELS: &[&str] = &["Bars", "Braille", "Line"];

const OVERFLOW_MODES: &[(&str, &str, Overflow)] = &[
    ("Auto", "Overflow::Auto", Overflow::Auto),
    ("Ellipsis", "Overflow::Ellipsis", Overflow::Ellipsis),
    ("Wrap", "Overflow::Wrap", Overflow::Wrap),
    ("Clip", "Overflow::Clip", Overflow::Clip),
];

const OVERFLOW_LABELS: &[&str] = &["Auto", "Ellipsis", "Wrap", "Clip"];

// ---------------------------------------------------------------------------
// Sparkline
// ---------------------------------------------------------------------------

pub(super) const SPARKLINE: WidgetMeta = WidgetMeta {
    id: WidgetId::Sparkline,
    name: "Sparkline",
    category: "Display",
    summary: "Inline trend chart in bars, braille or line mode",
    keywords: "sparkline chart graph trend bars braille line",
    create: || Box::new(SparklineDemo::default()),
};

#[derive(Debug)]
struct SparklineDemo {
    last_sample: u8,
    variant_idx: usize,
    mirror_x: bool,
}

impl Default for SparklineDemo {
    fn default() -> Self {
        Self {
            last_sample: 65,
            variant_idx: 0,
            mirror_x: false,
        }
    }
}

impl WidgetDemo for SparklineDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "last_sample",
                label: "Last sample",
                control: PropControl::Range {
                    value: i32::from(self.last_sample),
                    min: 0,
                    max: 100,
                    step: 5,
                },
            },
            PropSpec {
                id: "variant",
                label: "Variant",
                control: PropControl::Choice {
                    selected: self.variant_idx,
                    options: SPARKLINE_VARIANT_LABELS,
                },
            },
            PropSpec {
                id: "mirror_x",
                label: "Mirror X",
                control: PropControl::Bool(self.mirror_x),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        if prop_id == "mirror_x" {
            self.mirror_x = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "last_sample" {
            self.last_sample = value.clamp(0, 100) as u8;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "variant" {
            cycle_index(&mut self.variant_idx, delta, SPARKLINE_VARIANTS.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.mirror_x = !self.mirror_x;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let samples = [
            14,
            56,
            22,
            38,
            67,
            45,
            80,
            57,
            48,
            71,
            16,
            u64::from(self.last_sample),
        ];
        let mut spark = Sparkline::new(samples).max(100).mirror_x(self.mirror_x);
        if self.variant_idx != 0 {
            spark = spark.variant(SPARKLINE_VARIANTS[self.variant_idx].2);
        }
        spark.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut body = format!(
            "    let samples = [14, 56, 22, 38, 67, 45, 80, 57, 48, 71, 16, {}];\n    Sparkline::new(samples)\n        .max(100)\n        .mirror_x({})",
            self.last_sample, self.mirror_x
        );
        if self.variant_idx != 0 {
            body.push_str(&format!(
                "\n        .variant({})",
                SPARKLINE_VARIANTS[self.variant_idx].1
            ));
        }
        format!("{{\n{body}\n}}")
    }
}

// ---------------------------------------------------------------------------
// Text
// ---------------------------------------------------------------------------

pub(super) const TEXT: WidgetMeta = WidgetMeta {
    id: WidgetId::Text,
    name: "Text",
    category: "Display",
    summary: "Styled text label with weight and overflow controls",
    keywords: "text label typography heading bold dim italic wrap",
    create: || Box::new(TextDemo::default()),
};

#[derive(Debug)]
struct TextDemo {
    content: String,
    bold: bool,
    dim: bool,
    italic: bool,
    overflow_idx: usize,
}

impl Default for TextDemo {
    fn default() -> Self {
        Self {
            content: "Build 65".to_owned(),
            bold: false,
            dim: true,
            italic: false,
            overflow_idx: 0,
        }
    }
}

impl WidgetDemo for TextDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "content",
                label: "Content",
                control: PropControl::Text(self.content.clone()),
            },
            PropSpec {
                id: "bold",
                label: "Bold",
                control: PropControl::Bool(self.bold),
            },
            PropSpec {
                id: "dim",
                label: "Dim",
                control: PropControl::Bool(self.dim),
            },
            PropSpec {
                id: "italic",
                label: "Italic",
                control: PropControl::Bool(self.italic),
            },
            PropSpec {
                id: "overflow",
                label: "Overflow",
                control: PropControl::Choice {
                    selected: self.overflow_idx,
                    options: OVERFLOW_LABELS,
                },
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "bold" => {
                self.bold = value;
                if value {
                    self.dim = false;
                }
            }
            "dim" => {
                self.dim = value;
                if value {
                    self.bold = false;
                }
            }
            "italic" => self.italic = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "overflow" {
            cycle_index(&mut self.overflow_idx, delta, OVERFLOW_MODES.len());
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "content" {
            self.content = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.bold = !self.bold;
        self.dim = !self.bold;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut style = Style::new();
        if self.bold {
            style = style.bold();
        }
        if self.dim {
            style = style.dim();
        }
        if self.italic {
            style = style.italic();
        }
        let mut text = Text::new(self.content.clone());
        if self.bold || self.dim || self.italic {
            text = text.style(style);
        }
        if self.overflow_idx != 0 {
            text = text.overflow(OVERFLOW_MODES[self.overflow_idx].2);
        }
        text.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!("Text::new({:?})", self.content);
        if self.bold || self.dim || self.italic {
            let mut chain = String::from("Style::new()");
            if self.bold {
                chain.push_str(".bold()");
            }
            if self.dim {
                chain.push_str(".dim()");
            }
            if self.italic {
                chain.push_str(".italic()");
            }
            code.push_str(&format!("\n    .style({chain})"));
        }
        if self.overflow_idx != 0 {
            code.push_str(&format!(
                "\n    .overflow({})",
                OVERFLOW_MODES[self.overflow_idx].1
            ));
        }
        code
    }
}

// ---------------------------------------------------------------------------
// DocumentView
// ---------------------------------------------------------------------------

pub(super) const DOCUMENT_VIEW: WidgetMeta = WidgetMeta {
    id: WidgetId::DocumentView,
    name: "DocumentView",
    category: "Display",
    summary: "Read-only document viewer with wrap and line numbers",
    keywords: "document markdown prose viewer text lines",
    create: || Box::new(DocumentViewDemo::default()),
};

#[derive(Debug)]
struct DocumentViewDemo {
    heading: String,
    wrap: bool,
    line_numbers: bool,
    border: bool,
}

impl Default for DocumentViewDemo {
    fn default() -> Self {
        Self {
            heading: "Release Notes".to_owned(),
            wrap: true,
            line_numbers: false,
            border: true,
        }
    }
}

fn document_view_body(heading: &str) -> String {
    format!(
        "{heading}\n\nScrollable plain-text viewer with soft wrapping and optional line numbers.\n\nFor formatted prose, enable the markdown feature and call .markdown()."
    )
}

impl WidgetDemo for DocumentViewDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "heading",
                label: "Heading",
                control: PropControl::Text(self.heading.clone()),
            },
            PropSpec {
                id: "wrap",
                label: "Wrap lines",
                control: PropControl::Bool(self.wrap),
            },
            PropSpec {
                id: "line_numbers",
                label: "Line numbers",
                control: PropControl::Bool(self.line_numbers),
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "wrap" => self.wrap = value,
            "line_numbers" => self.line_numbers = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn set_text(&mut self, prop_id: &str, value: String) {
        if prop_id == "heading" {
            self.heading = value;
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.wrap = !self.wrap;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let body = document_view_body(&self.heading);
        let mut doc = DocumentView::new(body).wrap(self.wrap);
        if self.line_numbers {
            doc = doc.line_numbers(true);
        }
        if self.border {
            doc = doc.border(true);
        }
        doc.into()
    }

    fn emit_widget_code(&self) -> String {
        let body = document_view_body(&self.heading);
        let mut code = format!("DocumentView::new({body:?})\n    .wrap({})", self.wrap);
        if self.line_numbers {
            code.push_str("\n    .line_numbers(true)");
        }
        if self.border {
            code.push_str("\n    .border(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Chart
// ---------------------------------------------------------------------------

const CHART_MODES: &[(&str, &str, ChartSeriesMode)] = &[
    ("Line", "ChartSeriesMode::Line", ChartSeriesMode::Line),
    (
        "Braille",
        "ChartSeriesMode::Braille",
        ChartSeriesMode::Braille,
    ),
    ("Bars", "ChartSeriesMode::Bars", ChartSeriesMode::Bars),
];

const CHART_MODE_LABELS: &[&str] = &["Line", "Braille", "Bars"];

pub(super) const CHART: WidgetMeta = WidgetMeta {
    id: WidgetId::Chart,
    name: "Chart",
    category: "Display",
    summary: "Multi-series plot with line, braille or bar modes, grid and legend",
    keywords: "chart plot graph series line braille bars metrics telemetry",
    create: || Box::new(ChartDemo::default()),
};

#[derive(Debug)]
struct ChartDemo {
    mode_idx: usize,
    show_grid: bool,
    show_legend: bool,
    border: bool,
}

impl Default for ChartDemo {
    fn default() -> Self {
        Self {
            mode_idx: 1,
            show_grid: true,
            show_legend: true,
            border: false,
        }
    }
}

impl WidgetDemo for ChartDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "mode",
                label: "Series mode",
                control: PropControl::Choice {
                    selected: self.mode_idx,
                    options: CHART_MODE_LABELS,
                },
            },
            PropSpec {
                id: "show_grid",
                label: "Show grid",
                control: PropControl::Bool(self.show_grid),
            },
            PropSpec {
                id: "show_legend",
                label: "Show legend",
                control: PropControl::Bool(self.show_legend),
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_grid" => self.show_grid = value,
            "show_legend" => self.show_legend = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "mode" {
            cycle_index(&mut self.mode_idx, delta, CHART_MODES.len());
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("mode", 1);
    }

    fn preferred_preview_height(&self) -> u16 {
        8
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut p50 = ChartSeries::new("p50", [18.0, 22.0, 19.0, 26.0, 31.0, 28.0, 34.0])
            .style(Style::new().fg(Color::Cyan));
        let mut p95 = ChartSeries::new("p95", [42.0, 48.0, 44.0, 56.0, 62.0, 58.0, 68.0])
            .style(Style::new().fg(Color::Yellow));
        if self.mode_idx != 0 {
            let mode = CHART_MODES[self.mode_idx].2;
            p50 = p50.mode(mode);
            p95 = p95.mode(mode);
        }
        let mut chart = Chart::new()
            .series([p50, p95])
            .y_axis(ChartAxis::new().precision(0))
            .height(Length::Flex(1));
        if !self.show_grid {
            chart = chart.show_grid(false);
        }
        if !self.show_legend {
            chart = chart.show_legend(false);
        }
        if self.border {
            chart = chart.border(true);
        }
        chart.into()
    }

    fn emit_widget_code(&self) -> String {
        let mode_line = if self.mode_idx != 0 {
            format!("\n            .mode({})", CHART_MODES[self.mode_idx].1)
        } else {
            String::new()
        };
        let mut code = format!(
            "Chart::new()\n    .series([\n        ChartSeries::new(\"p50\", [18.0, 22.0, 19.0, 26.0, 31.0, 28.0, 34.0])\n            .style(Style::new().fg(Color::Cyan)){mode_line},\n        ChartSeries::new(\"p95\", [42.0, 48.0, 44.0, 56.0, 62.0, 58.0, 68.0])\n            .style(Style::new().fg(Color::Yellow)){mode_line},\n    ])\n    .y_axis(ChartAxis::new().precision(0))\n    .height(Length::Flex(1))"
        );
        if !self.show_grid {
            code.push_str("\n    .show_grid(false)");
        }
        if !self.show_legend {
            code.push_str("\n    .show_legend(false)");
        }
        if self.border {
            code.push_str("\n    .border(true)");
        }
        code
    }
}

// ---------------------------------------------------------------------------
// Heatmap
// ---------------------------------------------------------------------------

const HEATMAP_CELL_MODE_LABELS: &[&str] = &["Background", "Glyph (▪)", "Foreground (●)"];

fn heatmap_cell_mode_by_index(index: usize) -> (&'static str, tui_lipan::HeatmapCellMode) {
    match index {
        1 => (
            "tui_lipan::HeatmapCellMode::Glyph(\"▪\".into())",
            tui_lipan::HeatmapCellMode::Glyph("▪".into()),
        ),
        2 => (
            "tui_lipan::HeatmapCellMode::GlyphForeground(\"●\".into())",
            tui_lipan::HeatmapCellMode::GlyphForeground("●".into()),
        ),
        _ => (
            "tui_lipan::HeatmapCellMode::Background",
            tui_lipan::HeatmapCellMode::Background,
        ),
    }
}

pub(super) const HEATMAP: WidgetMeta = WidgetMeta {
    id: WidgetId::Heatmap,
    name: "Heatmap",
    category: "Display",
    summary: "2D color-graded matrix with labels, values and legend",
    keywords: "heatmap matrix grid density color scale latency chart",
    create: || Box::new(HeatmapDemo::default()),
};

#[derive(Debug)]
struct HeatmapDemo {
    show_values: bool,
    show_legend: bool,
    cell_mode_idx: usize,
    border: bool,
}

impl Default for HeatmapDemo {
    fn default() -> Self {
        Self {
            show_values: true,
            show_legend: true,
            cell_mode_idx: 0,
            border: false,
        }
    }
}

impl WidgetDemo for HeatmapDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "show_values",
                label: "Show values",
                control: PropControl::Bool(self.show_values),
            },
            PropSpec {
                id: "show_legend",
                label: "Show legend",
                control: PropControl::Bool(self.show_legend),
            },
            PropSpec {
                id: "cell_mode",
                label: "Cell mode",
                control: PropControl::Choice {
                    selected: self.cell_mode_idx,
                    options: HEATMAP_CELL_MODE_LABELS,
                },
            },
            PropSpec {
                id: "border",
                label: "Border",
                control: PropControl::Bool(self.border),
            },
        ]
    }

    fn set_bool(&mut self, prop_id: &str, value: bool) {
        match prop_id {
            "show_values" => self.show_values = value,
            "show_legend" => self.show_legend = value,
            "border" => self.border = value,
            _ => {}
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        if prop_id == "cell_mode" {
            cycle_index(
                &mut self.cell_mode_idx,
                delta,
                HEATMAP_CELL_MODE_LABELS.len(),
            );
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.show_values = !self.show_values;
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut heatmap = Heatmap::new([
            [12.0, 28.0, 64.0, 41.0],
            [18.0, 35.0, 82.0, 54.0],
            [8.0, 14.0, 26.0, 19.0],
        ])
        .row_labels(["api", "db", "cdn"])
        .column_labels(["00h", "06h", "12h", "18h"])
        .precision(0);
        if self.cell_mode_idx != 0 {
            heatmap = heatmap.cell_mode(heatmap_cell_mode_by_index(self.cell_mode_idx).1);
        }
        if self.show_values {
            heatmap = heatmap.show_values(true);
        }
        if self.show_legend {
            heatmap = heatmap.show_legend(true);
        }
        if self.border {
            heatmap = heatmap.border(true);
        }
        heatmap.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = String::from(
            "Heatmap::new([\n    [12.0, 28.0, 64.0, 41.0],\n    [18.0, 35.0, 82.0, 54.0],\n    [8.0, 14.0, 26.0, 19.0],\n])\n.row_labels([\"api\", \"db\", \"cdn\"])\n.column_labels([\"00h\", \"06h\", \"12h\", \"18h\"])\n.precision(0)",
        );
        if self.cell_mode_idx != 0 {
            code.push_str(&format!(
                "\n.cell_mode({})",
                heatmap_cell_mode_by_index(self.cell_mode_idx).0
            ));
        }
        if self.show_values {
            code.push_str("\n.show_values(true)");
        }
        if self.show_legend {
            code.push_str("\n.show_legend(true)");
        }
        if self.border {
            code.push_str("\n.border(true)");
        }
        code
    }
}
