use crate::callback::{Callback, KeyHandler};
use crate::core::node::{NodeId, NodeKind, NodeTree, WidgetNode};
use crate::render::tree::RenderState;
use crate::style::{BorderStyle, Padding, Rect, Style, StyleSlot, Theme, ThemeRole};
use crate::widgets::ScrollEvent;

use super::{
    HexArea, HexAreaChangeEvent, HexAreaCursorEvent, HexAreaDeltaEvent, HexAreaEditEvent, HexBuffer,
};

type HexAreaClickFn = fn(
    &mut NodeTree,
    NodeId,
    crate::core::event::MouseEvent,
    u16,
    u16,
    &mut std::collections::HashMap<NodeId, crate::app::interaction_state::HexPendingEdit>,
) -> Option<crate::app::input::drag::HexAreaDrag>;

/// Layout, paint, input, drag, click, selection and semantic entry points for `HexArea`.
///
/// Shared dispatchers call through this table so the linker can drop the hex
/// editor/viewer implementation from apps that never construct a `HexArea`.
pub(crate) struct HexAreaDispatch {
    pub(crate) measure: fn(&HexArea) -> (u16, u16),
    pub(crate) reconcile:
        fn(&mut NodeTree, NodeId, &HexArea, Rect, &crate::style::LayoutConstraints) -> NodeId,
    pub(crate) paint: fn(
        &mut RenderState<'_, '_, '_>,
        NodeId,
        &HexAreaNode,
        Rect,
        crate::render::layout::Rect,
        Option<Rect>,
    ),
    pub(crate) handle_key: fn(
        &mut NodeTree,
        NodeId,
        crate::core::event::KeyEvent,
        &mut crate::app::input::handlers::KeyCtx<'_>,
    ) -> bool,
    pub(crate) can_scroll: fn(&NodeTree, NodeId, crate::widgets::internal::ScrollAction) -> bool,
    pub(crate) handle_scroll:
        fn(&mut NodeTree, NodeId, crate::widgets::internal::ScrollAction) -> bool,
    pub(crate) pointer_hit: fn(&HexAreaNode, Rect, u16, u16) -> Option<super::HexAreaPointerHit>,
    pub(crate) handle_click: HexAreaClickFn,
    pub(crate) handle_drag: fn(&NodeTree, u16, u16, NodeId, usize) -> bool,
    pub(crate) clear_selection: fn(&mut NodeTree, NodeId) -> bool,
    pub(crate) semantic_value: fn(&HexAreaNode) -> Option<crate::automation::SemanticValue>,
}

pub(super) static HEX_AREA_DISPATCH: HexAreaDispatch = HexAreaDispatch {
    measure: super::layout::measure_hex_area,
    reconcile: super::reconcile::reconcile_hex_area,
    paint: crate::render::renderers::hex_area::render_hex_area_node,
    handle_key: crate::app::input::handlers::hex_area::handle_key,
    can_scroll: crate::app::input::handlers::hex_area::can_scroll,
    handle_scroll: crate::app::input::handlers::hex_area::handle_scroll,
    pointer_hit: hex_area_pointer_hit_node,
    handle_click: handle_hex_area_click_node,
    handle_drag: crate::app::input::drag::handle_hex_area_drag,
    clear_selection: clear_hex_area_selection_node,
    semantic_value: hex_area_semantic_value,
};

