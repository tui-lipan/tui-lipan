//! Use full model labels, never clipped glyphs or layout-reversed edges.
use crate::core::node::NodeKind;
use crate::widgets::{ErCardinality, GanttTaskStart, SequenceItemPath, SequenceStep};
use std::collections::HashMap;
use std::sync::Arc;

pub(super) fn interactive(kind: &NodeKind) -> bool {
    matches!(
        kind,
        NodeKind::Graph(_)
            | NodeKind::Flowchart(_)
            | NodeKind::StateDiagram(_)
            | NodeKind::SequenceDiagram(_)
    )
}

fn relation(from: &str, to: &str, label: Option<&str>) -> String {
    match label {
        Some(text) => format!("{from} → {to} ({text})"),
        None => format!("{from} → {to}"),
    }
}

fn cardinality(value: ErCardinality) -> &'static str {
    match value {
        ErCardinality::ZeroOrOne => "zero or one",
        ErCardinality::ExactlyOne => "exactly one",
        ErCardinality::ZeroOrMore => "zero or more",
        ErCardinality::OneOrMore => "one or more",
    }
}

fn named_edges<'a>(
    nodes: impl Iterator<Item = (&'a str, &'a str)>,
    edges: impl Iterator<Item = (&'a str, &'a str, Option<&'a str>)>,
    target: Option<&str>,
) -> Vec<String> {
    let mut lines = Vec::new();
    let mut labels = HashMap::new();
    for (id, label) in nodes {
        labels.insert(id, label);
        if target.is_none_or(|key| key == id) {
            lines.push(if id == label {
                label.to_owned()
            } else {
                format!("{label} ({id})")
            });
        }
    }
    for (from, to, label) in edges {
        if target.is_none_or(|id| id == from || id == to) {
            lines.push(relation(
                labels.get(from).copied().unwrap_or(from),
                labels.get(to).copied().unwrap_or(to),
                label,
            ));
        }
    }
    lines
}

