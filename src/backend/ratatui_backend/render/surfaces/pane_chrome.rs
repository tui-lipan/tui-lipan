//! Keep the trailing edges of a framed terminal pane on its visual rectangle.
//!
//! The terminal and its backing cells keep their allocation during a size transition. The
//! trailing border cells move as narrow sibling surfaces, clipped away from the body and from
//! each other. Motion updates only geometry until the pane settles.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect as BufferRect;

use crate::app::presentation::{OverlaySurfaceKey, PaintedOverlay, PaneEdge, SurfaceGeometry};
use crate::backend::ratatui_backend::image_target::ImageTarget;
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::host::{PixelPoint, PixelRect, PixelSize};
use crate::style::Rect;

#[derive(Clone, Copy, Default)]
pub(super) struct Chrome {
    right: bool,
    bottom: bool,
}

impl Chrome {
    pub(super) fn for_pane(tree: &NodeTree, id: NodeId) -> Self {
        let pane = tree.node(id);
        let NodeKind::Animated(animated) = &pane.kind else {
            return Self::default();
        };
        let (width, height) = pane_backing_size(animated, pane.rect);
        let resizing_width = (animated.size_layout_w.is_some()
            || animated.surface_size_delta.0.abs() > 1e-4)
            && width > 1;
        let resizing_height = (animated.size_layout_h.is_some()
            || animated.surface_size_delta.1.abs() > 1e-4)
            && height > 1;
        if !resizing_width && !resizing_height {
            return Self::default();
        }

        let right = i32::from(pane.rect.x) + i32::from(width);
        let bottom = i32::from(pane.rect.y) + i32::from(height);
        let mut chrome = Self::default();
        let mut nodes: Vec<NodeId> = pane.children.to_vec();
        while let Some(id) = nodes.pop() {
            if !tree.is_valid(id) {
                continue;
            }
            let node = tree.node(id);
            if let NodeKind::Frame(frame) = &node.kind
                && frame.border
            {
                chrome.right |= resizing_width
                    && frame.border_edges.has_right()
                    && i32::from(node.rect.x) + i32::from(node.rect.w) == right;
                chrome.bottom |= resizing_height
                    && frame.border_edges.has_bottom()
                    && i32::from(node.rect.y) + i32::from(node.rect.h) == bottom;
            }
            nodes.extend(node.children.iter().copied());
        }
        chrome
    }

    pub(super) fn edges(self) -> impl Iterator<Item = PaneEdge> {
        [
            self.right.then_some(PaneEdge::Right),
            self.bottom.then_some(PaneEdge::Bottom),
            (self.right && self.bottom).then_some(PaneEdge::Corner),
        ]
        .into_iter()
        .flatten()
    }

    /// The boundary of the trailing cells is measured before applying the workspace clip,
    /// so clipped panes do not grow a new border along the edge of the workspace.
    pub(super) fn geometry(
        self,
        whole: SurfaceGeometry,
        visual_size: (f32, f32),
        cell_size: PixelSize,
        edge: Option<PaneEdge>,
    ) -> SurfaceGeometry {
        let cw = cell_size.width.max(1) as f32;
        let ch = cell_size.height.max(1) as f32;
        let cw_i = i32::try_from(cell_size.width.max(1)).unwrap_or(1);
        let ch_i = i32::try_from(cell_size.height.max(1)).unwrap_or(1);
        let clip_right = whole
            .clip
            .x
            .saturating_add(i32::try_from(whole.clip.width).unwrap_or(i32::MAX));
        let clip_bottom = whole
            .clip
            .y
            .saturating_add(i32::try_from(whole.clip.height).unwrap_or(i32::MAX));
        let raw_right = whole
            .origin
            .x
            .saturating_add(((visual_size.0 - 1.0) * cw).round().max(0.0) as i32);
        let raw_bottom = whole
            .origin
            .y
            .saturating_add(((visual_size.1 - 1.0) * ch).round().max(0.0) as i32);
        // When the trailing edge is unclipped, anchor its 1-cell border strip flush with the exact
        // `whole.clip` trailing pixel so resizing the top/left edge never introduces 1px rounding
        // jitter between `origin + (vis - 1)*cell` and `clip_end - cell`.
        let right = if (clip_right - cw_i - raw_right).abs() <= 1 {
            clip_right - cw_i
        } else {
            raw_right
        };
        let bottom = if (clip_bottom - ch_i - raw_bottom).abs() <= 1 {
            clip_bottom - ch_i
        } else {
            raw_bottom
        };
        let on_right = matches!(edge, Some(PaneEdge::Right | PaneEdge::Corner));
        let on_bottom = matches!(edge, Some(PaneEdge::Bottom | PaneEdge::Corner));
        let clip = whole.clip;
        let end = |at: i32, len: u32| i64::from(at) + i64::from(len);
        let cut_x = i64::from(right).clamp(i64::from(clip.x), end(clip.x, clip.width));
        let cut_y = i64::from(bottom).clamp(i64::from(clip.y), end(clip.y, clip.height));
        let x = if on_right { cut_x } else { i64::from(clip.x) };
        let y = if on_bottom { cut_y } else { i64::from(clip.y) };
        let end_x = if self.right && !on_right {
            cut_x
        } else {
            end(clip.x, clip.width)
        };
        let end_y = if self.bottom && !on_bottom {
            cut_y
        } else {
            end(clip.y, clip.height)
        };
        SurfaceGeometry {
            origin: PixelPoint {
                x: if on_right { right } else { whole.origin.x },
                y: if on_bottom { bottom } else { whole.origin.y },
            },
            clip: PixelRect {
                x: x as i32,
                y: y as i32,
                width: (end_x - x) as u32,
                height: (end_y - y) as u32,
            },
            shadow: if edge.is_some() { None } else { whole.shadow },
            ..whole
        }
    }

