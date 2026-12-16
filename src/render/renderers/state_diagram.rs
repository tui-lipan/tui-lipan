use crate::render::renderers::simple_diagram::{SimpleDiagramRenderCtx, render_simple_diagram};
use crate::style::{Rect, Theme};
use crate::widgets::internal::StateDiagramNode;
pub(crate) fn render_state_diagram(
    f: &mut crate::render::Frame<'_>,
    node: &StateDiagramNode,
    theme: &Theme,
    rect: Rect,
    clip_rect: Rect,
    focused: bool,
) {
    render_simple_diagram(
        f,
        theme,
        rect,
        clip_rect,
        SimpleDiagramRenderCtx {
            focus: node
                .focus
                .target
                .as_ref()
                .filter(|_| focused)
                .map(|id| (id.as_ref(), node.focus.overlay(theme, focused, id))),
            row_styles: None,
            style: node.style,
            padding: node.padding,
            node_padding: node.node_padding,
            boxes: &node.boxes,
            edges: &node.edges,
            output: &node.output,
        },
    );
}