#[derive(Clone)]
pub struct HexAreaNode {
    pub(crate) dispatch: &'static HexAreaDispatch,
    pub bytes: HexBuffer,
    pub history_bytes: usize,
    pub on_delta: Option<Callback<HexAreaDeltaEvent>>,
    pub cursor: usize,
    pub anchor: Option<usize>,
    pub read_only: bool,
    pub bytes_per_row: u16,
    pub show_ascii: bool,
    pub show_offsets: bool,
    pub uppercase_hex: bool,
    pub scroll_offset: Option<usize>,
    pub style: Style,
    pub hover_style: StyleSlot,
    pub focus_style: StyleSlot,
    pub focus_content_style: Style,
    pub selection_style: StyleSlot,
    pub cursor_style: Style,
    pub pending_edit_style: Style,
    pub border: bool,
    pub border_style: BorderStyle,
    pub padding: Padding,
    pub disabled: bool,
    pub disabled_style: Style,
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
    pub on_cursor_change: Option<Callback<HexAreaCursorEvent>>,
    pub on_change: Option<Callback<HexAreaChangeEvent>>,
    pub on_edit: Option<Callback<HexAreaEditEvent>>,
    pub on_scroll: Option<Callback<ScrollEvent>>,
    pub pending_high_nibble: Option<u8>,
    pub on_key: Option<KeyHandler>,
}

impl HexAreaNode {
    pub(crate) fn pointer_hit(
        &self,
        rect: crate::Rect,
        x: u16,
        y: u16,
    ) -> Option<super::HexAreaPointerHit> {
        super::pointer_hit(
            rect,
            super::HexAreaPointerHitArgs {
                bytes_len: self.bytes.len(),
                cursor: self.cursor,
                bytes_per_row: self.bytes_per_row,
                show_offsets: self.show_offsets,
                show_ascii: self.show_ascii,
                scroll_offset: self.scroll_offset,
                border: self.border,
                padding: self.padding,
            },
            x,
            y,
        )
    }

    pub(crate) fn editable(&self) -> bool {
        !self.read_only && (self.on_delta.is_some() || self.on_change.is_some())
    }
}

fn hex_area_pointer_hit_node(
    hex: &HexAreaNode,
    rect: Rect,
    x: u16,
    y: u16,
) -> Option<super::HexAreaPointerHit> {
    hex.pointer_hit(rect, x, y)
}

fn handle_hex_area_click_node(
    tree: &mut NodeTree,
    hit: NodeId,
    mouse: crate::core::event::MouseEvent,
    x: u16,
    y: u16,
    hex_pending_edit: &mut std::collections::HashMap<
        NodeId,
        crate::app::interaction_state::HexPendingEdit,
    >,
) -> Option<crate::app::input::drag::HexAreaDrag> {
    let rect = tree.node(hit).rect;
    let (dispatch, on_cursor_change, old_anchor, old_cursor, new_cursor, new_anchor) = {
        let NodeKind::HexArea(hex) = &tree.node(hit).kind else {
            return None;
        };
        let hit_info = hex.pointer_hit(rect, x, y)?;
        let old_cursor = if hex.bytes.is_empty() {
            0
        } else {
            hex.cursor.min(hex.bytes.len().saturating_sub(1))
        };
        let new_cursor = hit_info.index;
        let new_anchor = if mouse.mods.shift {
            hex.anchor.or(Some(old_cursor))
        } else {
            None
        };
        (
            hex.dispatch,
            hex.on_cursor_change.clone(),
            hex.anchor,
            old_cursor,
            new_cursor,
            new_anchor,
        )
    };

    let anchor_for_drag = new_anchor.unwrap_or(new_cursor);
    hex_pending_edit.remove(&hit);
    if let NodeKind::HexArea(hex_node) = &mut tree.node_mut(hit).kind {
        hex_node.pending_high_nibble = None;
    }

    if let Some(cb) = on_cursor_change.as_ref()
        && (new_cursor != old_cursor || new_anchor != old_anchor)
    {
        cb.emit(HexAreaCursorEvent {
            cursor: new_cursor,
            anchor: new_anchor,
        });
    }

    Some(crate::app::input::drag::HexAreaDrag {
        dispatch,
        id: hit,
        anchor: anchor_for_drag,
    })
}

