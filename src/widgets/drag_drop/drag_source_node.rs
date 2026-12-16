use crate::callback::Callback;
use std::sync::Arc;

use crate::core::node::{NodeId, NodeKind, WidgetNode};
use crate::style::{StyleSlot, Theme, ThemeRole};

use super::drag_source::{DragSource, DragStartHandler};
use super::payload::{DragCancelEvent, DragPreview, DragPreviewAnchor, DragSlot, DragStartedEvent};

/// Runtime node for `DragSource`.
#[derive(Clone)]
pub struct DragSourceNode {
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
    pub keyboard_dragging: bool,
    pub on_drag_start: Option<DragStartHandler>,
    pub on_drag_cancel: Option<crate::callback::Callback<DragCancelEvent>>,
    pub on_drag_started: Option<crate::callback::Callback<DragStartedEvent>>,
    pub drag_group: Option<Arc<str>>,
    pub preview: DragPreview,
    pub preview_child: Option<NodeId>,
    pub preview_anchor: DragPreviewAnchor,
    pub hide_source_while_dragging: bool,
    pub dragging_style: StyleSlot,
    pub drag_slot: DragSlot,
    pub preview_max_width: Option<u16>,
    pub preview_max_height: Option<u16>,
    pub threshold: (u16, u16),
    pub enabled: bool,
    pub is_dragging: bool,
}

impl Default for DragSourceNode {
    fn default() -> Self {
        Self {
            on_drag_start: None,
            on_drag_cancel: None,
            on_drag_started: None,
            drag_group: None,
            preview: DragPreview::None,
            preview_child: None,
            preview_anchor: DragPreviewAnchor::Free,
            hide_source_while_dragging: true,
            dragging_style: StyleSlot::Inherit,
            drag_slot: DragSlot::Collapse,
            preview_max_width: None,
            preview_max_height: None,
            threshold: (3, 3),
            focusable: false,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            keyboard_dragging: false,
            enabled: true,
            is_dragging: false,
        }
    }
}

impl WidgetNode for DragSourceNode {
    fn is_disabled(&self) -> bool {
        !self.enabled
    }
    fn is_focusable(&self) -> bool {
        self.focusable && self.on_drag_start.is_some()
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

    fn has_on_click(&self) -> bool {
        self.enabled && self.on_drag_start.is_some()
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        self.enabled
            && (self
                .dragging_style
                .resolves_non_empty(theme, ThemeRole::DragSource)
                || self.on_drag_start.is_some())
    }
}

impl From<DragSource> for DragSourceNode {
    fn from(value: DragSource) -> Self {
        Self {
            on_drag_start: value.on_drag_start,
            on_drag_cancel: value.on_drag_cancel,
            on_drag_started: value.on_drag_started,
            drag_group: value.drag_group,
            preview: value.preview,
            preview_child: None,
            preview_anchor: value.preview_anchor,
            hide_source_while_dragging: value.hide_source_while_dragging,
            dragging_style: value.dragging_style,
            drag_slot: value.drag_slot,
            preview_max_width: value.preview_max_width,
            preview_max_height: value.preview_max_height,
            threshold: value.threshold,
            focusable: value.focusable,
            tab_stop: value.tab_stop,
            on_focus: value.on_focus,
            on_blur: value.on_blur,
            keyboard_dragging: false,
            enabled: value.enabled,
            is_dragging: false,
        }
    }
}

impl From<DragSourceNode> for NodeKind {
    fn from(node: DragSourceNode) -> Self {
        NodeKind::DragSource(node)
    }
}
