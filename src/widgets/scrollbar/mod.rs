//! Scrollbar linked to a scrollable widget elsewhere in the tree.

mod layout;
mod node;
mod reconcile;

pub use layout::measure_scrollbar;
pub use node::ScrollbarNode;
pub use reconcile::reconcile_scrollbar;

use crate::core::element::{Element, ElementKind, Key};
use crate::style::{Length, ScrollbarConfig};
use crate::widgets::Orientation;

/// A detached scrollbar for a keyed `ScrollView`, `List`, `Table`, `TextArea` or `DocumentView`.
/// Lists and tables scroll vertically. Unwrapped editors and documents
/// also support horizontal tracks. A `ScrollView` follows its configured axes.
///
/// The view is named by its element key. Where several views share that key, the one nearest to
/// the scrollbar in the tree is used. Turn the view's own scrollbar off, so that its content keeps
/// the same width whether or not it overflows:
///
/// ```rust
/// use tui_lipan::prelude::*;
///
/// let view: Element = HStack::new()
///     .child(ScrollView::new().child(Text::new("...")).key("log"))
///     .child(Scrollbar::new("log"))
///     .into();
/// ```
///
/// While the view is missing, fits, or does not scroll along the scrollbar's axis, the scrollbar
/// keeps its place in the layout but paints nothing and lets pointer input through.
#[derive(Clone)]
pub struct Scrollbar {
    pub(crate) target: Key,
    pub(crate) orientation: Orientation,
    pub(crate) config: ScrollbarConfig,
    pub(crate) width: Length,
    pub(crate) height: Length,
}

impl Scrollbar {
    /// Create a vertical scrollbar for the widget with this element key.
    pub fn new(target: impl Into<Key>) -> Self {
        Self {
            target: target.into(),
            orientation: Orientation::Vertical,
            config: ScrollbarConfig::default(),
            width: Length::Px(1),
            height: Length::Flex(1),
        }
    }

    /// Set the scrolled axis, sizing the scrollbar to one cell across it.
    ///
    /// A horizontal scrollbar needs a view that scrolls horizontally.
    pub fn orientation(mut self, orientation: Orientation) -> Self {
        self.orientation = orientation;
        (self.width, self.height) = match orientation {
            Orientation::Vertical => (Length::Px(1), Length::Flex(1)),
            Orientation::Horizontal => (Length::Flex(1), Length::Px(1)),
        };
        self
    }

    /// Set the thumb and track appearance.
    ///
    /// The focus thumb style applies while the view has focus. `variant` and `gap` have no effect:
    /// the scrollbar's own place in the layout decides both.
    pub fn config(mut self, config: ScrollbarConfig) -> Self {
        self.config = config;
        self
    }

    /// Set requested width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set requested height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }
}

impl From<Scrollbar> for Element {
    fn from(value: Scrollbar) -> Self {
        Element::new(ElementKind::Scrollbar(value))
    }
}

impl crate::layout::hash::LayoutHash for Scrollbar {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        _recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.width.hash(hasher);
        self.height.hash(hasher);
        self.orientation.hash(hasher);
        Some(())
    }
}
