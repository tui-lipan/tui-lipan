use crate::callback::Callback;
use std::hash::Hash;
use std::sync::Arc;

use crate::core::element::{Element, ElementKind};
use crate::layout::drag_source_layout_hint::drag_source_snapshot_collapse_key;
use crate::layout::hash::LayoutHash;
use crate::style::{Length, Style, StyleSlot};

use super::payload::{
    DragCancelEvent, DragPayload, DragPreview, DragPreviewAnchor, DragSlot, DragSlotAxis,
    DragStartEvent, DragStartedEvent,
};

/// Callback used to start a drag and produce its payload.
/// Handler used to start drag and produce payload.
pub type DragStartHandler = Arc<dyn Fn(DragStartEvent) -> Option<Box<dyn DragPayload>>>;

/// Wrapper widget that turns its child into a drag source.
#[derive(Clone)]
pub struct DragSource {
    pub(crate) child: Option<Box<Element>>,
    pub(crate) on_drag_start: Option<DragStartHandler>,
    pub(crate) on_drag_cancel: Option<crate::callback::Callback<DragCancelEvent>>,
    pub(crate) on_drag_started: Option<crate::callback::Callback<DragStartedEvent>>,
    pub(crate) drag_group: Option<Arc<str>>,
    pub(crate) preview: DragPreview,
    pub(crate) preview_element: Option<Box<Element>>,
    pub(crate) preview_anchor: DragPreviewAnchor,
    pub(crate) hide_source_while_dragging: bool,
    pub(crate) dragging_style: StyleSlot,
    pub(crate) drag_slot: DragSlot,
    pub(crate) drag_slot_axis: DragSlotAxis,
    pub(crate) preview_max_width: Option<u16>,
    pub(crate) preview_max_height: Option<u16>,
    pub(crate) threshold: (u16, u16),
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) on_focus: Option<Callback<()>>,
    pub(crate) on_blur: Option<Callback<()>>,
    pub(crate) enabled: bool,
}

impl Default for DragSource {
    fn default() -> Self {
        Self {
            child: None,
            on_drag_start: None,
            on_drag_cancel: None,
            on_drag_started: None,
            drag_group: None,
            preview: DragPreview::None,
            preview_element: None,
            preview_anchor: DragPreviewAnchor::Free,
            hide_source_while_dragging: true,
            dragging_style: StyleSlot::Inherit,
            drag_slot: DragSlot::Collapse,
            drag_slot_axis: DragSlotAxis::default(),
            preview_max_width: None,
            preview_max_height: None,
            threshold: (3, 3),
            enabled: true,
            focusable: false,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
        }
    }
}

