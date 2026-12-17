use crate::core::node::{Node, NodeId, NodeKind, NodeTree};
use crate::style::{BorderStyle, Edge, Rect, ScrollbarVariant, Style};
use crate::widgets::DecorationPlacement;
use crate::widgets::internal::{FrameGeometry, FrameJoinOverlap, compute_frame_geometry};

use super::RenderState;
use super::offset::{RenderOffset, parent_render_offset};

pub(crate) fn scroll_view_clip_rect(
    tree: &NodeTree,
    parent_id: Option<NodeId>,
    content: crate::render::layout::Rect,
) -> Option<Rect> {
    scroll_view_clip_rect_inner(tree, parent_id, content, RenderOffset::ZERO, false)
}

pub(crate) fn scroll_view_clip_rect_with_offset(
    state: &RenderState<'_, '_, '_>,
    node: &Node,
    node_offset: RenderOffset,
) -> Option<Rect> {
    let cur_offset = parent_render_offset(state.ctx.tree, node.id, node_offset);
    scroll_view_clip_rect_inner(state.ctx.tree, node.parent, state.content, cur_offset, true)
}

fn scroll_view_clip_rect_inner(
    tree: &NodeTree,
    mut parent_id: Option<NodeId>,
    content: crate::render::layout::Rect,
    mut cur_offset: RenderOffset,
    track_offset: bool,
) -> Option<Rect> {
    let mut clip: Option<Rect> = None;

    while let Some(id) = parent_id {
        let node = tree.node(id);
        if let NodeKind::ScrollView(scroll_view) = &node.kind {
            let mut rect = if track_offset {
                cur_offset.apply_to_rect(node.rect)
            } else {
                node.rect
            };
            rect.x = rect.x.saturating_add(content.x as i16);
            rect.y = rect.y.saturating_add(content.y as i16);

            let mut inner = rect.inner(scroll_view.props.border, scroll_view.props.padding);

            if scroll_view.show_scroll_indicators {
                if scroll_view.top_indicator {
                    inner.y = inner.y.saturating_add(1);
                    inner.h = inner.h.saturating_sub(1);
                }
                if scroll_view.bottom_indicator {
                    inner.h = inner.h.saturating_sub(1);
                }
            }

            // Mirror `render_scroll_view`: an integrated scrollbar draws on the
            // ScrollView's own border, or - when it is borderless - on the first
            // *ancestor* `Frame` that exposes an edge. Checking only the direct
            // parent clipped a column off nested ScrollViews that render their
            // scrollbar on a grandparent frame.
            let use_integrated = scroll_view.scrollbar
                && matches!(scroll_view.scrollbar_variant, ScrollbarVariant::Integrated)
                && (scroll_view.props.border
                    || tree
                        .ancestor_frame_integrated_vscrollbar_x(node.parent)
                        .is_some());
            let use_standalone = scroll_view.scrollbar && !use_integrated;

            if use_standalone && inner.w > 0 {
                inner.w = inner
                    .w
                    .saturating_sub(1u16.saturating_add(scroll_view.scrollbar_gap));
            }

            clip = Some(match clip {
                Some(existing) => existing.intersection(&inner),
                None => inner,
            });
        }

        if track_offset {
            cur_offset = parent_render_offset(tree, id, cur_offset);
        }
        parent_id = node.parent;
    }

    clip
}

/// Vertical integrated scrollbar on a parent [`Frame`](crate::widgets::Frame) edge (border or
/// `DecorationPlacement::Border` strip).
#[derive(Clone, Copy)]
pub(crate) struct FrameIntegratedVTrack {
    pub track_x: i16,
    /// Every cell the track can take on screen: its column, the frame's full height.
    pub strip: Rect,
    pub track_glyph: Option<char>,
    pub border_style_fallback: BorderStyle,
    pub track_style: Style,
}

/// Horizontal integrated scrollbar on a parent frame edge (border or border-like decoration).
#[derive(Clone, Copy)]
pub(crate) struct FrameIntegratedHTrack {
    pub track_y: i16,
    /// Every cell the track can take on screen: its row, the frame's full width.
    pub strip: Rect,
    pub track_glyph: Option<char>,
    pub border_style_fallback: BorderStyle,
    pub track_style: Style,
}

