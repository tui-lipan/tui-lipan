use crate::render::renderers::simple_diagram::{SimpleDiagramRenderCtx, render_simple_diagram};
use crate::style::{Rect, Theme};
use crate::widgets::internal::ErDiagramNode;
pub(crate) fn render_er_diagram(
    f: &mut crate::render::Frame<'_>,
    node: &ErDiagramNode,
    theme: &Theme,
    rect: Rect,
    clip_rect: Rect,
) {
    render_simple_diagram(
        f,
        theme,
        rect,
        clip_rect,
        SimpleDiagramRenderCtx {
            focus: None,
            row_styles: Some(&node.row_styles),
            style: node.style,
            padding: node.padding,
            node_padding: node.node_padding,
            boxes: &node.boxes,
            edges: &node.edges,
            output: &node.output,
        },
    );
}
