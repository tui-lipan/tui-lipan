use std::sync::Arc;

use crate::callback::Callback;
use crate::core::node::{NodeKind, WidgetNode};
use crate::style::{Rect, Style};
use crate::widgets::Orientation;

use super::{
    Splitter, SplitterHandleMode, SplitterPaneLimits, SplitterResizeEvent, sizes_to_weights,
};

#[derive(Clone)]
pub struct SplitterNode {
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
    pub selected_handle: usize,
    pub reset_weights: Option<Arc<[f32]>>,
    pub orientation: Orientation,
    pub weights: Vec<f32>,
    pub weights_nonce: u32,
    pub split_id: Option<Arc<str>>,
    pub on_resize_live: Option<Callback<SplitterResizeEvent>>,
    pub on_resize: Option<Callback<SplitterResizeEvent>>,
    pub min_size: u16,
    pub pane_limits: Vec<SplitterPaneLimits>,
    pub handle_mode: SplitterHandleMode,
    pub handle_symbol: char,
    pub handle_style: Style,
    pub handle_hover_style: Style,
    pub handle_active_style: Style,
    pub handle_pointer_shape: Option<crate::PointerShape>,
    pub handle_active_pointer_shape: Option<crate::PointerShape>,
    pub handle_rects: Vec<Rect>,
    pub pane_sizes: Vec<u16>,
    pub active_handle: Option<usize>,
}

impl SplitterNode {
    /// Whether handles ride the pane border seam instead of a reserved gutter.
    pub(crate) fn rides_border(&self) -> bool {
        matches!(self.handle_mode, SplitterHandleMode::Border)
    }

    pub(crate) fn handle_at(&self, x: i16, y: i16) -> Option<usize> {
        self.handle_rects
            .iter()
            .position(|rect| rect.contains(x, y))
    }

    pub(crate) fn emit_resize(&self, callback: &Option<Callback<SplitterResizeEvent>>) {
        if let Some(callback) = callback {
            callback.emit(SplitterResizeEvent {
                split_id: self.split_id.clone(),
                weights: self.weights.clone(),
            });
        }
    }

    pub(crate) fn set_drag_sizes(&mut self, sizes: Vec<u16>) {
        self.pane_sizes = sizes;
        self.weights = sizes_to_weights(&self.pane_sizes);
    }
}

impl WidgetNode for SplitterNode {
    fn is_focusable(&self) -> bool {
        self.focusable && !self.handle_rects.is_empty()
    }
    fn is_tab_stop(&self) -> bool {
        self.is_focusable() && self.tab_stop
    }
    fn on_focus_callback(&self) -> Option<&Callback<()>> {
        self.on_focus.as_ref()
    }
    fn on_blur_callback(&self) -> Option<&Callback<()>> {
        self.on_blur.as_ref()
    }

    fn interactive_pointer_shape_at(
        &self,
        x: i16,
        y: i16,
        _rect: Rect,
    ) -> Option<crate::PointerShape> {
        self.handle_at(x, y)?;
        Some(match self.orientation {
            Orientation::Horizontal => crate::PointerShape::NsResize,
            Orientation::Vertical => crate::PointerShape::EwResize,
        })
    }

    fn has_pointer_shape(&self) -> bool {
        self.handle_pointer_shape.is_some() || self.handle_active_pointer_shape.is_some()
    }

    fn pointer_shape_at(&self, x: i16, y: i16, _rect: Rect) -> Option<crate::PointerShape> {
        let handle = self.handle_at(x, y)?;
        if self.active_handle == Some(handle) {
            self.drag_pointer_shape()
        } else {
            self.handle_pointer_shape
        }
    }

    fn drag_pointer_shape(&self) -> Option<crate::PointerShape> {
        self.handle_active_pointer_shape
            .or(self.handle_pointer_shape)
    }

    fn has_on_click(&self) -> bool {
        !self.handle_rects.is_empty()
    }

    fn is_hoverable(&self) -> bool {
        !self.handle_rects.is_empty()
    }

    fn hit_test_refinement(&self, x: i16, y: i16, _rect: Rect) -> Option<bool> {
        let hit = self.handle_at(x, y).is_some();
        Some(hit)
    }
}

impl From<Splitter> for SplitterNode {
    fn from(value: Splitter) -> Self {
        Self {
            focusable: value.focusable,
            tab_stop: value.tab_stop,
            on_focus: value.on_focus,
            on_blur: value.on_blur,
            selected_handle: 0,
            reset_weights: None,
            orientation: value.orientation,
            weights: value.weights,
            weights_nonce: value.weights_nonce,
            split_id: value.split_id.clone(),
            on_resize_live: value.on_resize_live.clone(),
            on_resize: value.on_resize.clone(),
            min_size: value.min_size,
            pane_limits: value.pane_limits,
            handle_mode: value.handle_mode,
            handle_symbol: value.handle_symbol,
            handle_style: value.handle_style,
            handle_hover_style: value.handle_hover_style,
            handle_active_style: value.handle_active_style,
            handle_pointer_shape: value.handle_pointer_shape,
            handle_active_pointer_shape: value.handle_active_pointer_shape,
            handle_rects: Vec::new(),
            pane_sizes: Vec::new(),
            active_handle: None,
        }
    }
}

impl From<SplitterNode> for NodeKind {
    fn from(node: SplitterNode) -> Self {
        NodeKind::Splitter(node)
    }
}
