use crate::core::component::FocusContext;
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::measure::{min_size_constrained, with_frame_measure_context};
use crate::layout::reconcile::{ElementReconcile, OverlayState, ReconcileCtx, reconcile_element};
use crate::layout::tag::can_reuse;
use crate::style::{Align, Rect};
use crate::widgets::Frame;

use super::box_metrics::{FrameJoinOverlap, compute_frame_geometry};

fn rect_right(rect: Rect) -> i16 {
    rect.x.saturating_add(rect.w as i16).saturating_sub(1)
}

fn rect_bottom(rect: Rect) -> i16 {
    rect.y.saturating_add(rect.h as i16).saturating_sub(1)
}

fn spans_overlap(a_start: i16, a_end: i16, b_start: i16, b_end: i16) -> bool {
    a_start <= b_end && b_start <= a_end
}

fn frame_join_overlap(tree: &NodeTree, id: NodeId, frame: &Frame) -> (bool, bool) {
    if !frame.props.join_frame || !frame.props.has_border() {
        return (false, false);
    }

    let node = tree.node(id);
    let Some(parent_id) = node.parent else {
        return (false, false);
    };

    let self_rect = node.rect.inset(frame.props.decoration_outside_padding());
    if self_rect.is_empty() {
        return (false, false);
    }

    let self_left = self_rect.x;
    let self_top = self_rect.y;
    let self_right = rect_right(self_rect);
    let self_bottom = rect_bottom(self_rect);

    let mut join_left = false;
    let mut join_top = false;

    let parent = tree.node(parent_id);
    for &sibling_id in &parent.children {
        if sibling_id == id || !tree.is_valid(sibling_id) {
            continue;
        }

        let sibling = tree.node(sibling_id);
        let sibling_rect = match &sibling.kind {
            NodeKind::Frame(sibling_props) => {
                if !sibling_props.join_frame || !sibling_props.has_border() {
                    continue;
                }
                let r = sibling
                    .rect
                    .inset(sibling_props.decoration_outside_padding());
                if r.is_empty() {
                    continue;
                }
                r
            }
            NodeKind::HStack(_) | NodeKind::VStack(_) | NodeKind::Grid(_) | NodeKind::Flow(_) => {
                // Frame can join with a stack when adjacent (e.g. caption Frame below
                // HStack of image Frames). Use the stack's rect directly.
                if sibling.rect.is_empty() {
                    continue;
                }
                sibling.rect
            }
            _ => continue,
        };

        let sibling_left = sibling_rect.x;
        let sibling_top = sibling_rect.y;
        let sibling_right = rect_right(sibling_rect);
        let sibling_bottom = rect_bottom(sibling_rect);

        if sibling_right.saturating_add(1) == self_left
            && spans_overlap(sibling_top, sibling_bottom, self_top, self_bottom)
        {
            join_left = true;
        }

        if sibling_bottom.saturating_add(1) == self_top
            && spans_overlap(sibling_left, sibling_right, self_left, self_right)
        {
            join_top = true;
        }

        if join_left && join_top {
            break;
        }
    }

    (join_left, join_top)
}