impl DragSource {
    /// Create an empty drag source wrapper.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the wrapped child element.
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.child = Some(Box::new(child.into()));
        self
    }

    /// Set drag-start callback that returns the payload for this drag.
    pub fn on_drag_start(
        mut self,
        cb: impl Fn(DragStartEvent) -> Option<Box<dyn DragPayload>> + 'static,
    ) -> Self {
        self.on_drag_start = Some(Arc::new(cb));
        self
    }

    /// Set cancellation callback fired when drop fails or is canceled.
    pub fn on_drag_cancel(mut self, cb: crate::callback::Callback<DragCancelEvent>) -> Self {
        self.on_drag_cancel = Some(cb);
        self
    }

    /// Callback fired once when the drag activates (after the movement threshold).
    pub fn on_drag_started(mut self, cb: crate::callback::Callback<DragStartedEvent>) -> Self {
        self.on_drag_started = Some(cb);
        self
    }

    /// Restrict this source to a compatibility group.
    pub fn drag_group(mut self, group: impl Into<Arc<str>>) -> Self {
        self.drag_group = Some(group.into());
        self
    }

    /// Remove any compatibility group restriction.
    pub fn clear_drag_group(mut self) -> Self {
        self.drag_group = None;
        self
    }

    /// Configure drag preview behavior.
    pub fn preview(mut self, preview: DragPreview) -> Self {
        self.preview = preview;
        self
    }

    /// Configure a simple text preview label.
    pub fn preview_label(mut self, label: impl Into<Arc<str>>) -> Self {
        self.preview = DragPreview::Label(label.into());
        self
    }

    /// Render a snapshot of the drag source's cells near the cursor as a drag preview.
    pub fn preview_snapshot(mut self) -> Self {
        self.preview = DragPreview::SourceSnapshot;
        self.preview_element = None;
        self
    }

    /// Render a live floating element near the pointer while dragging.
    ///
    /// Unlike [`Self::preview_snapshot`], the element reconciles on every render so the floating
    /// preview can update dynamically (for example, showing a badge for the hovered drop target).
    pub fn preview_element(mut self, element: impl Into<Element>) -> Self {
        self.preview = DragPreview::Element;
        self.preview_element = Some(Box::new(element.into()));
        self
    }

    /// Control how a floating [`DragPreview::Element`] tracks the pointer.
    ///
    /// Can change dynamically while dragging (for example, switching from
    /// [`DragPreviewAnchor::VerticalRail`] inside a sidebar to
    /// [`DragPreviewAnchor::CursorOffset`] when dragged out to another pane).
    pub fn preview_anchor(mut self, anchor: DragPreviewAnchor) -> Self {
        self.preview_anchor = anchor;
        self
    }

    /// Whether the wrapped child is hidden in place while this drag source is actively dragging
    /// with [`DragPreview::SourceSnapshot`] or [`DragPreview::Element`]. Default `true`.
    ///
    /// When `false`, the source keeps its normal layout size and stays painted. [`DragSlot`]
    /// applies only while the source is hidden.
    pub fn hide_source_while_dragging(mut self, hide: bool) -> Self {
        self.hide_source_while_dragging = hide;
        self
    }

    /// Disable preview rendering.
    pub fn no_preview(mut self) -> Self {
        self.preview = DragPreview::None;
        self.preview_element = None;
        self
    }

    /// Style overlay while this source is actively dragging (tint, reserved slot, label preview).
    pub fn dragging_style(mut self, style: Style) -> Self {
        self.dragging_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed dragging style with the given style.
    pub fn extend_dragging_style(mut self, style: Style) -> Self {
        self.dragging_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit dragging style from the active theme.
    pub fn inherit_dragging_style(mut self) -> Self {
        self.dragging_style = StyleSlot::Inherit;
        self
    }

    /// Set the dragging style slot directly.
    pub fn dragging_style_slot(mut self, slot: StyleSlot) -> Self {
        self.dragging_style = slot;
        self
    }

    /// Main-axis space reserved at the source while dragging with [`DragPreview::SourceSnapshot`].
    pub fn drag_slot(mut self, slot: DragSlot) -> Self {
        self.drag_slot = slot;
        self
    }

    /// Shorthand for `drag_slot(DragSlot::Collapse)`.
    pub fn drag_slot_collapse(mut self) -> Self {
        self.drag_slot = DragSlot::Collapse;
        self
    }

    /// Same as `drag_slot(DragSlot::Specified(len))`.
    pub fn drag_slot_length(mut self, len: Length) -> Self {
        self.drag_slot = DragSlot::Specified(len);
        self
    }

    /// Which axis [`DragSlot`] sizes apply on when not inside a `VStack` / `HStack`.
    pub fn drag_slot_axis(mut self, axis: DragSlotAxis) -> Self {
        self.drag_slot_axis = axis;
        self
    }

    /// Cap floating `SourceSnapshot` width. `None` paints the full source width.
    pub fn preview_max_width(mut self, max_width: Option<u16>) -> Self {
        self.preview_max_width = max_width;
        self
    }

    /// Cap floating `SourceSnapshot` height. `None` paints the full source height.
    pub fn preview_max_height(mut self, max_height: Option<u16>) -> Self {
        self.preview_max_height = max_height;
        self
    }

    /// Cap both floating preview axes. `None` per axis means no cap on that axis.
    pub fn preview_max_size(mut self, max_width: Option<u16>, max_height: Option<u16>) -> Self {
        self.preview_max_width = max_width;
        self.preview_max_height = max_height;
        self
    }

    /// Set the same pointer movement threshold on both axes before drag starts.
    ///
    /// The default is three cells. Use [`Self::drag_threshold`] to set columns and rows separately.
    pub fn threshold(self, threshold: u16) -> Self {
        self.drag_threshold(threshold, threshold)
    }

    /// Set horizontal (columns) and vertical (rows) movement needed to start a drag.
    ///
    /// Reaching either threshold activates the drag. For example, `(3, 1)` starts after three
    /// columns or one row, accounting for terminal cells being taller than they are wide.
    /// A zero threshold activates on the first drag event, as with [`Self::threshold`].
    pub fn drag_threshold(mut self, columns: u16, rows: u16) -> Self {
        self.threshold = (columns, rows);
        self
    }

    /// Enable keyboard dragging (default false). Enter or Space picks up and drops.
    /// Arrows cycle compatible targets, Home/End choose before/after, Esc cancels.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Include this focusable control in Tab traversal (default true).
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Called when this control gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Called when this control loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    /// Disable or enable this drag source.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.enabled = !disabled;
        self
    }
}

impl From<DragSource> for Element {
    fn from(value: DragSource) -> Self {
        Element::new(ElementKind::DragSource(value))
    }
}

impl LayoutHash for DragSource {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        self.enabled.hash(hasher);
        self.on_drag_start.is_some().hash(hasher);
        self.on_drag_cancel.is_some().hash(hasher);
        self.on_drag_started.is_some().hash(hasher);
        self.drag_group.hash(hasher);
        self.preview.hash(hasher);
        self.preview_anchor.hash(hasher);
        self.hide_source_while_dragging.hash(hasher);
        self.dragging_style.hash(hasher);
        self.drag_slot.hash(hasher);
        self.drag_slot_axis.hash(hasher);
        self.preview_max_width.hash(hasher);
        self.preview_max_height.hash(hasher);
        self.threshold.hash(hasher);
        // Include the collapse hint so the measure cache invalidates when a
        // hidden source-slot drag starts or ends. A visible source does not
        // change size, so the hint is not part of its hash.
        if self.preview.uses_source_slot() && self.hide_source_while_dragging {
            drag_source_snapshot_collapse_key().hash(hasher);
        }
        if let Some(preview_el) = self.preview_element.as_deref() {
            recurse(preview_el)?.hash(hasher);
        }
        if let Some(child) = self.child.as_ref() {
            recurse(child.as_ref())?.hash(hasher);
        }
        Some(())
    }
}
