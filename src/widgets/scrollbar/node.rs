use crate::core::element::Key;
use crate::core::node::{NodeId, NodeKind, ScrollbarAxis, ScrollbarZone, WidgetNode};
use crate::style::{Rect, ScrollbarConfig};
use crate::widgets::Orientation;

use super::Scrollbar;

#[derive(Clone)]
pub struct ScrollbarNode {
    pub target: Key,
    pub axis: ScrollbarAxis,
    pub config: ScrollbarConfig,
}

impl ScrollbarNode {
    /// The one-cell-thick part of the allocated rectangle that the scrollbar occupies.
    pub(crate) fn track(&self, rect: Rect) -> Rect {
        match self.axis {
            ScrollbarAxis::Vertical => Rect {
                w: rect.w.min(1),
                ..rect
            },
            ScrollbarAxis::Horizontal => Rect {
                h: rect.h.min(1),
                ..rect
            },
        }
    }

    /// Cells along the scrolled axis.
    pub(crate) fn track_len(&self, rect: Rect) -> usize {
        match self.axis {
            ScrollbarAxis::Vertical => rect.h as usize,
            ScrollbarAxis::Horizontal => rect.w as usize,
        }
    }

    /// Whether the thumb moves in half-cell steps, as the default block thumb does.
    pub(crate) fn half_cell(&self) -> bool {
        self.config.thumb.is_none_or(|thumb| thumb == '█')
    }
}

impl WidgetNode for ScrollbarNode {
    // Presses and wheel events over the track belong to it, not to whatever is behind it.
    fn has_on_click(&self) -> bool {
        true
    }

    fn hit_test_refinement(&self, x: i16, y: i16, rect: Rect) -> Option<bool> {
        Some(self.track(rect).contains(x, y))
    }

    fn scrollbar_zones(
        &self,
        id: NodeId,
        rect: Rect,
        _parent_border_x: Option<i16>,
        _parent_border_y: Option<i16>,
    ) -> Vec<ScrollbarZone> {
        vec![ScrollbarZone {
            id,
            axis: self.axis,
            rect: self.track(rect),
        }]
    }
}

impl From<Scrollbar> for ScrollbarNode {
    fn from(scrollbar: Scrollbar) -> Self {
        Self {
            target: scrollbar.target,
            axis: match scrollbar.orientation {
                Orientation::Vertical => ScrollbarAxis::Vertical,
                Orientation::Horizontal => ScrollbarAxis::Horizontal,
            },
            config: scrollbar.config,
        }
    }
}

impl From<ScrollbarNode> for NodeKind {
    fn from(node: ScrollbarNode) -> Self {
        NodeKind::Scrollbar(node)
    }
}