/// The value follows the cursor. The description retains the full diagram.
pub(super) fn summary(kind: &NodeKind, cursor: bool) -> Option<String> {
    let mut lines = Vec::new();
    match kind {
        NodeKind::Graph(graph) => {
            if let Some(root) = &graph.root {
                if cursor {
                    let path = graph.current_focused_path_or_first()?;
                    let mut current = root;
                    let mut parent = None;
                    for &index in path.segments() {
                        parent = Some(current);
                        current = current.children.get(index)?;
                    }
                    lines.push(current.label.to_string());
                    if let Some(parent) = parent {
                        lines.push(relation(&parent.label, &current.label, None));
                    }
                    for child in current.children.iter() {
                        lines.push(relation(&current.label, &child.label, None));
                    }
                } else {
                    lines.push(root.label.to_string());
                    let mut stack = vec![root];
                    while let Some(node) = stack.pop() {
                        for child in node.children.iter() {
                            lines.push(relation(&node.label, &child.label, None));
                        }
                        stack.extend(node.children.iter().rev());
                    }
                }
            }
        }
        NodeKind::Flowchart(flow) => {
            lines = named_edges(
                flow.nodes.iter().map(|n| (n.id.as_str(), n.label.as_ref())),
                flow.edges
                    .iter()
                    .map(|e| (e.from.as_str(), e.to.as_str(), e.label.as_deref())),
                if cursor {
                    Some(flow.focus.target.as_ref()?.as_str())
                } else {
                    None
                },
            );
        }
        NodeKind::StateDiagram(state) => {
            let target = if cursor {
                state.focus.target.as_deref()
            } else {
                None
            };
            lines = named_edges(
                state
                    .states
                    .iter()
                    .map(|n| (n.id.as_ref(), n.label.as_ref())),
                state
                    .edges
                    .iter()
                    .map(|e| (e.from.as_ref(), e.to.as_ref(), e.label.as_deref())),
                target,
            );
            for s in state
                .states
                .iter()
                .filter(|s| target.is_none_or(|id| id == s.id.as_ref()))
            {
                if state.current.as_ref() == Some(&s.id) {
                    lines.push(format!("Current state {}", s.label));
                }
                if s.kind != crate::StateKind::State {
                    lines.push(format!("{} ({:?})", s.label, s.kind));
                }
                if let Some(entry) = &s.entry {
                    lines.push(format!("Enter {} / {entry}", s.label));
                }
                if let Some(exit) = &s.exit {
                    lines.push(format!("Exit {} / {exit}", s.label));
                }
            }
        }
        NodeKind::SequenceDiagram(seq) => {
            let current = if cursor {
                seq.focus.target.as_ref()
            } else {
                None
            };
            if let Some(path) = current {
                let event = seq.item_event(path.clone())?;
                match path {
                    SequenceItemPath::Message(_) | SequenceItemPath::SelfMessage(_) => (),
                    SequenceItemPath::Participant(_) => {
                        lines.push(format!("Participant {}", event.label))
                    }
                    _ => return Some(event.label.to_string()),
                }
            } else {
                lines.extend(seq.output.participants.iter().map(|p| p.label.to_string()));
            }
            let actors: HashMap<_, _> = seq
                .participants
                .iter()
                .map(|p| (&p.actor, &p.label))
                .collect();
            let messages = seq.steps.iter().filter_map(|step| match step {
                SequenceStep::Message(m) => Some((&m.from, &m.to, &m.label)),
                SequenceStep::SelfMessage { actor, label, .. } => Some((actor, actor, label)),
                _ => None,
            });
            for (index, (from, to, label)) in messages.enumerate() {
                let source = actors.get(from).copied().unwrap_or(&from.0);
                let dest = actors.get(to).copied().unwrap_or(&to.0);
                let include = match current {
                    Some(SequenceItemPath::Participant(i)) => {
                        let name = &seq.output.participants.get(*i)?.label;
                        name == source || name == dest
                    }
                    Some(SequenceItemPath::Message(i) | SequenceItemPath::SelfMessage(i)) => {
                        index == *i
                    }
                    _ => true,
                };
                if include {
                    lines.push(format!(
                        "Message {}. {}",
                        index + 1,
                        relation(source, dest, Some(label))
                    ));
                }
            }
        }
        NodeKind::ClassDiagram(class) => {
            lines.extend(class.boxes.iter().map(|b| b.id.to_string()));
            for r in class.relations.iter() {
                let endpoint = |name: &str, count: &Option<Arc<str>>| match count {
                    Some(n) => format!("{name} [{n}]"),
                    None => name.to_owned(),
                };
                lines.push(format!(
                    "{:?} {}",
                    r.kind,
                    relation(
                        &endpoint(&r.from, &r.multiplicity_from),
                        &endpoint(&r.to, &r.multiplicity_to),
                        r.label.as_deref()
                    )
                ));
            }
        }
        NodeKind::ErDiagram(er) => {
            lines.extend(er.boxes.iter().map(|b| b.id.to_string()));
            for r in er.relations.iter() {
                lines.push(relation(
                    &format!("{} {}", cardinality(r.left_cardinality), r.left),
                    &format!("{} {}", cardinality(r.right_cardinality), r.right),
                    r.label.as_deref(),
                ));
            }
        }
        NodeKind::GanttDiagram(chart) => {
            if let Err(error) = &chart.render_rows {
                return Some(error.to_string());
            }
            if let Some(title) = &chart.spec.title {
                lines.push(title.to_string());
            }
            let labels: HashMap<_, _> = chart
                .spec
                .sections
                .iter()
                .flat_map(|s| &s.tasks)
                .filter_map(|t| Some((t.id.as_ref()?, &t.label)))
                .collect();
            for section in &chart.spec.sections {
                lines.push(section.title.to_string());
                for task in &section.tasks {
                    let start = match &task.start {
                        Some(GanttTaskStart::Date(date)) => date.to_string(),
                        Some(GanttTaskStart::After(id)) => {
                            format!("after {}", labels.get(id).copied().unwrap_or(id))
                        }
                        None => continue,
                    };
                    let duration = if task.milestone {
                        "milestone".to_owned()
                    } else {
                        format!("{}d", task.duration.days)
                    };
                    lines.push(format!(
                        "{} ({start}, {duration}, {:?})",
                        task.label, task.status
                    ));
                }
            }
        }
        _ => return None,
    }
    Some(lines.join(". "))
}
