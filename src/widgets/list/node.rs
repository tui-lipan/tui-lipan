use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::event::MouseEvent;
use crate::core::node::{Node, NodeId, NodeTree, SecondaryPress};
use crate::core::node::{ScrollbarZone, ScrollbarZonesParams, WidgetNode, compute_scrollbar_zones};
use crate::render::tree::{RenderOffset, RenderState};
use crate::style::{
    BorderStyle, Padding, Rect, ScrollbarVariant, Style, StyleSlot, Theme, ThemeRole,
};
use crate::widgets::list::{ListEvent, ListHoverEvent, ListRows, ListSymbolPosition};

/// Layout and paint entry points for `List`.
///
/// Shared dispatchers call through this table so the linker can drop the list
/// implementation from apps that never construct a `List`.
pub(crate) struct ListDispatch {
    pub(crate) measure: fn(&super::List, Option<u16>) -> (u16, u16),
    pub(crate) reconcile: fn(&mut NodeTree, NodeId, &super::List, Rect) -> NodeId,
    pub(crate) paint: fn(
        &mut RenderState<'_, '_, '_>,
        &Node,
        &ListNode,
        Rect,
        crate::render::layout::Rect,
        Option<Rect>,
        RenderOffset,
    ),
    pub(crate) paint_content_only: fn(
        &mut RenderState<'_, '_, '_>,
        NodeId,
        &Node,
        &ListNode,
        Rect,
        crate::render::layout::Rect,
        usize,
    ),
}

/// Every list shares one table, so it never distinguishes two `List` values.
impl PartialEq for ListDispatch {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

pub(super) static LIST_DISPATCH: ListDispatch = ListDispatch {
    measure: super::layout::measure_list_constrained,
    reconcile: super::reconcile::reconcile_list,
    paint: crate::render::renderers::list::render_list_node,
    paint_content_only: crate::render::renderers::list::render_list_content_only,
};

/// A realized list node.
#[derive(Clone)]
pub struct ListNode {
    pub(crate) dispatch: &'static ListDispatch,
    pub(crate) composed_row: Option<super::ComposedTextRow>,
    pub(crate) items: super::ListItems,
    pub selected: Option<usize>,
    pub scroll_keys: crate::widgets::ScrollKeymap,
    pub scroll_wheel: bool,
    /// Computed scroll offset (top visible index).
    pub offset: usize,
    /// Optional scroll offset override for scrollbar drags.
    pub scroll_override: Option<usize>,
    pub style: Style,
    pub hover_style: StyleSlot,
    pub item_hover_style: StyleSlot,
    pub active_style: StyleSlot,
    pub selection_style: StyleSlot,
    pub unfocused_selection_style: StyleSlot,
    pub active_symbol: Option<Arc<str>>,
    pub active_symbol_position: ListSymbolPosition,
    pub active_symbol_style: Option<Style>,
    pub selection_symbol: Option<Arc<str>>,
    pub selection_symbol_right: Option<Arc<str>>,
    pub selection_symbol_style: Option<Style>,
    pub unfocused_selection_symbol_style: Option<Style>,
    pub unselected_symbol: Option<Arc<str>>,
    pub symbol_column: bool,
    pub gutter_gap: u16,
    pub gutter_for_non_selectable: bool,
    pub selection_full_width: bool,
    pub item_horizontal_padding: Padding,
    pub header_horizontal_padding: Padding,
    pub border: bool,
    pub border_style: BorderStyle,
    pub(crate) border_color: super::ListBorderColor,
    pub title: Option<Arc<str>>,
    pub title_style: Style,
    pub padding: Padding,
    pub scrollbar: bool,
    pub scrollbar_variant: ScrollbarVariant,
    pub scrollbar_gap: u16,
    pub scrollbar_thumb: Option<char>,
    pub scrollbar_thumb_style: Option<Style>,
    pub scrollbar_thumb_focus_style: Option<Style>,
    pub scrollbar_track_style: Option<Style>,
    pub show_scroll_indicators: bool,
    pub scroll_indicator_style: Style,
    pub top_indicator: bool,
    pub bottom_indicator: bool,
    pub bottom_count: usize,
    pub disabled: bool,
    pub disabled_style: Style,
    pub empty_text: Option<Arc<str>>,
    pub empty_text_style: Style,
    pub empty_text_padding: Padding,
    pub on_select: Option<Callback<ListEvent>>,
    pub on_item_click: Option<Callback<ListEvent>>,
    pub on_activate: Option<Callback<ListEvent>>,
    pub on_ctrl_activate: Option<Callback<ListEvent>>,
    pub on_context_menu: Option<Callback<(ListEvent, MouseEvent)>>,
    pub host_drag: Option<crate::dnd::HostDragItems>,
    pub on_click: Option<Callback<MouseEvent>>,
    pub activate_on_click: bool,
    pub on_scroll_to: Option<Callback<usize>>,
    pub on_key: Option<KeyHandler>,
    pub focusable: bool,
    pub tab_stop: bool,
    pub navigation_wrap: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
    pub on_hover: Option<Callback<ListHoverEvent>>,
}

impl ListNode {
    /// Smallest requested animation interval among animated per-row effects, if any.
    pub(crate) fn animated_effect_interval(&self) -> Option<std::time::Duration> {
        if !self.items.facts().effects {
            return None;
        }
        crate::style::effects_animation_interval(
            self.items.iter().flat_map(|item| item.effects.iter()),
        )
    }

