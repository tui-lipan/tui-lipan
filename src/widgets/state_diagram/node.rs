use crate::widgets::common::diagram_focus::DiagramFocus;
use std::sync::Arc;

use super::{StateDiagram, StateNodeEvent, StateSpec};
use crate::callback::Callback;
use crate::core::node::WidgetNode;
use crate::style::{Padding, Style};
use crate::widgets::common::simple_diagram::{
    SimpleDiagramBox, SimpleDiagramEdge, SimpleDiagramOutput,
};

#[derive(Clone)]
pub struct StateDiagramNode {
    pub(crate) paint: crate::render::renderers::PaintFocusableDiagram<Self>,
    pub(crate) focus: DiagramFocus<Arc<str>, StateNodeEvent>,
    pub(crate) current: Option<Arc<str>>,
    pub(crate) states: Arc<[StateSpec]>,
    pub(crate) style: Style,
    pub(crate) padding: Padding,
    pub(crate) node_padding: Padding,
    pub(crate) boxes: Arc<[SimpleDiagramBox]>,
    pub(crate) edges: Arc<[SimpleDiagramEdge]>,
    pub(crate) output: Arc<SimpleDiagramOutput>,
}

impl StateDiagramNode {
    pub(crate) fn event(&self, id: &Arc<str>) -> Option<StateNodeEvent> {
        self.states
            .iter()
            .find(|s| &s.id == id)
            .map(|s| StateNodeEvent {
                id: s.id.clone(),
                label: s.label.clone(),
                kind: s.kind,
            })
    }

    pub(crate) fn hit(&self, rect: crate::Rect, x: i16, y: i16) -> Option<StateNodeEvent> {
        let inner = rect.inset(self.padding);
        if !inner.contains(x, y) {
            return None;
        }
        let item = self.output.boxes.iter().find(|b| {
            b.rect
                .contains(x.saturating_sub(inner.x), y.saturating_sub(inner.y))
        })?;
        self.event(&self.states.get(item.spec_index)?.id)
    }
}

impl WidgetNode for StateDiagramNode {
    fn hit_test_refinement(&self, x: i16, y: i16, rect: crate::Rect) -> Option<bool> {
        self.is_focusable().then(|| self.hit(rect, x, y).is_some())
    }

    fn is_focusable(&self) -> bool {
        self.focus.focusable()
    }
    fn is_tab_stop(&self) -> bool {
        self.is_focusable() && self.focus.tab_stop
    }
    fn on_focus_callback(&self) -> Option<&Callback<()>> {
        self.focus.on_focus.as_ref()
    }
    fn on_blur_callback(&self) -> Option<&Callback<()>> {
        self.focus.on_blur.as_ref()
    }
}

impl From<StateDiagram> for StateDiagramNode {
    fn from(value: StateDiagram) -> Self {
        let boxes = super::layout::state_boxes(&value);
        let edges = super::layout::state_edges(&value);
        let output = crate::widgets::common::simple_diagram::build_simple_diagram_output(
            &boxes,
            &edges,
            value.node_padding,
            value.layer_gap,
            value.node_gap,
        );
        let mut focus = value.focus;
        focus.target = focus
            .target
            .filter(|id| value.states.iter().any(|state| state.id == *id))
            .or_else(|| value.states.first().map(|state| state.id.clone()));
        Self {
            paint: crate::render::renderers::state_diagram::render_state_diagram,
            focus,
            current: value.current,
            states: value.states,
            style: value.style,
            padding: value.padding,
            node_padding: value.node_padding,
            boxes: boxes.into(),
            edges: edges.into(),
            output: Arc::new(output),
        }
    }
}