#[derive(Clone, Copy)]
pub(crate) struct ParentFrameIntegratedTracks {
    pub v: Option<FrameIntegratedVTrack>,
    pub h: Option<FrameIntegratedHTrack>,
}

fn frame_parent_hover_active(
    state: &RenderState<'_, '_, '_>,
    parent_id: NodeId,
    props: &crate::widgets::internal::FrameNode,
) -> (bool, bool) {
    let active = state.focus_chain.contains(&parent_id);
    let is_hovered = if props.hover_style().is_some_and(|s| !s.is_empty()) {
        frame_contains_hovered_node(state, parent_id)
    } else {
        Some(parent_id) == state.ctx.hovered
    };
    (active, is_hovered)
}

pub(crate) fn frame_contains_hovered_node(
    state: &RenderState<'_, '_, '_>,
    frame_id: NodeId,
) -> bool {
    state.ctx.hovered.is_some_and(|hovered| {
        hovered == frame_id || state.ctx.tree.is_descendant(frame_id, hovered)
    })
}

/// Shared context for resolving integrated tracks on a single `Frame` node.
struct FrameTrackCtx {
    active: bool,
    is_hovered: bool,
    geometry: FrameGeometry,
    has_border: bool,
    border_style: BorderStyle,
    border_render_style: Style,
}

fn frame_track_ctx<'a>(
    state: &'a RenderState<'_, '_, '_>,
    frame_id: NodeId,
    frame_offset: RenderOffset,
) -> Option<(FrameTrackCtx, &'a crate::widgets::internal::FrameNode)> {
    let parent = state.ctx.tree.node(frame_id);
    let NodeKind::Frame(props) = &parent.kind else {
        return None;
    };
    let (active, is_hovered) = frame_parent_hover_active(state, frame_id, props);
    let screen_rect = state.placed_rect(parent.rect, frame_offset);
    let geometry = compute_frame_geometry(props, screen_rect, FrameJoinOverlap::default(), true);

    let (border_render_style, border_style) = if props.has_border() {
        crate::render::renderers::frame::render::resolve_block_style(props, active, is_hovered)
    } else {
        (Style::new(), BorderStyle::Plain)
    };

    Some((
        FrameTrackCtx {
            active,
            is_hovered,
            geometry,
            has_border: props.has_border(),
            border_style,
            border_render_style,
        },
        props,
    ))
}

fn vtrack_strip(ctx: &FrameTrackCtx, track_x: i16) -> Rect {
    let frame = ctx.geometry.frame_rect;
    Rect {
        x: track_x,
        y: frame.y,
        w: 1,
        h: frame.h,
    }
}

fn htrack_strip(ctx: &FrameTrackCtx, track_y: i16) -> Rect {
    let frame = ctx.geometry.frame_rect;
    Rect {
        x: frame.x,
        y: track_y,
        w: frame.w,
        h: 1,
    }
}

fn frame_integrated_vtrack_from(
    ctx: &FrameTrackCtx,
    props: &crate::widgets::internal::FrameNode,
) -> Option<FrameIntegratedVTrack> {
    if ctx.has_border {
        let track_x = ctx.geometry.vscrollbar_track_x?;
        return Some(FrameIntegratedVTrack {
            track_x,
            strip: vtrack_strip(ctx, track_x),
            track_glyph: None,
            border_style_fallback: ctx.border_style,
            track_style: ctx.border_render_style,
        });
    }

    let deco = props
        .decorations
        .iter()
        .find(|d| d.placement == DecorationPlacement::Border && d.edge == Edge::Right)
        .or_else(|| {
            props
                .decorations
                .iter()
                .find(|d| d.placement == DecorationPlacement::Border && d.edge == Edge::Left)
        })?;

    let track_x = match deco.edge {
        Edge::Right => ctx.geometry.vscrollbar_track_x?,
        Edge::Left => ctx.geometry.vscrollbar_track_x?,
        _ => return None,
    };

    let track_style = crate::render::renderers::frame::render::resolve_edge_decoration_style(
        deco,
        ctx.active,
        ctx.is_hovered,
    );
    let glyph = deco.glyph.resolve(deco.edge);

    Some(FrameIntegratedVTrack {
        track_x,
        strip: vtrack_strip(ctx, track_x),
        track_glyph: Some(glyph),
        border_style_fallback: BorderStyle::Plain,
        track_style,
    })
}