    pub(super) fn paint_edge(
        body: &PaintedOverlay,
        id: NodeId,
        part: PaneEdge,
        geometry: SurfaceGeometry,
        cell_size: PixelSize,
    ) -> PaintedOverlay {
        let width = body.cells.area.width;
        let height = body.cells.area.height;
        let x = if matches!(part, PaneEdge::Right | PaneEdge::Corner) {
            width - 1
        } else {
            0
        };
        let y = if matches!(part, PaneEdge::Bottom | PaneEdge::Corner) {
            height - 1
        } else {
            0
        };
        let source = BufferRect::new(x, y, width - x, height - y);
        let mut cells = Buffer::empty(BufferRect::new(0, 0, source.width, source.height));
        for row in 0..source.height {
            for col in 0..source.width {
                cells[(col, row)] = body.cells[(x + col, y + row)].clone();
            }
        }
        PaintedOverlay {
            key: OverlaySurfaceKey::PaneEdge(id, part),
            origin: geometry.origin,
            clip: geometry.clip,
            opacity: geometry.opacity,
            backdrop: None,
            backdrop_channels: crate::host::BackdropChannels::Background,
            // The strips are corners of the same pane: they round on the pane's box, not their own.
            corner_radius: geometry.corner_radius,
            shadow: None,
            shadow_clip: None,
            chrome_box: geometry.chrome_box,
            scroll_meta: None,
            local_cursor: None,
            cells,
            extras: body.extras.crop(source),
            transparent: None,
            images: ImageTarget::host(cell_size),
        }
    }
}

pub(super) fn pane_backing_size(
    animated: &crate::widgets::internal::AnimatedNode,
    rect: Rect,
) -> (u16, u16) {
    let extra_w = if animated.surface_size_delta.0 > 1e-4 {
        animated.surface_size_delta.0.ceil() as u16
    } else {
        0
    };
    let extra_h = if animated.surface_size_delta.1 > 1e-4 {
        animated.surface_size_delta.1.ceil() as u16
    } else {
        0
    };
    (
        rect.w
            .saturating_add(extra_w)
            .max(animated.size_layout_w.unwrap_or(0)),
        rect.h
            .saturating_add(extra_h)
            .max(animated.size_layout_h.unwrap_or(0)),
    )
}

/// Cell-sized chrome for panes that must be painted in painter order on the base surface.
pub(super) fn merged_frame_rect(
    tree: &NodeTree,
    frame: &crate::core::node::Node,
    mut rect: Rect,
) -> Rect {
    let mut parent = frame.parent;
    while let Some(id) = parent {
        let node = tree.node(id);
        if let NodeKind::Animated(animated) = &node.kind
            && animated.size_is_animating()
            && super::is_moving_pane(tree, id)
        {
            let (w, h) = pane_backing_size(animated, node.rect);
            let (visual_w, visual_h) = animated.visual_size_cells((node.rect.w, node.rect.h));
            let x = i32::from(frame.rect.x) - i32::from(node.rect.x);
            let y = i32::from(frame.rect.y) - i32::from(node.rect.y);
            if animated.size_layout_w.is_some() && x + i32::from(rect.w) == i32::from(w) {
                rect.w = (i32::from(visual_w) - x).clamp(0, i32::from(u16::MAX)) as u16;
            }
            if animated.size_layout_h.is_some() && y + i32::from(rect.h) == i32::from(h) {
                rect.h = (i32::from(visual_h) - y).clamp(0, i32::from(u16::MAX)) as u16;
            }
            break;
        }
        parent = node.parent;
    }
    rect
}
