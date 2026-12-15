use std::hash::{Hash, Hasher};

use rustc_hash::FxHasher;

use crate::core::node::{NodeKind, WidgetNode};
use crate::style::{Length, Span, Style};
use crate::widgets::LabelPresentation;
use crate::widgets::label::{LabelClock, LabelSpec, LabelWindow};

use super::{Overflow, Text, TextSource};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TextRenderKey {
    hash: u64,
}

impl TextRenderKey {
    fn new(text: &Text) -> Self {
        Self::from_parts(&text.spans, &text.style, &text.presentation)
    }

    fn from_parts(spans: &[Span], style: &Style, presentation: &LabelPresentation) -> Self {
        let mut hasher = FxHasher::default();
        spans.hash(&mut hasher);
        style.hash(&mut hasher);
        presentation.hash(&mut hasher);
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
    pub(crate) presentation: LabelPresentation,
    pub(crate) label_clock: LabelClock<usize>,
    pub(crate) render_key: TextRenderKey,
    pub(crate) widget_key: TextWidgetKey,
}

impl Default for TextNode {
    fn default() -> Self {
        Self {
            spans: Vec::new(),
            source: None,
            style: Style::default(),
            presentation: LabelPresentation::default(),
            label_clock: LabelClock::default(),
            render_key: TextRenderKey { hash: 0 },
            widget_key: TextWidgetKey {
                render_key: TextRenderKey { hash: 0 },
                width: Length::Auto,
                height: Length::Auto,
            },
        }
    }
}

impl WidgetNode for TextNode {
    fn is_hoverable(&self) -> bool {
        self.presentation.marquee.on_hover()
    }
}

impl From<Text> for TextNode {
    fn from(text: Text) -> Self {
        let render_key = TextRenderKey::new(&text);
        let widget_key = TextWidgetKey::new(&text, render_key);
        Self {
            spans: text.spans,
            source: text.source,
            style: text.style,
            presentation: text.presentation,
            label_clock: LabelClock::default(),
            render_key,
            widget_key,
        }
    }
}

impl TextNode {
    /// Use the same spans and overflow mode for painting and background coverage.
    pub(crate) fn label_window(
        &self,
        width: usize,
        height: u16,
        hovered: bool,
        record: bool,
    ) -> Option<LabelWindow> {
        let presentation = &self.presentation;
        let overflow = presentation.overflow;
        if !(presentation.marquee.enabled() || presentation.effect.is_some())
            || height != 1
            || width == 0
            || overflow == Overflow::Wrap
            || self.spans.iter().any(|span| span.content.contains('\n'))
        {
            if record {
                self.label_clock.clear();
            }
            return None;
        }
        let spec = LabelSpec::new(&self.spans, width, overflow);
        if spec.full_width <= width {
            if record {
                self.label_clock.clear();
            }
            return None;
        }
        let position = presentation.position(
            &spec,
            &self.label_clock,
            &width,
            presentation.marquee_active(hovered),
        );
        let mut window = spec.window(presentation, &position);
        if record {
            self.label_clock
                .record(width, presentation, &position, &mut window);
        }
        // Keep the ordinary text renderer's at-rest overflow rendering for marquee alone.
        (position.uses_window(overflow) || presentation.effect.is_some()).then_some(window)
    }

    pub(crate) fn refresh_from_source(&mut self) -> bool {
        let Some(source) = &self.source else {
            return false;
        };
        // Only the changed spans escape this call. Avoid taking an atomic
        // reference for each unchanged label on every paint.
        let spans = source.0.borrow();
        if self.spans.as_slice() == spans.as_ref() {
            return false;
        }
        spans.as_ref().clone_into(&mut self.spans);
        self.label_clock = LabelClock::default();
        self.render_key = TextRenderKey::from_parts(&self.spans, &self.style, &self.presentation);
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
