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

/// Shared text for a label whose allocated size does not depend on its contents.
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
    /// Overflow strategy.
    pub overflow: Overflow,
    /// Scroll overflowing single-line text while enabled.
    pub marquee: bool,
    /// Fade clipped edges of single-line text toward the background.
    pub edge_fade: bool,
    /// Number of columns an edge fade ramp spans.
    pub edge_fade_width: u16,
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
            overflow: Overflow::Auto,
            marquee: false,
            edge_fade: false,
            edge_fade_width: 4,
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
            overflow: Overflow::Auto,
            marquee: false,
            edge_fade: false,
            edge_fade_width: 4,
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
        self.overflow = overflow;
        self
    }

    /// While enabled, scroll a truncated single-line label after a brief delay.
    ///
    /// Use with [`Overflow::Ellipsis`] (or [`Overflow::Auto`] on one row).
    /// Switching this off resets the label to its normal overflow rendering.
    pub fn marquee(mut self, enabled: bool) -> Self {
        self.marquee = enabled;
        self
    }

    /// Fade the clipped edges of single-line text toward the background.
    ///
    /// Works with [`Overflow::Ellipsis`] (and [`Overflow::Auto`] on one row) and with
    /// [`Self::marquee`]. The fade blends each cell's foreground toward its background over
    /// [`Self::edge_fade_width`] columns, so a clipped label reads as continuing past the edge
    /// instead of stopping hard. While a marquee has scrolled text out of view, the left edge
    /// fades too; the right edge stops fading once the tail is visible.
    pub fn edge_fade(mut self, enabled: bool) -> Self {
        self.edge_fade = enabled;
        self
    }

    /// Set the number of columns an [`Self::edge_fade`] ramp spans (default: `4`).
    pub fn edge_fade_width(mut self, width: u16) -> Self {
        self.edge_fade_width = width;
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
        let mut s = String::new();
        for span in &self.spans {
            s.push_str(&span.content);
        }
        s
    }
}

// Implement From<TextNode> back to Text to facilitate shared render code or debugging if needed.
impl From<TextNode> for Text {
    fn from(node: TextNode) -> Self {
        Self {
            spans: node.spans,
            source: node.source,
            style: node.style,
            overflow: node.overflow,
            marquee: node.marquee,
            edge_fade: node.edge_fade,
            edge_fade_width: node.edge_fade_width,
            width: node.widget_key.width,
            height: node.widget_key.height,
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
            overflow: Overflow::Auto,
            marquee: false,
            edge_fade: false,
            edge_fade_width: 4,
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
        self.overflow.hash(hasher);
        crate::layout::hash::hash_spans_content(&self.spans, hasher);
        Some(())
    }
}
