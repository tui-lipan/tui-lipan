use crate::core::node::{NodeKind, WidgetNode};
use crate::style::{Length, Span, Style};
use crate::widgets::LabelPresentation;
use crate::widgets::label::{LabelClock, LabelSpec, LabelWindow};

use super::{Overflow, Text, TextSource};

#[derive(Clone, Default)]
pub struct TextNode {
    pub spans: Vec<Span>,
    pub source: Option<TextSource>,
    pub style: Style,
    pub(crate) presentation: LabelPresentation,
    pub(crate) label_clock: LabelClock<usize>,
    pub(super) width: Length,
    pub(super) height: Length,
}

impl WidgetNode for TextNode {
    fn is_hoverable(&self) -> bool {
        self.presentation.marquee.on_hover()
    }
}

impl From<Text> for TextNode {
    fn from(text: Text) -> Self {
        Self {
            spans: text.spans,
            source: text.source,
            style: text.style,
            presentation: text.presentation,
            label_clock: LabelClock::default(),
            width: text.width,
            height: text.height,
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
        true
    }
}

impl From<TextNode> for NodeKind {
    fn from(node: TextNode) -> Self {
        NodeKind::Text(node)
    }
}