fn frame_integrated_htrack_from(
    ctx: &FrameTrackCtx,
    props: &crate::widgets::internal::FrameNode,
) -> Option<FrameIntegratedHTrack> {
    if ctx.has_border {
        let track_y = ctx.geometry.hscrollbar_track_y?;
        return Some(FrameIntegratedHTrack {
            track_y,
            strip: htrack_strip(ctx, track_y),
            track_glyph: None,
            border_style_fallback: ctx.border_style,
            track_style: ctx.border_render_style,
        });
    }

    let deco = props
        .decorations
        .iter()
        .find(|d| d.placement == DecorationPlacement::Border && d.edge == Edge::Bottom)
        .or_else(|| {
            props
                .decorations
                .iter()
                .find(|d| d.placement == DecorationPlacement::Border && d.edge == Edge::Top)
        })?;

    let track_y = match deco.edge {
        Edge::Bottom => ctx.geometry.hscrollbar_track_y?,
        Edge::Top => ctx.geometry.hscrollbar_track_y?,
        _ => return None,
    };

    let track_style = crate::render::renderers::frame::render::resolve_edge_decoration_style(
        deco,
        ctx.active,
        ctx.is_hovered,
    );
    let glyph = deco.glyph.resolve(deco.edge);

    Some(FrameIntegratedHTrack {
        track_y,
        strip: htrack_strip(ctx, track_y),
        track_glyph: Some(glyph),
        border_style_fallback: BorderStyle::Plain,
        track_style,
    })
}

fn frame_integrated_vtrack_at(
    state: &RenderState<'_, '_, '_>,
    frame_id: NodeId,
    frame_offset: RenderOffset,
) -> Option<FrameIntegratedVTrack> {
    let (ctx, props) = frame_track_ctx(state, frame_id, frame_offset)?;
    frame_integrated_vtrack_from(&ctx, props)
}

fn frame_integrated_tracks_at(
    state: &RenderState<'_, '_, '_>,
    frame_id: NodeId,
    frame_offset: RenderOffset,
) -> Option<ParentFrameIntegratedTracks> {
    let (ctx, props) = frame_track_ctx(state, frame_id, frame_offset)?;
    let v = frame_integrated_vtrack_from(&ctx, props);
    let h = frame_integrated_htrack_from(&ctx, props);
    if v.is_none() && h.is_none() {
        return None;
    }
    Some(ParentFrameIntegratedTracks { v, h })
}

/// Vertical integrated track: walk from `node`'s parent up to the root and use the first ancestor
/// [`Frame`](crate::widgets::Frame) that exposes a right/left edge, placed at that frame's active
/// [`RenderOffset`] (including any split-surface origin shift or overlay slide).
pub(crate) fn ancestor_frame_integrated_vtrack(
    state: &RenderState<'_, '_, '_>,
    node: &Node,
    node_offset: RenderOffset,
) -> Option<FrameIntegratedVTrack> {
    let mut cur_offset = parent_render_offset(state.ctx.tree, node.id, node_offset);
    let mut cur = node.parent;
    while let Some(id) = cur {
        if let Some(t) = frame_integrated_vtrack_at(state, id, cur_offset) {
            return Some(t);
        }
        cur_offset = parent_render_offset(state.ctx.tree, id, cur_offset);
        cur = state.ctx.tree.node(id).parent;
    }
    None
}

/// Integrated tracks for widgets with both scroll axes.
///
/// Resolve each axis independently. A nearer frame may expose only a horizontal
/// edge while a farther frame provides the vertical edge, or vice versa.
pub(crate) fn ancestor_frame_integrated_tracks(
    state: &RenderState<'_, '_, '_>,
    node: &Node,
    node_offset: RenderOffset,
) -> Option<ParentFrameIntegratedTracks> {
    let mut tracks = ParentFrameIntegratedTracks { v: None, h: None };
    let mut cur_offset = parent_render_offset(state.ctx.tree, node.id, node_offset);
    let mut cur = node.parent;

    while let Some(id) = cur {
        if let Some(t) = frame_integrated_tracks_at(state, id, cur_offset) {
            tracks.v = tracks.v.or(t.v);
            tracks.h = tracks.h.or(t.h);
            if tracks.v.is_some() && tracks.h.is_some() {
                break;
            }
        }
        cur_offset = parent_render_offset(state.ctx.tree, id, cur_offset);
        cur = state.ctx.tree.node(id).parent;
    }

    if tracks.v.is_none() && tracks.h.is_none() {
        None
    } else {
        Some(tracks)
    }
}

