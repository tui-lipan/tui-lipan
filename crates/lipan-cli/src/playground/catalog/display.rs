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
