use std::hash::{Hash, Hasher};

use rustc_hash::FxHasher;

use crate::core::node::{NodeKind, WidgetNode};
use crate::style::{Length, Span, Style};
use crate::utils::spans::spans_width;
use crate::widgets::marquee::MarqueeClock;

use super::{Overflow, Text, TextSource};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextRenderKey {
    hash: u64,
}

impl TextRenderKey {
    fn new(text: &Text) -> Self {
        let mut hasher = FxHasher::default();
        text.spans.hash(&mut hasher);
        text.style.hash(&mut hasher);
        text.overflow.hash(&mut hasher);
        text.edge_fade.hash(&mut hasher);
        text.edge_fade_width.hash(&mut hasher);
        Self {
            hash: hasher.finish(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextWidgetKey {
    pub(crate) render_key: TextRenderKey,
    pub(crate) width: Length,
    pub(crate) height: Length,
}

impl TextWidgetKey {
    fn new(text: &Text, render_key: TextRenderKey) -> Self {
        Self {
            render_key,
            width: text.width,
            height: text.height,
        }
    }
}

#[derive(Clone)]
pub struct TextNode {
    pub spans: Vec<Span>,
    pub source: Option<TextSource>,
    pub style: Style,
    pub overflow: Overflow,
    pub(crate) marquee: bool,
    pub(crate) edge_fade: bool,
    pub(crate) edge_fade_width: u16,
    pub(crate) marquee_clock: MarqueeClock<usize>,
    pub(crate) render_key: TextRenderKey,
    pub(crate) widget_key: TextWidgetKey,
}

impl Default for TextNode {
    fn default() -> Self {
        Self {
            spans: Vec::new(),
            source: None,
            style: Style::default(),
            overflow: Overflow::Auto,
            marquee: false,
            edge_fade: false,
            edge_fade_width: 4,
            marquee_clock: MarqueeClock::default(),
            render_key: TextRenderKey { hash: 0 },
            widget_key: TextWidgetKey {
                render_key: TextRenderKey { hash: 0 },
                width: Length::Auto,
                height: Length::Auto,
            },
        }
    }
}

impl WidgetNode for TextNode {}

impl From<Text> for TextNode {
    fn from(text: Text) -> Self {
        let render_key = TextRenderKey::new(&text);
        let widget_key = TextWidgetKey::new(&text, render_key);
        Self {
            spans: text.spans,
            source: text.source,
            style: text.style,
            overflow: text.overflow,
            marquee: text.marquee,
            edge_fade: text.edge_fade,
            edge_fade_width: text.edge_fade_width,
            marquee_clock: MarqueeClock::default(),
            render_key,
            widget_key,
        }
    }
}

/// A scrolled marquee window, with the edges it is clipped at.
pub(crate) struct MarqueeWindow {
    pub spans: Vec<Span>,
    /// Text is scrolled off the left edge.
    pub left_fade: f32,
    /// Text is still cut off at the right edge (the marquee has not reached the tail).
    pub right_fade: f32,
}

impl TextNode {
    pub(crate) fn marquee_window(&self, width: usize, height: u16) -> Option<MarqueeWindow> {
        if !self.marquee {
            return None;
        }
        let single_line = height == 1
            && width > 0
            && matches!(self.overflow, Overflow::Ellipsis | Overflow::Auto)
            && self.spans.iter().all(|span| !span.content.contains('\n'));
        let full_width = if single_line {
            spans_width(&self.spans)
        } else {
            0
        };
        let overflow = full_width.saturating_sub(width);
        let offset = self
            .marquee_clock
            .offset((overflow > 0).then_some(width), overflow, width);
        (offset > 0).then(|| {
            let (left_fade, right_fade) = self.marquee_clock.edge_fades(overflow, width, offset);
            MarqueeWindow {
                spans: crate::widgets::marquee::window(&self.spans, offset, width, full_width),
                left_fade,
                right_fade,
            }
        })
    }

    pub(crate) fn refresh_from_source(&mut self) -> bool {
        let Some(source) = &self.source else {
            return false;
        };
        let spans = source.snapshot();
        if self.spans.as_slice() == spans.as_ref() {
            return false;
        }
        self.spans = spans.to_vec();
        self.marquee_clock = MarqueeClock::default();
        self.render_key = TextRenderKey::new(&Text::from(self.clone()));
        self.widget_key.render_key = self.render_key;
        true
    }

    pub(crate) fn render_key_for(text: &Text) -> TextRenderKey {
        TextRenderKey::new(text)
    }

    pub(crate) fn widget_key_for(text: &Text, render_key: TextRenderKey) -> TextWidgetKey {
        TextWidgetKey::new(text, render_key)
    }
}

impl From<TextNode> for NodeKind {
    fn from(node: TextNode) -> Self {
        NodeKind::Text(node)
    }
}

#[cfg(test)]
mod tests {
    use super::TextNode;
    use crate::style::Length;
    use crate::widgets::text::Text;

    #[test]
    fn width_only_change_keeps_render_key() {
        let base = Text::new("hello");
        let base_render = TextNode::render_key_for(&base);

        let widened = base.clone().width(Length::Px(20));
        let widened_render = TextNode::render_key_for(&widened);

        assert_eq!(base_render, widened_render);
    }

    #[test]
    fn content_change_invalidates_render_key() {
        let a = Text::new("hello");
        let b = Text::new("world");

        let key_a = TextNode::render_key_for(&a);
        let key_b = TextNode::render_key_for(&b);

        assert_ne!(key_a, key_b);
    }

    #[test]
    fn widget_key_tracks_layout_fields() {
        let base = Text::new("hello");
        let render = TextNode::render_key_for(&base);
        let key_base = TextNode::widget_key_for(&base, render);

        let resized = base.clone().height(Length::Px(3));
        let key_resized = TextNode::widget_key_for(&resized, render);

        assert_ne!(key_base, key_resized);
    }
}
