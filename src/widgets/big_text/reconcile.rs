use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::reconcile::{resolve_rect_with_auto, reuse_or_replace_kind};
use crate::style::{LayoutConstraints, Length, Rect};

use super::node::{BigTextCacheKey, BigTextNode};
use super::{BigTextElement, BigTextRenderOutput};

pub(crate) fn reconcile_big_text(
    tree: &mut NodeTree,
    id: NodeId,
    element: &BigTextElement,
    rect: Rect,
    constraints: &LayoutConstraints,
) -> NodeId {
    let big_text = &element.widget;
    let cache_key = BigTextCacheKey::new(
        &big_text.text,
        big_text.font,
        big_text.style,
        big_text.shadow,
        big_text.custom_figlet.as_ref(),
    );

    let mut cached_output = None;
    {
        let node = tree.node_mut(id);
        if let NodeKind::BigText(existing) = &mut node.kind
            && existing.cache_key == Some(cache_key)
        {
            cached_output = Some(existing.output.clone());
        }
    }

    let output = cached_output.unwrap_or_else(|| big_text.build_lines());
    // A compact output must never be reused as the natural art on resize.
    let (output, cache_key) = if let Some(width) = element.fallback_width(&output, Some(rect.w)) {
        let line = crate::utils::spans::truncate_spans(&big_text.text.spans, usize::from(width));
        (
            std::sync::Arc::new(BigTextRenderOutput {
                lines: vec![line],
                width,
                height: 1,
            }),
            None,
        )
    } else {
        (output, Some(cache_key))
    };
    let (natural_w, natural_h) = (output.width, output.height);

    let rect = resolve_rect_with_auto(
        rect,
        constraints,
        Length::Auto,
        Length::Auto,
        natural_w,
        natural_h,
    );

    let shadow = cache_key.and(big_text.shadow);
    let gradient = cache_key.and(big_text.gradient);
    let node = tree.node_mut(id);
    node.rect = rect;
    node.children.clear();
    let replace_output = output.clone();

    reuse_or_replace_kind(
        &mut node.kind,
        |kind| {
            if let NodeKind::BigText(existing) = kind {
                existing.output = output.clone();
                existing.text = big_text.text.clone();
                existing.font = big_text.font;
                existing.style = big_text.style;
                existing.shadow = shadow;
                existing.custom_figlet = big_text.custom_figlet.clone();
                existing.cache_key = cache_key;
                existing.gradient = gradient;
                true
            } else {
                false
            }
        },
        || {
            NodeKind::BigText(BigTextNode {
                text: big_text.text.clone(),
                font: big_text.font,
                style: big_text.style,
                shadow,
                custom_figlet: big_text.custom_figlet.clone(),
                output: replace_output,
                cache_key,
                gradient,
            })
        },
    );

    id
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::style::{Color, Style};
    use crate::utils::gradient::{ColorGradient, GradientDirection};
    use crate::widgets::big_text::{BIG_TEXT_CACHE, BigFont, BigText};

    fn element(widget: BigText, plain_fallback: bool) -> BigTextElement {
        BigTextElement {
            widget,
            plain_fallback,
        }
    }

    #[test]
    fn glyph_cache_reuses_output_across_gradients_and_stays_bounded() {
        let mut tree = NodeTree::new();
        let id = tree.alloc();
        let wide = Rect {
            x: 0,
            y: 0,
            w: 120,
            h: 12,
        };
        let constraints = LayoutConstraints::default();
        let base = BigText::new().font(BigFont::Small).text("CACHE");

        reconcile_big_text(
            &mut tree,
            id,
            &element(base.clone(), true),
            wide,
            &constraints,
        );
        let first_output = match &tree.node(id).kind {
            NodeKind::BigText(node) => {
                assert!(node.cache_key.is_some());
                Arc::clone(&node.output)
            }
            _ => panic!("expected BigText node"),
        };

        let gradient = ColorGradient::new(Color::Cyan, Color::Magenta);
        let tinted = base
            .clone()
            .gradient(gradient, GradientDirection::Horizontal);
        reconcile_big_text(&mut tree, id, &element(tinted, true), wide, &constraints);
        match &tree.node(id).kind {
            NodeKind::BigText(node) => {
                assert!(Arc::ptr_eq(&first_output, &node.output));
                assert!(node.gradient.is_some());
            }
            _ => panic!("expected BigText node"),
        }

        let narrow = Rect { w: 4, ..wide };
        reconcile_big_text(
            &mut tree,
            id,
            &element(base.clone(), true),
            narrow,
            &constraints,
        );
        match &tree.node(id).kind {
            NodeKind::BigText(node) => {
                assert!(node.cache_key.is_none());
                assert_eq!(node.output.height, 1);
                assert!(!Arc::ptr_eq(&first_output, &node.output));
            }
            _ => panic!("expected BigText node"),
        }

        reconcile_big_text(
            &mut tree,
            id,
            &element(base.clone(), true),
            wide,
            &constraints,
        );
        match &tree.node(id).kind {
            NodeKind::BigText(node) => {
                assert!(node.cache_key.is_some());
                assert!(Arc::ptr_eq(&first_output, &node.output));
            }
            _ => panic!("expected BigText node"),
        }

        let changed = BigText::new()
            .font(BigFont::Small)
            .text("OTHER")
            .style(Style::new().fg(Color::Yellow));
        reconcile_big_text(&mut tree, id, &element(changed, true), wide, &constraints);
        match &tree.node(id).kind {
            NodeKind::BigText(node) => assert!(!Arc::ptr_eq(&first_output, &node.output)),
            _ => panic!("expected BigText node"),
        }

        for i in 0..120 {
            let _ = BigText::new()
                .font(BigFont::Pixel)
                .text(format!("CAP-{i}"))
                .build_lines();
        }
        let len = BIG_TEXT_CACHE
            .get()
            .expect("cache initialized")
            .lock()
            .expect("cache lock")
            .entries
            .len();
        assert!(len <= 100, "BIG_TEXT_CACHE grew past cap: {len}");
    }
}
