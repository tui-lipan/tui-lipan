use crate::backend::ratatui_backend::common::{
    DEFAULT_SCROLLBAR_THUMB, ScrollbarAppearance, ScrollbarScrollState, render_hscrollbar,
    render_vscrollbar_half_block, render_vscrollbar_with_metrics, resolve_scrollbar_thumb_style,
    to_ratatui_rect,
};
use crate::backend::ratatui_backend::render::RenderState;
use crate::core::node::{Node, NodeKind, ScrollbarAxis};
use crate::style::Rect;
use crate::style::resolve::resolve_scrollbar_theme;
use crate::widgets::internal::ScrollbarNode;

pub(crate) fn render_scrollbar_node(
    state: &mut RenderState<'_, '_, '_>,
    node: &Node,
    scrollbar: &ScrollbarNode,
    rect: Rect,
    clip_bounds: Option<Rect>,
) {
    let Some((target, metrics)) = state.ctx.tree.linked_scrollbar(node.id) else {
        return;
    };
    let NodeKind::ScrollView(scroll_view) = &state.ctx.tree.node(target).kind else {
        return;
    };

    let track = scrollbar.track(rect);
    let thumb_char = scrollbar.config.thumb.unwrap_or(DEFAULT_SCROLLBAR_THUMB);
    let (thumb_style, thumb_focus_style, track_style) = resolve_scrollbar_theme(
        node.active_theme(),
        scrollbar.config.thumb_style,
        scrollbar.config.thumb_focus_style,
        scrollbar.config.track_style,
    );
    let thumb_style = resolve_scrollbar_thumb_style(
        state.focus_chain.contains(&target),
        thumb_style,
        thumb_focus_style,
    );
    let clip_rect = clip_bounds.map(to_ratatui_rect);

    match scrollbar.axis {
        ScrollbarAxis::Vertical => {
            if scrollbar.half_cell() {
                render_vscrollbar_half_block(
                    state.f,
                    track,
                    metrics,
                    thumb_style,
                    track_style,
                    clip_rect,
                );
            } else {
                render_vscrollbar_with_metrics(
                    state.f,
                    track,
                    metrics,
                    thumb_char,
                    thumb_style,
                    track_style,
                    clip_rect,
                );
            }
        }
        ScrollbarAxis::Horizontal => {
            render_hscrollbar(
                state.f,
                track,
                ScrollbarScrollState {
                    offset: scroll_view.h_offset,
                    visible: scroll_view.viewport_width as usize,
                    total: scroll_view.content_width as usize,
                },
                ScrollbarAppearance {
                    thumb_char,
                    thumb_style,
                    track_style,
                    clip_rect,
                    metrics_cache: Some(state.ctx.scrollbar_metrics_cache),
                },
            );
        }
    }
}