    fn context_menu_item_at(&self, press: SecondaryPress) -> Option<usize> {
        self.item_at(
            press.mouse.x as i16,
            press.mouse.y as i16,
            self.content_rect(press.rect, press.parent_border_x),
        )
    }

    pub(crate) fn content_rect(&self, rect: Rect, parent_border_x: Option<i16>) -> Rect {
        crate::utils::scrollbar::vertical_scrollbar_content_rect(
            rect.inner(self.border, self.padding),
            self.scrollbar,
            self.border,
            self.scrollbar_variant,
            self.scrollbar_gap,
            parent_border_x.is_some(),
        )
    }

    pub(crate) fn item_at(&self, x: i16, y: i16, inner: Rect) -> Option<usize> {
        self.row_at(x, y, inner)
            .filter(|index| self.items[*index].is_selectable())
    }

    /// The row under a point, selectable or not.
    pub(crate) fn row_at(&self, x: i16, y: i16, inner: Rect) -> Option<usize> {
        if self.disabled {
            return None;
        }
        if !inner.contains(x, y) {
            return None;
        }
        let (start, end, top, bottom) = super::utils::calc_list_window_for_items_with_indicators(
            self.offset,
            &self.items,
            inner.h as usize,
            self.show_scroll_indicators,
        );
        let row = usize::try_from(y - inner.y).ok()?;
        if bottom && row + 1 == inner.h as usize {
            return None;
        }
        let row = row.checked_sub(usize::from(top))?;
        super::utils::item_index_at_visual_line(&self.items, start, row, end.saturating_sub(start))
    }

    /// Screen-space rectangle of `index` spanning the list's outer width, or `None` when
    /// `index` is scrolled out of the visible viewport.
    pub(crate) fn visible_item_rect(&self, rect: Rect, index: usize) -> Option<Rect> {
        if index >= self.items.len() {
            return None;
        }
        let inner = rect.inner(self.border, self.padding);
        if inner.h == 0 || rect.w == 0 {
            return None;
        }
        let (start, end, top, _bottom) = super::utils::calc_list_window_for_items_with_indicators(
            self.offset,
            &self.items,
            inner.h as usize,
            self.show_scroll_indicators,
        );
        if index < start || index >= end {
            return None;
        }
        let mut rel_y = usize::from(top);
        for item in self.items.iter_from(start).take(index - start) {
            rel_y = rel_y.saturating_add(super::utils::list_item_height(item));
        }
        if rel_y >= inner.h as usize {
            return None;
        }
        let h = super::utils::list_item_height(&self.items[index]).min(u16::MAX as usize) as u16;
        Some(Rect {
            x: rect.x,
            y: inner.y.saturating_add(rel_y.min(i16::MAX as usize) as i16),
            w: rect.w,
            h: h.min(inner.h.saturating_sub(rel_y as u16)),
        })
    }
}

impl WidgetNode for ListNode {
    fn host_drag_at(
        &self,
        x: i16,
        y: i16,
        rect: Rect,
        parent_border_x: Option<i16>,
    ) -> Option<crate::dnd::HostDrag> {
        let items = self.host_drag.as_ref()?;
        let index = self.item_at(x, y, self.content_rect(rect, parent_border_x))?;
        items.offer(index)
    }

