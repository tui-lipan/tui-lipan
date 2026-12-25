use crate::core::element::Key;
use crate::core::node::{Node, NodeId, NodeKind, ScrollbarAxis, ScrollbarZone, WidgetNode};
use crate::style::{Rect, ScrollbarConfig};
use crate::utils::scrollbar::ScrollbarMetrics;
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

impl Node {
    /// First row, item or column a scrollable widget shows along `axis`.
    pub(crate) fn scroll_offset(&self, axis: ScrollbarAxis) -> usize {
        let vertical = axis == ScrollbarAxis::Vertical;
        match &self.kind {
            NodeKind::ScrollView(view) if vertical => usize::from(view.scroll_offset),
            NodeKind::ScrollView(view) => view.h_offset,
            NodeKind::List(list) if vertical => list.offset,
            NodeKind::Table(table) if vertical => table.offset,
            NodeKind::TextArea(area) if vertical => area.scroll_offset,
            NodeKind::TextArea(area) => area.h_scroll_offset,
            NodeKind::DocumentView(doc) if vertical => doc.scroll_offset,
            NodeKind::DocumentView(doc) => doc.h_scroll_offset,
            _ => 0,
        }
    }

    /// Resolve the target viewport independently of where its track is drawn.
    /// Built-in and detached tracks use the same range, including gutters,
    /// header gaps, visual lines and variable row heights.
    pub(crate) fn scrollbar_metrics(
        &self,
        axis: ScrollbarAxis,
        track_len: usize,
        half_cell: bool,
    ) -> Option<ScrollbarMetrics> {
        if self.rect.is_empty() || track_len == 0 {
            return None;
        }
        let vertical = axis == ScrollbarAxis::Vertical;
        let (total, visible, offset) = match &self.kind {
            NodeKind::ScrollView(view) if !vertical || view.axis.vertical_enabled() => {
                return view.scrollbar_metrics(axis, track_len, half_cell);
            }
            NodeKind::List(list) if vertical && !list.disabled => {
                let inner = self.rect.inner(list.border, list.padding);
                if inner.is_empty() {
                    return None;
                }
                return crate::widgets::list::utils::list_scrollbar_metrics_for_track(
                    &list.items,
                    list.offset,
                    usize::from(inner.h),
                    track_len,
                    list.show_scroll_indicators,
                    half_cell,
                );
            }
            NodeKind::Table(table) if vertical && !table.disabled => {
                let body = table.body_rect(self.rect);
                if body.is_empty() {
                    return None;
                }
                let visible = table.rows.len().saturating_sub(table.max_offset(body.h));
                (table.rows.len(), visible, table.offset)
            }
            NodeKind::TextArea(area) if !area.disabled => {
                let content = area.content_rect(self.rect);
                if content.is_empty() {
                    return None;
                }
                if vertical {
                    (
                        area.visual_lines_count,
                        usize::from(content.h),
                        area.scroll_offset,
                    )
                } else if !area.wrap {
                    (
                        area.max_line_width,
                        usize::from(content.w),
                        area.h_scroll_offset,
                    )
                } else {
                    return None;
                }
            }
            NodeKind::DocumentView(doc) => {
                let content = doc.content_layout(self.rect.inner(doc.border, doc.padding));
                if content.content_width == 0 || content.content_height == 0 {
                    return None;
                }
                if vertical {
                    (
                        doc.total_visual_lines,
                        usize::from(content.content_height),
                        doc.scroll_offset,
                    )
                } else if !doc.wrap {
                    (
                        usize::from(doc.max_line_width),
                        usize::from(content.content_width),
                        doc.h_scroll_offset,
                    )
                } else {
                    return None;
                }
            }
            _ => return None,
        };
        if visible == 0 || total <= visible {
            return None;
        }
        Some(if half_cell {
            ScrollbarMetrics::new_with_half_track(total, visible, offset, track_len)
        } else {
            ScrollbarMetrics::new_with_track(total, visible, offset, track_len)
        })
    }
}
