use tui_lipan::FlowchartTheme;
use tui_lipan::prelude::*;

use super::choice::ChoiceDemo;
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

pub(super) const GRAPH: WidgetMeta = WidgetMeta {
    id: WidgetId::Graph,
    name: "Graph",
    category: "Diagrams",
    summary: "Rooted tree with adjustable layout direction",
    keywords: "tree nodes parent children edges",
    create: || {
        ChoiceDemo::boxed(
            ("Root", "App"),
            "Direction",
            &["Top down", "Left to right"],
            &[GraphDirection::TopDown, GraphDirection::LeftRight],
            9,
            |root, direction| {
                let graph = Graph::new().root(
                    GraphNode::new(root).children([GraphNode::new("Web"), GraphNode::new("CLI")]),
                );
                match direction {
                    GraphDirection::TopDown => graph.into(),
                    GraphDirection::LeftRight => graph.direction(direction).into(),
                }
            },
            |root, direction| {
                let mut code = format!(
                    "Graph::new()\n    .root(GraphNode::new({root:?})\n        .children([GraphNode::new(\"Web\"), GraphNode::new(\"CLI\")]))"
                );
                if direction == GraphDirection::LeftRight {
                    code.push_str("\n    .direction(GraphDirection::LeftRight)");
                }
                code
            },
        )
    },
};

pub(super) const SEQUENCE: WidgetMeta = WidgetMeta {
    id: WidgetId::SequenceDiagram,
    name: "SequenceDiagram",
    category: "Diagrams",
    summary: "Request and response with optional numbering",
    keywords: "sequence participants messages trace",
    create: || {
        ChoiceDemo::boxed(
            ("Request", "GET /"),
            "Numbering",
            &["Off", "On"],
            &[false, true],
            11,
            |request, numbered| {
                let diagram = SequenceDiagram::new()
                    .participant("App")
                    .participant("API")
                    .message(SequenceMessage::sync("App", "API", request))
                    .message(SequenceMessage::reply("API", "App", "200 OK"));
                if numbered {
                    diagram.autonumber(true).into()
                } else {
                    diagram.into()
                }
            },
            |request, numbered| {
                let mut code = format!(
                    "SequenceDiagram::new()\n    .participant(\"App\")\n    .participant(\"API\")\n    .message(SequenceMessage::sync(\"App\", \"API\", {request:?}))\n    .message(SequenceMessage::reply(\"API\", \"App\", \"200 OK\"))"
                );
                if numbered {
                    code.push_str("\n    .autonumber(true)");
                }
                code
            },
        )
    },
};

pub(super) const CLASS: WidgetMeta = WidgetMeta {
    id: WidgetId::ClassDiagram,
    name: "ClassDiagram",
    category: "Diagrams",
    summary: "UML classes and a labeled relation",
    keywords: "uml class dependency association composition",
    create: || {
        ChoiceDemo::boxed(
            ("Label", "owns"),
            "Relation",
            &["Composition", "Association", "Dependency"],
            &[
                ClassRelationKind::Composition,
                ClassRelationKind::Association,
                ClassRelationKind::Dependency,
            ],
            14,
            |label, kind| {
                ClassDiagram::new()
                    .class("Book")
                    .class("Page")
                    .add_relation(tui_lipan::ClassRelation::new("Book", "Page", kind).label(label))
                    .into()
            },
            |label, kind| {
                format!(
                    "ClassDiagram::new()\n    .class(\"Book\")\n    .class(\"Page\")\n    .add_relation(tui_lipan::ClassRelation::new(\n        \"Book\", \"Page\", ClassRelationKind::{kind:?},\n    ).label({label:?}))"
                )
            },
        )
    },
};

pub(super) const STATE: WidgetMeta = WidgetMeta {
    id: WidgetId::StateDiagram,
    name: "StateDiagram",
    category: "Diagrams",
    summary: "State transition with current-state emphasis",
    keywords: "uml state machine transition",
    create: || {
        ChoiceDemo::boxed(
            ("Transition", "run"),
            "Current state",
            &["Idle", "Busy"],
            &["Idle", "Busy"],
            10,
            |label, state| {
                StateDiagram::new()
                    .state("Idle")
                    .state("Busy")
                    .transition("Idle", "Busy", Some(label.into()))
                    .current_state(state)
                    .into()
            },
            |label, state| {
                format!(
                    "StateDiagram::new()\n    .state(\"Idle\")\n    .state(\"Busy\")\n    .transition(\"Idle\", \"Busy\", Some({label:?}.into()))\n    .current_state({state:?})"
                )
            },
        )
    },
};

pub(super) const ER: WidgetMeta = WidgetMeta {
    id: WidgetId::ErDiagram,
    name: "ErDiagram",
    category: "Diagrams",
    summary: "Entity relationship with adjustable cardinality",
    keywords: "database erd schema crow foot",
    create: || {
        ChoiceDemo::boxed(
            ("Label", "places"),
            "Orders per user",
            &["Zero or more", "Exactly one", "One or more"],
            &[
                ErCardinality::ZeroOrMore,
                ErCardinality::ExactlyOne,
                ErCardinality::OneOrMore,
            ],
            14,
            |label, orders| {
                ErDiagram::new()
                    .entity("User")
                    .entity("Order")
                    .relation(
                        "User",
                        "Order",
                        ErCardinality::ExactlyOne,
                        orders,
                        Some(label.into()),
                    )
                    .into()
            },
            |label, orders| {
                format!(
                    "ErDiagram::new()\n    .entity(\"User\")\n    .entity(\"Order\")\n    .relation(\n        \"User\", \"Order\", ErCardinality::ExactlyOne,\n        ErCardinality::{orders:?}, Some({label:?}.into()),\n    )"
                )
            },
        )
    },
};

pub(super) const GANTT: WidgetMeta = WidgetMeta {
    id: WidgetId::GanttDiagram,
    name: "GanttDiagram",
    category: "Diagrams",
    summary: "Schedule with a dependent release milestone",
    keywords: "tasks schedule timeline duration project",
    create: || {
        ChoiceDemo::boxed(
            ("Task", "Build"),
            "Duration",
            &["3 days", "7 days", "14 days"],
            &[3, 7, 14],
            8,
            |task, days| {
                GanttDiagram::new()
                    .section(
                        GanttSection::new("Release")
                            .task(
                                GanttTask::new(task)
                                    .id("build")
                                    .start_date(tui_lipan::GanttDate::new(2026, 5, 1))
                                    .duration_days(days),
                            )
                            .task(GanttTask::new("Ship").after("build").milestone()),
                    )
                    .into()
            },
            |task, days| {
                format!(
                    "GanttDiagram::new()\n    .section(GanttSection::new(\"Release\")\n        .task(GanttTask::new({task:?})\n            .id(\"build\")\n            .start_date(tui_lipan::GanttDate::new(2026, 5, 1))\n            .duration_days({days}))\n        .task(GanttTask::new(\"Ship\").after(\"build\").milestone()))"
                )
            },
        )
    },
};
