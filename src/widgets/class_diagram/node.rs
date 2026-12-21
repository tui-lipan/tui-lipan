use std::sync::Arc;

use crate::core::node::WidgetNode;
use crate::style::{Padding, Style};
use crate::widgets::common::simple_diagram::{
    SimpleDiagramBox, SimpleDiagramEdge, SimpleDiagramOutput,
};

use super::ClassDiagram;

#[derive(Clone)]
pub struct ClassDiagramNode {
    pub(crate) paint: crate::render::renderers::PaintDiagram<Self>,
    pub(crate) style: Style,
    pub(crate) padding: Padding,
    pub(crate) node_padding: Padding,
    pub(crate) relations: Arc<[super::ClassRelation]>,
    pub(crate) boxes: Arc<[SimpleDiagramBox]>,
    pub(crate) edges: Arc<[SimpleDiagramEdge]>,
    pub(crate) output: Arc<SimpleDiagramOutput>,
}

impl WidgetNode for ClassDiagramNode {}

impl From<ClassDiagram> for ClassDiagramNode {
    fn from(value: ClassDiagram) -> Self {
        let boxes = super::layout::class_boxes(&value);
        let edges = super::layout::class_edges(&value);
        let output = crate::widgets::common::simple_diagram::build_simple_diagram_output(
            &boxes,
            &edges,
            value.node_padding,
            value.layer_gap,
            value.node_gap,
        );
        Self {
            paint: crate::render::renderers::class_diagram::render_class_diagram,
            style: value.style,
            padding: value.padding,
            node_padding: value.node_padding,
            relations: value.relations,
            boxes: boxes.into(),
            edges: edges.into(),
            output: Arc::new(output),
        }
    }
}
