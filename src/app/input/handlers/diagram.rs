//! Single-stop diagram cursors. Traversal uses model order and directed
//! relationships, independently of layout order or cycle-breaking for paint.

use crate::core::event::{KeyCode, KeyEvent, KeyMods};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::widgets::internal::SequenceDiagramNode;
use crate::widgets::{FlowchartItemPath, SequenceItemPath};

/// Keep controlled cursor changes distinct from ordinary repaints and
/// manual panning. A cursor move is not a widget blur/focus transition.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Cursor {
    target: Target,
    // Resizing a viewport can hide an unchanged target. Exclude its position
    // and scroll offsets so moving or manually panning it does not snap back.
    viewport_size: Option<(u16, u16)>,
}

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Graph(crate::GraphNodePath),
    Flow(crate::FlowchartNodeId),
    State(std::sync::Arc<str>),
    Sequence(SequenceItemPath),
}

pub(crate) fn cursor(tree: &NodeTree, id: NodeId) -> Option<Cursor> {
    let target = match &tree.node(id).kind {
        NodeKind::Graph(graph) => graph.focused_path.clone().map(Target::Graph),
        NodeKind::Flowchart(flow) => flow.focus.target.clone().map(Target::Flow),
        NodeKind::StateDiagram(state) => state.focus.target.clone().map(Target::State),
        NodeKind::SequenceDiagram(seq) => seq.focus.target.clone().map(Target::Sequence),
        _ => None,
    }?;
    let viewport_size =
        super::pan_view::nearest(tree, id).map(|(_, pan)| (pan.viewport_w, pan.viewport_h));
    Some(Cursor {
        target,
        viewport_size,
    })
}

pub(crate) fn handle_key(tree: &mut NodeTree, id: NodeId, key: KeyEvent) -> bool {
    if key.mods != KeyMods::default() || !tree.node(id).is_focusable() {
        return false;
    }
    let activate = matches!(key.code, KeyCode::Enter | KeyCode::Char(' '));
    let handled = dispatch(&mut tree.node_mut(id).kind, key.code, activate).unwrap_or(false);
    if handled && !activate {
        reveal_focus(tree, id);
    }
    handled
}

fn dispatch(kind: &mut NodeKind, key: KeyCode, activate: bool) -> Option<bool> {
    Some(match kind {
        NodeKind::Flowchart(flow) => {
            let current = flow.focus.target.as_ref()?;
            if activate {
                return Some(flow.focus.activate(flow.node_event(current)?));
            }
            let target = directed_target(
                key,
                current,
                flow.nodes.iter().map(|n| &n.id),
                flow.edges.iter().map(|edge| (&edge.from, &edge.to)),
            )?;
            let event = flow.node_event(target)?;
            flow.focus.move_to(event.id.clone(), event)
        }
        NodeKind::StateDiagram(state) => {
            let current = state.focus.target.as_ref()?;
            if activate {
                return Some(state.focus.activate(state.event(current)?));
            }
            let target = directed_target(
                key,
                current,
                state.states.iter().map(|s| &s.id),
                state.edges.iter().map(|edge| (&edge.from, &edge.to)),
            )?;
            let event = state.event(target)?;
            state.focus.move_to(event.id.clone(), event)
        }
        NodeKind::SequenceDiagram(seq) => {
            let current = seq.focus.target.as_ref()?;
            if activate {
                return Some(seq.focus.activate(seq.item_event(current.clone())?));
            }
            let path = sequence_target(seq, current, key)?;
            let event = seq.item_event(path.clone())?;
            seq.focus.move_to(path, event)
        }
        _ => return None,
    })
}

fn directed_target<'a, K: Eq>(
    key: KeyCode,
    current: &K,
    mut nodes: impl Iterator<Item = &'a K> + Clone,
    mut edges: impl Iterator<Item = (&'a K, &'a K)>,
) -> Option<&'a K> {
    match key {
        KeyCode::Home => nodes.next(),
        KeyCode::End => nodes.last(),
        KeyCode::Up => nodes.take_while(|id| *id != current).last(),
        KeyCode::Down => nodes.skip_while(|id| *id != current).nth(1),
        KeyCode::Right | KeyCode::Left => edges.find_map(|(from, to)| {
            let (source, dest) = if key == KeyCode::Right {
                (from, to)
            } else {
                (to, from)
            };
            (source == current && dest != current && nodes.clone().any(|id| id == dest))
                .then_some(dest)
        }),
        _ => None,
    }
}

