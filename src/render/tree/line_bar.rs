//! Paint source-line markers in existing chrome. A splitter owns its seam
//! until its post-pass, so only those marks need to be deferred.
use super::frame_integration::frame_join_overlap_indexed;
use super::offset::{RenderOffset, parent_render_offset};
use super::{NodeId, NodeKind, Rect, RenderState, Style, to_cell_style};
use crate::core::node::Node;
use crate::style::{Color, Edge};
use crate::widgets::document_view::node::VisualLineKind;
use crate::widgets::{DecorationGlyph, Orientation};

#[derive(Default)]
pub(super) struct LineBars(Vec<Pending>);

struct Pending {
    splitter: NodeId,
    index: usize,
    x: i16,
    y: i16,
    color: Color,
}

#[derive(Clone, Copy)]
enum Track {
    Edge(i16),
    Handle(NodeId, usize, i16),
    Gutter(i16),
}

fn track(
    state: &RenderState<'_, '_, '_>,
    node: &Node,
    inner: Rect,
    gutter: u16,
    inset: u16,
    node_offset: RenderOffset,
) -> Option<Track> {
    let x = inner.x.saturating_sub(1);
    let mut child = node.id;
    let mut current = Some(node.id);
    let mut cur_offset = node_offset;
    while let Some(id) = current {
        let parent = state.ctx.tree.node(id);
        let left = state.placed_rect(parent.rect, cur_offset).x;
        match &parent.kind {
            NodeKind::Frame(frame) => {
                let join = frame_join_overlap_indexed(state.ctx.join_index, id, frame, parent.rect);
                let joined_left =
                    i16::from(frame.join_frame && frame.border_edges.has_left() && join.left);
                let left = left
                    .saturating_add(frame.decoration_outside_padding().left as i16)
                    .saturating_sub(joined_left);
                if left == x
                    && (frame.border_padding().left > 0
                        || frame.decoration_border_content_inset().left > 0)
                {
                    return Some(Track::Edge(x));
                }
            }
            NodeKind::DocumentView(doc) if doc.border && left == x => return Some(Track::Edge(x)),
            NodeKind::TextArea(area) if area.border && left == x => return Some(Track::Edge(x)),
            NodeKind::HStack(_) => {
                // In a split diff the right pane follows a Divider, not a handle.
                let previous = parent
                    .children
                    .iter()
                    .take_while(|&&id| id != child)
                    .last()
                    .map(|&id| state.ctx.tree.node(id));
                if let Some(prev) = previous
                    && matches!(&prev.kind,NodeKind::Divider(d) if d.orientation == Orientation::Vertical)
                    && state.placed_rect(prev.rect, cur_offset).x == x
                    && prev.rect.w == 1
                    && prev.rect.y <= node.rect.y
                    && i32::from(prev.rect.y) + i32::from(prev.rect.h)
                        >= i32::from(node.rect.y) + i32::from(node.rect.h)
                {
                    return Some(Track::Edge(x));
                }
            }
            NodeKind::Splitter(split) if split.orientation == Orientation::Vertical => {
                if let Some(index) = split
                    .handle_rects
                    .iter()
                    .position(|r| r.w == 1 && state.placed_rect(*r, cur_offset).x == x)
                {
                    return Some(Track::Handle(id, index, x));
                }
            }
            _ => {}
        }
        cur_offset = parent_render_offset(state.ctx.tree, id, cur_offset);
        child = id;
        current = parent.parent;
    }
    // A leading inset or the gap after the numbers. Never overwrite a digit.
    (gutter > 0 && gutter <= inner.w).then(|| {
        Track::Gutter(if inset > 0 {
            inner.x
        } else {
            inner.x.saturating_add((gutter - 1) as i16)
        })
    })
}

fn mark(f: &mut crate::render::Frame<'_>, x: i16, y: i16, color: Color, gutter: bool) {
    if x < 0 || y < 0 {
        return;
    }
    let Some(cell) = f.buffer_mut().cell_mut((x as u16, y as u16)) else {
        return;
    };
    // Keep corners, cross-junctions, scrollbar thumbs and custom gutter text.
    if !matches!(cell.symbol(), "│" | "┃" | "║" | "|" | "▎" | " ")
        || (gutter && cell.symbol() != " ")
    {
        return;
    }
    cell.set_char(DecorationGlyph::AutoHeavy.resolve(Edge::Left))
        .set_style(to_cell_style(Style::new().fg(color)));
}