fn rect_right(rect: Rect) -> i16 {
    rect.x.saturating_add(rect.w as i16).saturating_sub(1)
}

fn rect_bottom(rect: Rect) -> i16 {
    rect.y.saturating_add(rect.h as i16).saturating_sub(1)
}

fn spans_overlap(a_start: i16, a_end: i16, b_start: i16, b_end: i16) -> bool {
    a_start <= b_end && b_start <= a_end
}

fn frame_border_rect(node_rect: Rect, props: &crate::widgets::internal::FrameNode) -> Rect {
    compute_frame_geometry(props, node_rect, FrameJoinOverlap::default(), true).frame_rect
}

/// Pre-collected join-eligible rectangles for O(1) adjacency lookups.
///
/// Built once per render pass to avoid the O(F*N) full-tree scan that the
/// previous `frame_join_overlap` performed for every join-enabled Frame.
#[derive(Default)]
pub(crate) struct JoinIndex {
    /// Join-eligible rects sorted by right-edge x-coordinate.
    by_right_edge: Vec<(NodeId, Rect)>,
    /// Join-eligible rects sorted by bottom-edge y-coordinate.
    by_bottom_edge: Vec<(NodeId, Rect)>,
}

pub(crate) fn build_join_index(tree: &NodeTree) -> JoinIndex {
    let mut eligible: Vec<(NodeId, Rect)> = Vec::new();

    for node in tree.iter() {
        let rect = match &node.kind {
            NodeKind::Frame(props) => {
                if !props.join_frame || !props.has_border() {
                    continue;
                }
                let r = frame_border_rect(node.rect, props);
                if r.is_empty() {
                    continue;
                }
                r
            }
            NodeKind::HStack(_) | NodeKind::VStack(_) | NodeKind::Grid(_) | NodeKind::Flow(_) => {
                if node.rect.is_empty() {
                    continue;
                }
                node.rect
            }
            _ => continue,
        };
        eligible.push((node.id, rect));
    }

    let mut by_right_edge = eligible.clone();
    by_right_edge.sort_by_key(|(_, r)| rect_right(*r));

    let mut by_bottom_edge = eligible;
    by_bottom_edge.sort_by_key(|(_, r)| rect_bottom(*r));

    JoinIndex {
        by_right_edge,
        by_bottom_edge,
    }
}

pub(crate) fn frame_join_overlap_indexed(
    join_index: &JoinIndex,
    node_id: NodeId,
    props: &crate::widgets::internal::FrameNode,
    node_rect: Rect,
) -> FrameJoinOverlap {
    if !props.join_frame || !props.has_border() {
        return FrameJoinOverlap::default();
    }

    let self_rect = frame_border_rect(node_rect, props);
    if self_rect.is_empty() {
        return FrameJoinOverlap::default();
    }

    let self_left = self_rect.x;
    let self_top = self_rect.y;
    let self_right = rect_right(self_rect);
    let self_bottom = rect_bottom(self_rect);

    let mut overlap = FrameJoinOverlap::default();

    // Check left adjacency: find nodes whose right_edge == self_left - 1
    let target_right = self_left.saturating_sub(1);
    let start = join_index
        .by_right_edge
        .partition_point(|(_, r)| rect_right(*r) < target_right);
    for &(id, r) in &join_index.by_right_edge[start..] {
        if rect_right(r) != target_right {
            break;
        }
        if id == node_id {
            continue;
        }
        if spans_overlap(r.y, rect_bottom(r), self_top, self_bottom) {
            overlap.left = true;
            break;
        }
    }

    // Check top adjacency: find nodes whose bottom_edge == self_top - 1
    let target_bottom = self_top.saturating_sub(1);
    let start = join_index
        .by_bottom_edge
        .partition_point(|(_, r)| rect_bottom(*r) < target_bottom);
    for &(id, r) in &join_index.by_bottom_edge[start..] {
        if rect_bottom(r) != target_bottom {
            break;
        }
        if id == node_id {
            continue;
        }
        if spans_overlap(r.x, rect_right(r), self_left, self_right) {
            overlap.top = true;
            break;
        }
    }

    overlap
}