fn sequence_target(
    seq: &SequenceDiagramNode,
    path: &SequenceItemPath,
    key: KeyCode,
) -> Option<SequenceItemPath> {
    use SequenceItemPath::*;
    let output = &seq.output;
    let first = || output.participants.first().map(|p| p.path.clone());
    let last = || output.participants.last().map(|p| p.path.clone());
    match key {
        KeyCode::Left | KeyCode::Right => {
            let Participant(i) = *path else {
                return if key == KeyCode::Left {
                    first()
                } else {
                    last()
                };
            };
            let next = if key == KeyCode::Left {
                i.checked_sub(1)?
            } else {
                i + 1
            };
            Some(output.participants.get(next)?.path.clone())
        }
        KeyCode::Home => first().or_else(|| output.messages.first().map(|m| m.path.clone())),
        KeyCode::End => output.messages.last().map(|m| m.path.clone()).or_else(last),
        KeyCode::Up | KeyCode::Down => {
            let forward = key == KeyCode::Down;
            let index = match *path {
                Message(i) | SelfMessage(i) => {
                    if forward {
                        Some(i + 1)
                    } else {
                        i.checked_sub(1)
                    }
                }
                Participant(_) => forward.then_some(0),
                _ => {
                    let y = seq.item_rect(path)?.y;
                    let mut messages = output.messages.iter();
                    if forward {
                        messages.position(|m| m.label_rect.y > y)
                    } else {
                        messages.rposition(|m| m.label_rect.y < y)
                    }
                }
            };
            index
                .and_then(|i| output.messages.get(i))
                .map(|m| m.path.clone())
                .or_else(|| if forward { None } else { first() })
        }
        KeyCode::PageUp | KeyCode::PageDown => {
            // Include annotations and fragment headers in visual reading order.
            let mut items = output
                .participants
                .iter()
                .map(|p| &p.path)
                .chain(output.messages.iter().map(|m| &m.path))
                .chain(output.notes.iter().map(|n| &n.path))
                .chain(output.dividers.iter().map(|d| &d.path))
                .chain(output.fragments.iter().map(|f| &f.path))
                .collect::<Vec<_>>();
            items.sort_by_key(|p| seq.item_rect(p).map(|r| (r.y, r.x)));
            let index = items.iter().position(|p| *p == path)?;
            let next = if key == KeyCode::PageUp {
                index.checked_sub(1)?
            } else {
                index + 1
            };
            Some((*items.get(next)?).clone())
        }
        _ => None,
    }
}

pub(crate) fn focus_at(tree: &mut NodeTree, id: NodeId, x: i16, y: i16) -> bool {
    if !tree.node(id).is_focusable() {
        return false;
    }
    let node = tree.node_mut(id);
    let rect = node.rect;
    match &mut node.kind {
        NodeKind::Flowchart(flow) => flow
            .local_content_point(rect, x, y)
            .and_then(|(x, y)| flow.hit_test(x, y))
            .and_then(|(_, path)| match path {
                FlowchartItemPath::Node(id) => flow.node_event(&id),
                _ => None,
            })
            .is_some_and(|event| flow.focus.move_to(event.id.clone(), event)),
        NodeKind::SequenceDiagram(seq) => seq
            .local_content_point(rect, x, y)
            .and_then(|(x, y)| seq.hit_test(x, y))
            .and_then(|path| seq.item_event(path))
            .is_some_and(|event| seq.focus.move_to(event.path.clone(), event)),
        NodeKind::StateDiagram(state) => state
            .hit(rect, x, y)
            .is_some_and(|event| state.focus.move_to(event.id.clone(), event)),
        _ => false,
    }
}

pub(crate) fn reveal_focus(tree: &mut NodeTree, id: NodeId) {
    let node = tree.node(id);
    let (origin, item) = match &node.kind {
        NodeKind::Graph(graph) => (
            graph.content_rect(node.rect),
            graph
                .output
                .nodes
                .iter()
                .find(|n| Some(&n.path) == graph.focused_path.as_ref())
                .map(|n| n.rect),
        ),
        NodeKind::Flowchart(flow) => (
            flow.content_rect(node.rect),
            flow.output
                .nodes
                .iter()
                .find(|n| Some(&n.id) == flow.focus.target.as_ref())
                .map(|n| n.rect),
        ),
        NodeKind::StateDiagram(state) => (
            node.rect.inset(state.padding),
            state
                .output
                .boxes
                .iter()
                .find(|b| Some(&state.boxes[b.spec_index].id) == state.focus.target.as_ref())
                .map(|b| b.rect),
        ),
        NodeKind::SequenceDiagram(seq) => (
            seq.content_rect(node.rect),
            seq.focus
                .target
                .as_ref()
                .and_then(|path| seq.item_rect(path)),
        ),
        _ => return,
    };
    if let Some(item) = item {
        let label = match &node.kind {
            NodeKind::SequenceDiagram(seq) => seq.focus_label(),
            _ => None,
        };
        super::pan_view::reveal(tree, id, origin, item, label);
    }
}
