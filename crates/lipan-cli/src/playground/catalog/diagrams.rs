use tui_lipan::FlowchartTheme;
use tui_lipan::prelude::*;

use super::{PreviewHooks, PropControl, PropSpec, WidgetDemo, WidgetId, WidgetMeta, cycle_index};

const FLOW_DIRECTIONS: &[(&str, &str, FlowDirection)] = &[
    (
        "LeftRight",
        "FlowDirection::LeftRight",
        FlowDirection::LeftRight,
    ),
    ("TopDown", "FlowDirection::TopDown", FlowDirection::TopDown),
    (
        "RightLeft",
        "FlowDirection::RightLeft",
        FlowDirection::RightLeft,
    ),
    (
        "BottomUp",
        "FlowDirection::BottomUp",
        FlowDirection::BottomUp,
    ),
];

const FLOW_DIRECTION_LABELS: &[&str] = &["LeftRight", "TopDown", "RightLeft", "BottomUp"];

const FLOWCHART_THEME_LABELS: &[&str] = &["Classic", "Minimal", "Ascii"];

fn flowchart_theme_by_index(index: usize) -> (&'static str, FlowchartTheme) {
    match index {
        1 => (
            "tui_lipan::FlowchartTheme::minimal()",
            FlowchartTheme::minimal(),
        ),
        2 => (
            "tui_lipan::FlowchartTheme::ascii()",
            FlowchartTheme::ascii(),
        ),
        _ => (
            "tui_lipan::FlowchartTheme::classic()",
            FlowchartTheme::classic(),
        ),
    }
}

// ---------------------------------------------------------------------------
// Flowchart
// ---------------------------------------------------------------------------

pub(super) const FLOWCHART: WidgetMeta = WidgetMeta {
    id: WidgetId::Flowchart,
    name: "Flowchart",
    category: "Diagrams",
    summary: "Directed flowchart with node shapes, themes and layout direction",
    keywords: "flowchart diagram graph nodes edges mermaid pipeline",
    create: || Box::new(FlowchartDemo::default()),
};

#[derive(Debug)]
struct FlowchartDemo {
    direction_idx: usize,
    theme_idx: usize,
    layer_gap: u8,
    border: bool,
}

impl Default for FlowchartDemo {
    fn default() -> Self {
        Self {
            direction_idx: 0,
            theme_idx: 0,
            layer_gap: 4,
            border: true,
        }
    }
}

impl WidgetDemo for FlowchartDemo {
    fn prop_specs(&self) -> Vec<PropSpec> {
        vec![
            PropSpec {
                id: "direction",
                label: "Direction",
                control: PropControl::Choice {
                    selected: self.direction_idx,
                    options: FLOW_DIRECTION_LABELS,
                },
            },
            PropSpec {
                id: "theme",
                label: "Theme",
                control: PropControl::Choice {
                    selected: self.theme_idx,
                    options: FLOWCHART_THEME_LABELS,
                },
            },
            PropSpec {
                id: "layer_gap",
                label: "Layer gap",
                control: PropControl::Range {
                    value: i32::from(self.layer_gap),
                    min: 1,
                    max: 5,
                    step: 1,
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
        if prop_id == "border" {
            self.border = value;
        }
    }

    fn set_range(&mut self, prop_id: &str, value: i32) {
        if prop_id == "layer_gap" {
            self.layer_gap = value.clamp(1, 5) as u8;
        }
    }

    fn cycle_choice(&mut self, prop_id: &str, delta: isize) {
        match prop_id {
            "direction" => cycle_index(&mut self.direction_idx, delta, FLOW_DIRECTIONS.len()),
            "theme" => cycle_index(&mut self.theme_idx, delta, FLOWCHART_THEME_LABELS.len()),
            _ => {}
        }
    }

    fn toggle_primary_variant(&mut self) {
        self.cycle_choice("direction", 1);
    }

    fn preferred_preview_height(&self) -> u16 {
        7
    }

    fn reset(&mut self) {
        *self = Self::default();
    }

    fn build_widget_element(&self, _hooks: &PreviewHooks) -> Element {
        let mut chart = Flowchart::new(FLOW_DIRECTIONS[self.direction_idx].2)
            .node("in", "Build", NodeShape::Stadium)
            .node("check", "Pass?", NodeShape::Diamond)
            .node("ship", "Ship", NodeShape::Round)
            .edge(FlowchartEdge::solid("in", "check"))
            .edge(FlowchartEdge::solid("check", "ship").label("ok"));
        if self.theme_idx != 0 {
            chart = chart.theme(flowchart_theme_by_index(self.theme_idx).1);
        }
        if self.layer_gap != 3 {
            chart = chart.layer_gap(u16::from(self.layer_gap));
        }
        if self.border {
            chart = chart.border(true);
        }
        chart.into()
    }

    fn emit_widget_code(&self) -> String {
        let mut code = format!(
            "Flowchart::new({})\n    .node(\"in\", \"Build\", NodeShape::Stadium)\n    .node(\"check\", \"Pass?\", NodeShape::Diamond)\n    .node(\"ship\", \"Ship\", NodeShape::Round)\n    .edge(FlowchartEdge::solid(\"in\", \"check\"))\n    .edge(FlowchartEdge::solid(\"check\", \"ship\").label(\"ok\"))",
            FLOW_DIRECTIONS[self.direction_idx].1
        );
        if self.theme_idx != 0 {
            code.push_str(&format!(
                "\n    .theme({})",
                flowchart_theme_by_index(self.theme_idx).0
            ));
        }
        if self.layer_gap != 3 {
            code.push_str(&format!("\n    .layer_gap({})", self.layer_gap));
        }
        if self.border {
            code.push_str("\n    .border(true)");
        }
        code
    }
}