impl LineBars {
    pub(super) fn finish(
        &mut self,
        state: &mut RenderState<'_, '_, '_>,
        id: NodeId,
        hovered: Option<usize>,
        active: Option<usize>,
        focused: Option<usize>,
        clip: Option<Rect>,
    ) {
        self.0.retain(|m| {
            if m.splitter != id {
                return true;
            }
            if Some(m.index) != hovered
                && Some(m.index) != active
                && Some(m.index) != focused
                && clip.is_none_or(|c| c.contains(m.x, m.y))
            {
                mark(state.f, m.x, m.y, m.color, false);
            }
            false
        });
    }

    pub(super) fn paint(
        &mut self,
        state: &mut RenderState<'_, '_, '_>,
        node: &Node,
        rect: Rect,
        clip: Option<Rect>,
        render_offset: RenderOffset,
    ) {
        #[cfg(feature = "diff-view")]
        let preview = match &node.kind {
            NodeKind::DocumentView(doc) => doc.diff_line_click.as_ref(),
            NodeKind::TextArea(area) => area.diff_line_click.as_ref(),
            _ => None,
        };
        #[cfg(feature = "diff-view")]
        let preview_enabled = preview.is_some();
        #[cfg(not(feature = "diff-view"))]
        let preview_enabled = false;

        // Both overlays use the exact same visible row mapping. Keep normal
        // text widgets out of this pass when neither feature is enabled.
        let (bar, inner, gutter, inset, height, offset, _row_width) = match &node.kind {
            NodeKind::DocumentView(doc) if doc.line_bar.is_some() || preview_enabled => {
                let inner = rect.inner(doc.border, doc.padding);
                let layout = doc.content_layout(inner);
                let row_width = u16::try_from(layout.content_x.saturating_sub(inner.x))
                    .unwrap_or(0)
                    .saturating_add(layout.content_width);
                (
                    doc.line_bar.as_ref(),
                    inner,
                    doc.gutter_width(),
                    doc.gutter_gap,
                    layout.content_height,
                    doc.scroll_offset,
                    row_width,
                )
            }
            NodeKind::TextArea(area) if area.line_bar.is_some() || preview_enabled => {
                let m = area.metrics(rect);
                let row_width = u16::try_from(m.content_rect.x.saturating_sub(m.inner_rect.x))
                    .unwrap_or(0)
                    .saturating_add(m.content_rect.w);
                (
                    area.line_bar.as_ref(),
                    m.inner_rect,
                    m.gutter_width,
                    area.gutter_gap,
                    m.content_rect.h,
                    area.scroll_offset,
                    row_width,
                )
            }
            _ => return,
        };
        let visible = clip.map_or(inner, |c| inner.intersection(&c));
        if visible.is_empty() {
            return;
        }
        let marker = bar.filter(|_| visible.x == inner.x).zip(track(
            state,
            node,
            inner,
            gutter,
            inset,
            render_offset,
        ));
        if marker.is_none() && !preview_enabled {
            return;
        }
        let first = visible.y.abs_diff(inner.y);
        for row in first..height.min(first.saturating_add(visible.h)) {
            let y = inner.y.saturating_add(row as i16);
            let i = offset + usize::from(row);
            let (source, synthetic) = match &node.kind {
                NodeKind::DocumentView(doc) => {
                    let Some(line) = doc.visual_cache.lines.get(i) else {
                        break;
                    };
                    let padding = matches!(&line.kind, VisualLineKind::Text { continuation: true, spans, .. } if spans.is_empty());
                    (
                        line.source_line,
                        padding || matches!(line.kind, VisualLineKind::CodeBlockChrome { .. }),
                    )
                }
                NodeKind::TextArea(area) => {
                    let Some(line) = area
                        .visual_cache
                        .latest_lines()
                        .and_then(|lines| lines.get(i))
                    else {
                        break;
                    };
                    (
                        line.line_num.saturating_sub(1),
                        line.continuation && line.start == line.end,
                    )
                }
                _ => unreachable!(),
            };
            #[cfg(feature = "diff-view")]
            if let Some(config) = preview
                && let Some(style) = state
                    .ctx
                    .tree
                    .diff_line_range_preview_style(node.id, config, source)
            {
                let row = Rect {
                    x: inner.x,
                    y,
                    w: _row_width,
                    h: 1,
                };
                super::patch_diff_line_range_preview_row(state.f, row, clip, style);
            }
            let Some((bar, target)) = marker else {
                continue;
            };
            if synthetic {
                continue;
            }
            let Some(color) = bar(source, node.active_theme()) else {
                continue;
            };
            match target {
                Track::Handle(splitter, index, x) => self.0.push(Pending {
                    splitter,
                    index,
                    x,
                    y,
                    color,
                }),
                Track::Edge(x) => mark(state.f, x, y, color, false),
                Track::Gutter(x) => mark(state.f, x, y, color, true),
            }
        }
    }
}