    fn offers_host_drag(&self) -> bool {
        self.host_drag.is_some()
    }

    fn secondary_hit_test_refinement(&self, press: SecondaryPress) -> Option<bool> {
        Some(self.context_menu_item_at(press).is_some())
    }

    fn has_secondary_click(
        &self,
        button: crate::core::event::MouseButton,
        _mods: crate::core::event::KeyMods,
    ) -> bool {
        button == crate::core::event::MouseButton::Right
            && !self.disabled
            && self.on_context_menu.is_some()
    }

    fn dispatch_context_menu(&self, press: SecondaryPress) -> bool {
        crate::widgets::context_menu::emit_context_menu(
            self.on_context_menu.as_ref(),
            press.mouse,
            || {
                self.context_menu_item_at(press)
                    .map(|index| ListEvent::click(index, press.mouse.mods, 1))
            },
        )
    }

    fn interactive_pointer_shape_at(
        &self,
        x: i16,
        y: i16,
        rect: crate::Rect,
    ) -> Option<crate::PointerShape> {
        if self.disabled
            || !(self.on_select.is_some()
                || self.on_activate.is_some()
                || self.on_click.is_some()
                || self.on_item_click.is_some()
                || self.on_ctrl_activate.is_some())
        {
            return None;
        }
        let index = self.item_at(x, y, rect.inner(self.border, self.padding))?;
        self.items[index].is_selectable().then(|| {
            self.items[index]
                .pointer_shape
                .unwrap_or(crate::PointerShape::Pointer)
        })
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

    fn has_on_click(&self) -> bool {
        !self.disabled
            && (self.on_click.is_some()
                || self.on_select.is_some()
                || self.on_item_click.is_some()
                || self.on_activate.is_some()
                || self.on_ctrl_activate.is_some()
                || self.on_scroll_to.is_some()
                || self.scrollbar
                || self.show_scroll_indicators
                || self.scroll_wheel)
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        // Only hoverable if explicitly styled for hover, or has an on_click handler.
        // Having on_select/on_scroll_to does not make the widget hoverable since there's
        // no visual feedback for those interactions.
        !self.disabled
            && self.composed_row.is_none()
            && (self.on_click.is_some()
                || self.on_hover.is_some()
                || self.hover_style.resolves_non_empty(theme, ThemeRole::Hover)
                || self
                    .item_hover_style
                    .resolves_non_empty(theme, ThemeRole::ItemHover))
    }

    fn scrollbar_zones(
        &self,
        id: crate::core::node::NodeId,
        rect: Rect,
        parent_border_x: Option<i16>,
        _parent_border_y: Option<i16>,
    ) -> Vec<ScrollbarZone> {
        if !self.scrollbar || self.disabled {
            return Vec::new();
        }

        let inner = rect.inner(self.border, self.padding);
        if inner.w == 0 || inner.h == 0 {
            return Vec::new();
        }

        compute_scrollbar_zones(ScrollbarZonesParams {
            id,
            rect,
            inner,
            border: self.border,
            scrollbar: self.scrollbar,
            scrollbar_variant: self.scrollbar_variant,
            scrollbar_gap: self.scrollbar_gap,
            h_scrollbar: false,
            h_scrollbar_variant: ScrollbarVariant::default(),
            content_x: inner.x,
            content_width: inner.w,
            max_content_width: 0,
            wrap: false,
            parent_border_x,
            parent_border_y: None,
        })
    }
}