pub(crate) fn reconcile_frame(
    tree: &mut NodeTree,
    epoch: u32,
    id: NodeId,
    frame: &Frame,
    rect: Rect,
    focus: Option<&FocusContext>,
    overlay_state: &mut OverlayState,
) -> NodeId {
    let old_children = {
        let node = tree.node_mut(id);
        node.rect = rect;
        node.kind = NodeKind::Frame(frame.props.clone());
        std::mem::take(&mut node.children)
    };

    // A root frame resolves its own percentages, unless an overlay layout already did.
    let has_parent = tree.node(id).parent.is_some() || overlay_state.sized_root;
    let (join_left, join_top) = frame_join_overlap(tree, id, frame);
    let join_overlap = FrameJoinOverlap {
        left: join_left,
        top: join_top,
    };
    if let NodeKind::Frame(props) = &mut tree.node_mut(id).kind {
        props.join_overlap = join_overlap;
    }
    let geometry = compute_frame_geometry(&frame.props, rect, join_overlap, has_parent);
    let content = geometry.content_rect;
    let header_rect = geometry.header_rect;
    let mut frame_clip = content;
    if let Some(header) = header_rect {
        let x1 = frame_clip.x.min(header.x);
        let y1 = frame_clip.y.min(header.y);
        let x2 = (frame_clip.x.saturating_add(frame_clip.w as i16))
            .max(header.x.saturating_add(header.w as i16));
        let y2 = (frame_clip.y.saturating_add(frame_clip.h as i16))
            .max(header.y.saturating_add(header.h as i16));
        frame_clip = Rect {
            x: x1,
            y: y1,
            w: x2.saturating_sub(x1).max(0) as u16,
            h: y2.saturating_sub(y1).max(0) as u16,
        };
    }

    let reuse_header = frame.header.as_deref().and_then(|header| {
        old_children
            .iter()
            .copied()
            .find(|id| tree.is_valid(*id) && can_reuse(tree.node(*id), header))
    });
    let reuse_child = frame.child.as_deref().and_then(|child| {
        old_children.iter().copied().find(|id| {
            tree.is_valid(*id) && Some(*id) != reuse_header && can_reuse(tree.node(*id), child)
        })
    });

    let mut new_children = old_children;
    new_children.clear();

    if let (Some(header), Some(rect)) = (frame.header.as_deref(), header_rect) {
        let prev_local_host_bounds = overlay_state.push_local_host_clip(frame_clip);
        let header_id = reconcile_element(
            &mut ReconcileCtx {
                tree,
                epoch,
                focus,
                overlay_state,
            },
            ElementReconcile {
                reuse: reuse_header,
                parent: Some(id),
                el: header,
                rect,
            },
        );
        overlay_state.local_host_bounds = prev_local_host_bounds;
        new_children.push(header_id);
    }

    if let Some(child) = frame.child.as_deref() {
        let child_rect = match frame.props.child_align {
            Align::Start | Align::Stretch => content,
            Align::Center => {
                let (child_w, child_h) = with_frame_measure_context(frame, || {
                    min_size_constrained(child, Some(content.w), Some(content.h))
                });
                let w = child_w.min(content.w);
                let h = child_h.min(content.h);
                let x = content
                    .x
                    .saturating_add((content.w.saturating_sub(w) / 2) as i16);
                let y = content
                    .y
                    .saturating_add((content.h.saturating_sub(h) / 2) as i16);
                Rect { x, y, w, h }
            }
            Align::End => {
                let (child_w, child_h) = with_frame_measure_context(frame, || {
                    min_size_constrained(child, Some(content.w), Some(content.h))
                });
                let w = child_w.min(content.w);
                let h = child_h.min(content.h);
                let x = content.x.saturating_add(content.w.saturating_sub(w) as i16);
                let y = content.y.saturating_add(content.h.saturating_sub(h) as i16);
                Rect { x, y, w, h }
            }
        };
        let prev_constraint_avail = overlay_state
            .constraint_avail
            .replace((content.w, content.h));
        let prev_local_host_bounds = overlay_state.push_local_host_clip(frame_clip);
        let child_id = reconcile_element(
            &mut ReconcileCtx {
                tree,
                epoch,
                focus,
                overlay_state,
            },
            ElementReconcile {
                reuse: reuse_child,
                parent: Some(id),
                el: child,
                rect: child_rect,
            },
        );
        overlay_state.local_host_bounds = prev_local_host_bounds;
        overlay_state.constraint_avail = prev_constraint_avail;
        new_children.push(child_id);
    }

    let node = tree.node_mut(id);
    node.children = new_children;

    id
}

/// Recompute `join_overlap` across all join-enabled frames in `tree`, matching the renderer's
/// `build_join_index` / `frame_join_overlap_indexed` pass so hit-testing sees the exact seams
/// drawn on screen even across nested containers.
pub(crate) fn sync_frame_join_overlaps(tree: &mut NodeTree) {
    let mut join_frames = Vec::new();
    let mut eligible = Vec::new();

    for node in tree.iter() {
        match &node.kind {
            NodeKind::Frame(props) if props.join_frame && props.has_border() => {
                let r = node.rect.inset(props.decoration_outside_padding());
                if !r.is_empty() {
                    join_frames.push((node.id, r));
                    eligible.push((node.id, r));
                }
            }
            NodeKind::HStack(_) | NodeKind::VStack(_) | NodeKind::Grid(_) | NodeKind::Flow(_)
                if !node.rect.is_empty() =>
            {
                eligible.push((node.id, node.rect));
            }
            _ => {}
        }
    }

    if join_frames.is_empty() {
        return;
    }

    let mut by_right_edge = eligible.clone();
    by_right_edge.sort_by_key(|(_, r)| rect_right(*r));
    let mut by_bottom_edge = eligible;
    by_bottom_edge.sort_by_key(|(_, r)| rect_bottom(*r));

    for (node_id, self_rect) in join_frames {
        let self_left = self_rect.x;
        let self_top = self_rect.y;
        let self_right = rect_right(self_rect);
        let self_bottom = rect_bottom(self_rect);

        let mut overlap = FrameJoinOverlap::default();

        let target_right = self_left.saturating_sub(1);
        let start = by_right_edge.partition_point(|(_, r)| rect_right(*r) < target_right);
        for &(id, r) in &by_right_edge[start..] {
            if rect_right(r) != target_right {
                break;
            }
            if id != node_id && spans_overlap(r.y, rect_bottom(r), self_top, self_bottom) {
                overlap.left = true;
                break;
            }
        }

        let target_bottom = self_top.saturating_sub(1);
        let start = by_bottom_edge.partition_point(|(_, r)| rect_bottom(*r) < target_bottom);
        for &(id, r) in &by_bottom_edge[start..] {
            if rect_bottom(r) != target_bottom {
                break;
            }
            if id != node_id && spans_overlap(r.x, rect_right(r), self_left, self_right) {
                overlap.top = true;
                break;
            }
        }

        if let NodeKind::Frame(props) = &mut tree.node_mut(node_id).kind {
            props.join_overlap = overlap;
        }
    }
}
