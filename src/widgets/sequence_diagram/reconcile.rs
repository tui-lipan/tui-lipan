use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::state::{resolve_rect_with_auto, reuse_or_replace_kind};
use crate::style::{LayoutConstraints, Rect};
use std::sync::Arc;

use super::SequenceDiagram;
use super::layout::{build_sequence_output, build_sequence_output_for_width};
use super::node::{SequenceCacheKey, SequenceDiagramNode, SequenceWidgetKey};

pub fn reconcile_sequence_diagram(
    diagram: &SequenceDiagram,
    node: &mut SequenceDiagramNode,
) -> bool {
    reconcile_sequence_diagram_with_width(diagram, node, None)
}

pub fn reconcile_sequence_diagram_with_width(
    diagram: &SequenceDiagram,
    node: &mut SequenceDiagramNode,
    content_width: Option<u16>,
) -> bool {
    let cache_key = SequenceCacheKey::new(diagram);
    let widget_key = SequenceWidgetKey::new(diagram);
    let mut focus = diagram.focus.clone();
    focus.target = focus.target.or_else(|| node.focus.target.clone());
    let focus_changed = focus != node.focus;
    node.focus = focus;
    let callbacks_changed = node.on_context_menu != diagram.on_context_menu
        || node.on_item_click != diagram.on_item_click
        || node.on_item_hover != diagram.on_item_hover;
    node.on_context_menu = diagram.on_context_menu.clone();
    node.on_item_click = diagram.on_item_click.clone();
    node.on_item_hover = diagram.on_item_hover.clone();
    if widget_key == node.widget_key && content_width == node.output_content_width {
        if focus_changed {
            node.normalize_focus();
        }
        return callbacks_changed || focus_changed;
    }

    let output = if cache_key == node.cache_key && content_width == node.output_content_width {
        #[cfg(feature = "profiling-tracing")]
        tracing::debug!(
            target: "tui_lipan::widgets::sequence_diagram",
            "sequence diagram layout cache hit"
        );
        node.output.clone()
    } else {
        #[cfg(feature = "profiling-tracing")]
        tracing::debug!(
            target: "tui_lipan::widgets::sequence_diagram",
            "sequence diagram layout cache miss"
        );
        Arc::new(match content_width {
            Some(width) => build_sequence_output_for_width(diagram, width),
            None => build_sequence_output(diagram),
        })
    };

    node.participants = diagram.participants.clone();
    node.steps = diagram.steps.clone();
    node.variant = diagram.variant;
    node.actor_glyph = diagram.actor_glyph.clone();
    node.style = diagram.style;
    node.theme = Arc::new(diagram.theme.clone());
    node.border = diagram.border;
    node.border_style = diagram.border_style;
    node.padding = diagram.padding;
    node.width = diagram.width;
    node.height = diagram.height;
    node.max_label_cells = diagram.max_label_cells;
    node.message_label_overflow = diagram.message_label_overflow;
    node.autonumber = diagram.autonumber;
    node.repeat_participants_at_bottom = diagram.repeat_participants_at_bottom;
    node.output = output;
    node.normalize_focus();
    node.output_content_width = content_width;
    node.cache_key = cache_key;
    node.widget_key = widget_key;

    true
}

pub(super) fn reconcile_element(
    tree: &mut NodeTree,
    id: NodeId,
    sequence: &SequenceDiagram,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let (w, h) = super::measure_sequence_diagram(sequence);
    let rect = resolve_rect_with_auto(rect, constraints, sequence.width, sequence.height, w, h);

    let node = tree.node_mut(id);
    node.rect = rect;
    node.children.clear();

    reuse_or_replace_kind(
        &mut node.kind,
        |existing| {
            if let NodeKind::SequenceDiagram(existing_node) = existing {
                let content_width = rect.inner(sequence.border, sequence.padding).w;
                reconcile_sequence_diagram_with_width(sequence, existing_node, Some(content_width));
                true
            } else {
                false
            }
        },
        || {
            let mut node = SequenceDiagramNode::default();
            let content_width = rect.inner(sequence.border, sequence.padding).w;
            reconcile_sequence_diagram_with_width(sequence, &mut node, Some(content_width));
            NodeKind::SequenceDiagram(node)
        },
    );

    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::callback::Callback;
    use crate::style::{Color, Style};
    use crate::widgets::sequence_diagram::{SequenceDiagramTheme, SequenceMessage};

    fn long_trace(steps: usize) -> SequenceDiagram {
        let mut diagram = SequenceDiagram::new()
            .participant("Client")
            .participant("Gateway")
            .participant("Store")
            .autonumber(true)
            .max_label_cells(Some(24));
        let long_label = format!("request payload {}", "x".repeat(80));
        for i in 0..steps {
            diagram = match i % 3 {
                0 => diagram.message(SequenceMessage::sync(
                    "Client",
                    "Gateway",
                    long_label.clone(),
                )),
                1 => diagram.self_msg("Gateway", long_label.clone()),
                _ => diagram.message(SequenceMessage::reply(
                    "Store",
                    "Client",
                    long_label.clone(),
                )),
            };
        }
        diagram
    }

    #[test]
    fn long_trace_bounds_labels_and_reuses_layout_until_width_or_steps_change() {
        let base = long_trace(200);
        let mut node = SequenceDiagramNode::default();
        assert!(reconcile_sequence_diagram_with_width(
            &base,
            &mut node,
            Some(80)
        ));
        let first = Arc::clone(&node.output);

        let (intrinsic_w, _) = super::super::measure_sequence_diagram(&base);
        assert!(
            intrinsic_w <= 100,
            "max_label_cells should cap intrinsic width for 96-char labels, got {intrinsic_w}"
        );
        assert_eq!(first.participants.len(), 3);
        assert_eq!(first.lifelines.len(), 3);
        assert_eq!(first.messages.len(), 200);
        assert!(
            first.height <= 200 * 4 + 24,
            "unexpected height {}",
            first.height
        );
        for message in &first.messages {
            let right = message
                .label_rect
                .x
                .saturating_add(message.label_rect.w as i16);
            assert!(right <= first.width as i16);
            if matches!(message.path, super::super::SequenceItemPath::SelfMessage(_)) {
                assert!(message.label_rect.w <= 24);
            } else {
                assert!(message.label_rect.w <= message.line_rect.w);
            }
        }

        assert!(!reconcile_sequence_diagram_with_width(
            &base,
            &mut node,
            Some(80)
        ));
        assert!(Arc::ptr_eq(&first, &node.output));

        let restyled = base
            .clone()
            .style(Style::new().fg(Color::Cyan))
            .theme(SequenceDiagramTheme::ascii())
            .on_item_click(Callback::new(|_| {}));
        assert!(reconcile_sequence_diagram_with_width(
            &restyled,
            &mut node,
            Some(80)
        ));
        assert!(Arc::ptr_eq(&first, &node.output));

        assert!(reconcile_sequence_diagram_with_width(
            &restyled,
            &mut node,
            Some(104)
        ));
        assert!(!Arc::ptr_eq(&first, &node.output));
        assert_eq!(node.output_content_width, Some(104));
        let widened = Arc::clone(&node.output);

        let extended = restyled.message(SequenceMessage::sync("Client", "Store", "final"));
        assert!(reconcile_sequence_diagram_with_width(
            &extended,
            &mut node,
            Some(104)
        ));
        assert!(!Arc::ptr_eq(&widened, &node.output));
        assert_eq!(node.output.messages.len(), 201);
    }
}