fn clear_hex_area_selection_node(tree: &mut NodeTree, id: NodeId) -> bool {
    let clear_hex_area = match &tree.node(id).kind {
        NodeKind::HexArea(hex_area)
            if hex_area
                .anchor
                .is_some_and(|anchor| anchor != hex_area.cursor) =>
        {
            Some((hex_area.on_cursor_change.clone(), hex_area.cursor))
        }
        _ => None,
    };

    let Some((on_cursor_change, cursor)) = clear_hex_area else {
        return false;
    };

    if let Some(cb) = on_cursor_change {
        cb.emit(HexAreaCursorEvent {
            cursor,
            anchor: None,
        });
    } else if let NodeKind::HexArea(node) = &mut tree.node_mut(id).kind {
        node.anchor = None;
    }
    true
}

fn hex_area_semantic_value(hex: &HexAreaNode) -> Option<crate::automation::SemanticValue> {
    let len = hex.bytes.len();
    let mut summary = format!("{len} bytes");
    if len > 0 {
        summary.push_str(&format!(", offset {}", hex.cursor));
        if let Some(anchor) = hex.anchor {
            summary.push_str(&format!(", {} selected", anchor.abs_diff(hex.cursor) + 1));
        }
    }
    Some(crate::automation::SemanticValue::public(summary))
}

impl WidgetNode for HexAreaNode {
    fn primary_hit_test_refinement(&self, _x: i16, _y: i16, _rect: Rect) -> Option<bool> {
        (!self.disabled && self.on_cursor_change.is_some()).then_some(true)
    }

    fn hit_test_refinement(&self, _x: i16, _y: i16, _rect: Rect) -> Option<bool> {
        // Selection and scrolling can target the area without keyboard focus.
        // Only pointer_hit can tell whether a particular cell represents a byte.
        (!self.disabled && (self.on_cursor_change.is_some() || self.on_scroll.is_some()))
            .then_some(true)
    }

    fn is_disabled(&self) -> bool {
        self.disabled
    }
    fn is_focusable(&self) -> bool {
        self.focusable
    }

    fn is_tab_stop(&self) -> bool {
        self.focusable && self.tab_stop
    }

    fn on_focus_callback(&self) -> Option<&Callback<()>> {
        self.on_focus.as_ref()
    }

    fn on_blur_callback(&self) -> Option<&Callback<()>> {
        self.on_blur.as_ref()
    }

    fn is_hoverable(&self) -> bool {
        !self.disabled && self.hover_style.has_explicit_style()
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        !self.disabled && self.hover_style.resolves_non_empty(theme, ThemeRole::Hover)
    }
}

impl From<HexArea> for HexAreaNode {
    fn from(value: HexArea) -> Self {
        Self {
            dispatch: value.dispatch,
            bytes: value.bytes,
            history_bytes: value.history_bytes,
            on_delta: value.on_delta,
            cursor: value.cursor,
            anchor: value.anchor,
            read_only: value.read_only,
            bytes_per_row: value.bytes_per_row.max(1),
            show_ascii: value.show_ascii,
            show_offsets: value.show_offsets,
            uppercase_hex: value.uppercase_hex,
            scroll_offset: value.scroll_offset,
            style: value.style,
            hover_style: value.hover_style,
            focus_style: value.focus_style,
            focus_content_style: value.focus_content_style,
            selection_style: value.selection_style,
            cursor_style: value.cursor_style,
            pending_edit_style: value.pending_edit_style,
            border: value.border,
            border_style: value.border_style,
            padding: value.padding,
            disabled: value.disabled,
            disabled_style: value.disabled_style,
            focusable: value.focusable,
            tab_stop: value.tab_stop,
            on_focus: value.on_focus,
            on_blur: value.on_blur,
            on_cursor_change: value.on_cursor_change,
            on_change: value.on_change,
            on_edit: value.on_edit,
            on_scroll: value.on_scroll,
            pending_high_nibble: None,
            on_key: value.on_key,
        }
    }
}

impl From<HexAreaNode> for NodeKind {
    fn from(value: HexAreaNode) -> Self {
        NodeKind::HexArea(Box::new(value))
    }
}
