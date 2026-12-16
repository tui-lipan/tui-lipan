use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::resolve_rect_with_auto;
use crate::style::{LayoutConstraints, Rect};

use super::layout::measure_text_within;
use super::{Text, TextNode};

pub fn reconcile_text(
    tree: &mut NodeTree,
    id: NodeId,
    text: &Text,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let (w, h) = measure_text_within(text, Some(rect.w), rect.h);
    let rect = resolve_rect_with_auto(rect, constraints, text.width, text.height, w, h);

    let node = tree.node_mut(id);
    node.rect = rect;
    node.children.clear();
    if let NodeKind::Text(existing) = &mut node.kind {
        text.with_spans(|spans| {
            let content_changed = existing.spans != spans;
            if content_changed || !existing.presentation.same_motion(&text.presentation) {
                existing.label_clock.clear();
            }
            if content_changed {
                spans.clone_into(&mut existing.spans);
            }
        });
        // Equal contents can come from a different live source.
        existing.source.clone_from(&text.source);
        existing.style = text.style;
        existing.presentation.clone_from(&text.presentation);
        existing.width = text.width;
        existing.height = text.height;
    } else {
        let mut label = TextNode::from(text.clone());
        label.refresh_from_source();
        node.kind = NodeKind::Text(label);
    }

    id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::{Length, Span, Style};
    use crate::widgets::text::{Overflow, TextSource};

    #[test]
    fn rebinding_equal_text_preserves_the_new_layout_and_follows_the_new_source() {
        let first = TextSource::new([Span::new("same")]);
        let second = TextSource::new([Span::new("same")]);
        let mut tree = NodeTree::new();
        let id = tree.alloc();
        let next = Text::from_source(second.clone())
            .style(Style::new().bold())
            .overflow(Overflow::Clip)
            .width(Length::Px(12))
            .height(Length::Px(2));
        for text in [&Text::from_source(first.clone()), &next] {
            reconcile_text(
                &mut tree,
                id,
                text,
                Rect {
                    x: 0,
                    y: 0,
                    w: 12,
                    h: 2,
                },
                &LayoutConstraints::default(),
            );
        }
        let NodeKind::Text(label) = &mut tree.node_mut(id).kind else {
            unreachable!()
        };
        first.set([Span::new("stale")]);
        assert!(!label.refresh_from_source());
        second.set([Span::new("current")]);
        assert!(label.refresh_from_source());
        let current = Text::from(label.clone());
        assert_eq!(current.plain_content(), "current");
        assert_eq!(current.style, next.style);
        assert_eq!(current.presentation, next.presentation);
        assert_eq!((current.width, current.height), (next.width, next.height));
    }
}
