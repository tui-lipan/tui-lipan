//! Text widgets.

mod layout;
mod node;
mod reconcile;

pub use layout::measure_text_constrained;
pub(crate) use layout::split_spans_on_newlines;
pub use node::TextNode;
pub use reconcile::reconcile_text;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use crate::core::element::{Element, ElementKind};
use crate::style::{Span, Style};

use super::{LabelPresentation, Marquee};

/// Overflow behavior when content doesn't fit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Overflow {
    /// Choose behavior based on available space.
    #[default]
    Auto,
    /// Clip overflowing content.
    Clip,
    /// Clip from the start, keeping the tail visible.
    ClipStart,
    /// Truncate overflowing lines with `…`.
    Ellipsis,
    /// Soft-wrap lines to fit available width.
    Wrap,
}

/// Shared text for fixed-allocation or content-sized labels.
///
/// Update the source on the UI thread, then request a paint. For content-sized labels, request
/// layout instead. Clones share content; updating one label does not mutate retained snapshots.
#[derive(Clone, Debug, Default)]
pub struct TextSource(Rc<RefCell<Arc<[Span]>>>);

impl TextSource {
    /// Create a source from styled spans.
    pub fn new(spans: impl IntoIterator<Item = Span>) -> Self {
        Self(Rc::new(RefCell::new(spans.into_iter().collect())))
    }

    /// Replace the spans, returning whether their contents changed.
    pub fn set(&self, spans: impl IntoIterator<Item = Span>) -> bool {
        let spans: Arc<[Span]> = spans.into_iter().collect();
        let mut current = self.0.borrow_mut();
        if *current == spans {
            return false;
        }
        *current = spans;
        true
    }

    // Binding identity lets the debug paint guard distinguish content updates from replacing
    // the source, which requires reconciliation even when the spans happen to match.
    #[cfg(debug_assertions)]
    pub(crate) fn identity(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    /// Read the current immutable spans.
    pub fn snapshot(&self) -> Arc<[Span]> {
        self.0.borrow().clone()
    }
}

/// A text element.
#[derive(Clone, Debug)]
pub struct Text {
    /// Text segments.
    pub spans: Vec<Span>,
    /// Optional live content, refreshed before painting.
    pub source: Option<TextSource>,
    /// Base style for all spans.
    pub style: Style,
    /// Overflow, scrolling, and post-processing for this label.
    pub presentation: LabelPresentation,
    /// Requested width.
    pub width: crate::style::Length,
    /// Requested height.
    pub height: crate::style::Length,
}

impl Text {
    /// Create a new text element.
    pub fn new(content: impl Into<Arc<str>>) -> Self {
        Self {
            spans: vec![Span::new(content)],
            source: None,
            style: Style::default(),
            presentation: LabelPresentation::default(),
            width: crate::style::Length::Auto,
            height: crate::style::Length::Auto,
        }
    }

    /// Create text from multiple spans.
    pub fn from_spans(spans: impl IntoIterator<Item = Span>) -> Self {
        Self {
            spans: spans.into_iter().collect(),
            source: None,
            style: Style::default(),
            presentation: LabelPresentation::default(),
            width: crate::style::Length::Auto,
            height: crate::style::Length::Auto,
        }
    }

    /// Bind a live single-row label. Defaults to flexible width and a fixed one-row height.
    ///
    /// Changing the source does not re-run the view. Request `Update::paint()` after a change;
    /// with terminal support, `Update::terminal_paint()` may repaint just live source rows.
    /// Keep width/height independent of text for paint-only updates.
    pub fn from_source(source: TextSource) -> Self {
        Self {
            spans: source.snapshot().to_vec(),
            source: Some(source),
            width: crate::style::Length::Flex(1),
            height: crate::style::Length::Px(1),
            ..Self::default()
        }
    }

    /// Bind a label whose width and height follow the current source.
    ///
    /// Return [`Update::render()`](crate::Update::render) after changing the
    /// source so siblings move and wrapping is measured again. For a stable
    /// one-row allocation and paint-only changes use [`Self::from_source`].
    pub fn from_source_auto(source: TextSource) -> Self {
        Self::from_source(source)
            .width(crate::style::Length::Auto)
            .height(crate::style::Length::Auto)
    }

    /// Retained builders may still contain the original snapshot.
    fn with_spans<T>(&self, read: impl FnOnce(&[Span]) -> T) -> T {
        match &self.source {
            Some(source) => read(&source.0.borrow()),
            None => read(&self.spans),
        }
    }

    /// Create text from an ANSI-escaped string.
    ///
    /// SGR escape sequences (colors, bold, italic, etc.) are converted to
    /// styled spans. Non-SGR sequences are silently stripped.
    pub fn from_ansi(input: &str) -> Self {
        Self::from_spans(crate::style::ansi::parse_ansi(input))
    }

    /// Add a span.
    pub fn span(mut self, span: impl Into<Span>) -> Self {
        self.spans.push(span.into());
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set overflow behavior.
    pub fn overflow(mut self, overflow: Overflow) -> Self {
        self.presentation.overflow = overflow;
        self
    }

    /// Scroll overflowing single-line text. A boolean selects default motion or disables it.
    pub fn marquee(mut self, marquee: impl Into<Marquee>) -> Self {
        self.presentation = self.presentation.marquee(marquee);
        self
    }

    /// Set the presentation of a single-line label, including its overflow strategy.
    pub fn presentation(mut self, presentation: LabelPresentation) -> Self {
        self.presentation = presentation;
        self
    }

    /// Clip and fade overflowing edges of single-line text.
    pub fn fade_overflow(mut self, width: u16) -> Self {
        self.presentation = self.presentation.fade_overflow(width);
        self
    }

    /// Set width.
    pub fn width(mut self, width: crate::style::Length) -> Self {
        self.width = width;
        self
    }

    /// Set height.
    pub fn height(mut self, height: crate::style::Length) -> Self {
        self.height = height;
        self
    }

    /// Returns the concatenated plain text content.
    pub fn plain_content(&self) -> String {
        self.with_spans(|spans| spans.iter().map(|span| span.content.as_ref()).collect())
    }
}

// Implement From<TextNode> back to Text to facilitate shared render code or debugging if needed.
impl From<TextNode> for Text {
    fn from(node: TextNode) -> Self {
        Self {
            spans: node.spans,
            source: node.source,
            style: node.style,
            presentation: node.presentation,
            width: node.width,
            height: node.height,
        }
    }
}

impl From<Text> for Element {
    fn from(value: Text) -> Self {
        Element::new(ElementKind::Text(value))
    }
}

impl Default for Text {
    fn default() -> Self {
        Self {
            spans: Vec::new(),
            source: None,
            style: Style::default(),
            presentation: LabelPresentation::default(),
            width: crate::style::Length::Auto,
            height: crate::style::Length::Auto,
        }
    }
}

impl crate::layout::hash::LayoutHash for Text {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        _recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.width.hash(hasher);
        self.height.hash(hasher);
        self.presentation.overflow.hash(hasher);
        self.with_spans(|spans| crate::layout::hash::hash_spans_content(spans, hasher));
        Some(())
    }
}
