use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::event::MouseEvent;
use crate::core::node::{Node, NodeId, NodeTree, SecondaryPress};
use crate::core::node::{ScrollbarZone, ScrollbarZonesParams, WidgetNode, compute_scrollbar_zones};
use crate::render::tree::{RenderOffset, RenderState};
use crate::style::{
    BorderStyle, Padding, Rect, ScrollbarVariant, Style, StyleSlot, Theme, ThemeRole,
};
use crate::widgets::{ColumnWidth, ScrollKeymap, Table, TableEvent, TableRow};

/// Selection callbacks always describe a loaded row, so a move onto a missing one waits for it.
#[derive(Clone, Debug)]
pub(crate) struct AwaitedRow {
    pub generation: usize,
    pub index: usize,
    /// Direction to continue in if the row turns out not to be selectable.
    pub forward: bool,
    pub column: Option<usize>,
    /// Selection to restore if the user scrolls elsewhere first.
    pub previous: Option<usize>,
}

/// Layout and paint entry points for `Table`, bound like
/// [`ListDispatch`](crate::widgets::list::node::ListDispatch).
pub(crate) struct TableDispatch {
    pub(crate) measure: fn(&Table) -> (u16, u16),
    pub(crate) reconcile: fn(&mut NodeTree, NodeId, &Table, Rect) -> NodeId,
    pub(crate) paint: fn(
        &mut RenderState<'_, '_, '_>,
        &Node,
        &TableNode,
        Rect,
        crate::render::layout::Rect,
        Option<Rect>,
        RenderOffset,
    ),
}

pub(super) static TABLE_DISPATCH: TableDispatch = TableDispatch {
    measure: super::layout::measure_table,
    reconcile: super::reconcile::reconcile_table,
    paint: crate::render::renderers::table::render_table_node,
};

/// A table node.
#[derive(Clone)]
pub struct TableNode {
    pub(crate) dispatch: &'static TableDispatch,
    pub(crate) grid: super::grid::Grid,
    pub(crate) rows: super::TableRows,
    pub(crate) on_load: Option<Callback<super::TablePageRequest>>,
    /// A row the user moved to that is still loading.
    pub(crate) awaiting: Option<AwaitedRow>,
    pub header: Option<TableRow>,
    pub widths: Vec<ColumnWidth>,
    /// Cached derived column widths when `widths` does not cover every column.
    /// `None` means `self.widths` is already complete and used directly without allocation.
    pub resolved_widths: Option<Vec<ColumnWidth>>,
    pub column_styles: Vec<Style>,
    pub row_styles: Vec<Style>,
    pub selected: Option<usize>,
    /// The index the application asked for, before input moved the selection.
    pub(crate) controlled: Option<usize>,
    pub column_spacing: u16,
    pub row_gap: u16,
    pub style: Style,
    pub hover_style: StyleSlot,
    pub item_hover_style: StyleSlot,
    pub alternating_row_style: Option<Style>,
    pub row_style_full_width: bool,
    pub selection_style: StyleSlot,
    pub selection_symbol: Option<Arc<str>>,
    pub selection_symbol_style: Option<Style>,
    pub unselected_symbol: Option<Arc<str>>,
    pub border: bool,
    pub border_style: BorderStyle,
    pub padding: Padding,
    pub scrollbar: bool,
    pub scrollbar_variant: ScrollbarVariant,
    pub scrollbar_gap: u16,
    pub scrollbar_thumb: Option<char>,
    pub scrollbar_thumb_style: Option<Style>,
    pub scrollbar_thumb_focus_style: Option<Style>,
    pub scrollbar_track_style: Option<Style>,
    pub scroll_keys: ScrollKeymap,
    pub scroll_wheel: bool,
    pub offset: usize,
    pub scroll_override: Option<usize>,
    pub show_scroll_indicators: bool,
    pub scroll_indicator_style: Style,
    pub top_indicator: bool,
    pub bottom_indicator: bool,
    pub bottom_count: usize,
    pub disabled: bool,
    pub disabled_style: Style,
    pub on_select: Option<Callback<TableEvent>>,
    pub on_activate: Option<Callback<TableEvent>>,
    pub on_click: Option<Callback<MouseEvent>>,
    pub on_context_menu: Option<Callback<(TableEvent, crate::core::event::MouseEvent)>>,
    pub on_scroll_to: Option<Callback<usize>>,
    pub on_key: Option<KeyHandler>,
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
    pub inspector: bool,
    pub inspector_key_style: Style,
    pub inspector_value_style: Style,
    pub inspector_section_style: Style,
    pub inspector_separator_style: Style,
    pub inspector_indent_size: u16,
    pub inspector_collapsed_symbol: Arc<str>,
    pub inspector_expanded_symbol: Arc<str>,
    pub inspector_separator_char: char,
}

impl TableNode {
    /// Smallest requested animation interval among animated per-row effects, if any.
    pub(crate) fn animated_effect_interval(&self) -> Option<std::time::Duration> {
        crate::style::effects_animation_interval(
            self.header
                .iter()
                .chain(self.rows.loaded().map(|(_, row)| row))
                .chain(self.rows.shown_placeholder())
                .flat_map(|row| row.effects.iter()),
        )
    }

    pub(crate) fn effective_widths(&self) -> &[ColumnWidth] {
        self.resolved_widths.as_deref().unwrap_or(&self.widths)
    }

    pub(crate) fn from_table_with_resolved_widths(
        mut value: Table,
        resolved_widths: Option<Vec<ColumnWidth>>,
    ) -> Self {
        let selected = value.grid.resolve(&value.rows, value.selected);
        Self {
            dispatch: value.dispatch,
            grid: value.grid,
            rows: value.rows,
            on_load: value.on_load,
            awaiting: None,
            header: value.header,
            widths: value.widths,
            resolved_widths,
            column_styles: value.column_styles,
            row_styles: value.row_styles,
            selected,
            controlled: value.selected,
            column_spacing: value.column_spacing,
            row_gap: value.row_gap,
            style: value.style,
            hover_style: value.hover_style,
            item_hover_style: value.item_hover_style,
            alternating_row_style: value.alternating_row_style,
            row_style_full_width: value.row_style_full_width,
            selection_style: value.selection_style,
            selection_symbol: value.selection_symbol,
            selection_symbol_style: value.selection_symbol_style,
            unselected_symbol: value.unselected_symbol,
            border: value.border,
            border_style: value.border_style,
            padding: value.padding,
            scrollbar: value.scrollbar,
            scrollbar_variant: value.scrollbar_config.variant,
            scrollbar_gap: value.scrollbar_config.gap,
            scrollbar_thumb: value.scrollbar_config.thumb,
            scrollbar_thumb_style: value.scrollbar_config.thumb_style,
            scrollbar_thumb_focus_style: value.scrollbar_config.thumb_focus_style,
            scrollbar_track_style: value.scrollbar_config.track_style,
            scroll_keys: value.scroll_keys,
            scroll_wheel: value.scroll_wheel,
            offset: 0,
            scroll_override: None,
            show_scroll_indicators: value.show_scroll_indicators,
            scroll_indicator_style: value.scroll_indicator_style,
            top_indicator: false,
            bottom_indicator: false,
            bottom_count: 0,
            disabled: value.disabled,
            disabled_style: value.disabled_style,
            on_select: value.on_select,
            on_activate: value.on_activate,
            on_click: value.on_click,
            on_context_menu: value.on_context_menu,
            on_scroll_to: value.on_scroll_to,
            on_key: value.on_key,
            focusable: value.focusable,
            tab_stop: value.tab_stop,
            on_focus: value.on_focus,
            on_blur: value.on_blur,
            inspector: value.inspector,
            inspector_key_style: value.inspector_key_style,
            inspector_value_style: value.inspector_value_style,
            inspector_section_style: value.inspector_section_style,
            inspector_separator_style: value.inspector_separator_style,
            inspector_indent_size: value.inspector_indent_size,
            inspector_collapsed_symbol: value.inspector_collapsed_symbol,
            inspector_expanded_symbol: value.inspector_expanded_symbol,
            inspector_separator_char: value.inspector_separator_char,
        }
    }

    fn context_menu_item_at(&self, press: SecondaryPress) -> Option<usize> {
        self.item_at(
            press.mouse.x as i16,
            press.mouse.y as i16,
            press.rect,
            press.parent_border_x,
        )
    }

    pub(crate) fn body_rect(&self, rect: Rect) -> Rect {
        let inner = rect.inner(self.border, self.padding);
        let header = super::table_header_reserved_height(
            self.header.as_ref(),
            self.rows.len(),
            self.row_gap,
        );
        Rect {
            y: inner.y.saturating_add_unsigned(header),
            h: inner.h.saturating_sub(header),
            ..inner
        }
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

    pub(crate) fn item_at(
        &self,
        x: i16,
        y: i16,
        rect: Rect,
        parent_border_x: Option<i16>,
    ) -> Option<usize> {
        let index = self.geometry(rect, parent_border_x).row_at(self, x, y)?;
        (self.rows.at(index).role == super::TableRowRole::Normal).then_some(index)
    }
}

impl WidgetNode for TableNode {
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
            && (self.on_context_menu.is_some() || self.grid.on_context_menu.is_some())
    }

    fn dispatch_context_menu(&self, press: SecondaryPress) -> bool {
        let Some(index) = self.context_menu_item_at(press) else {
            return false;
        };
        if let Some(cb) = &self.on_context_menu {
            cb.emit((TableEvent { index }, press.mouse));
        }
        if let Some(cb) = &self.grid.on_context_menu {
            let id = self.rows.at(index).id.clone();
            cb.emit((super::TableRowEvent { index, id }, press.mouse));
        }
        self.on_context_menu.is_some() || self.grid.on_context_menu.is_some()
    }

    fn interactive_pointer_shape_at(
        &self,
        x: i16,
        y: i16,
        rect: crate::Rect,
    ) -> Option<crate::PointerShape> {
        if self.disabled || !(self.can_interact() || self.on_click.is_some()) {
            return None;
        }
        let geometry = self.geometry(rect, None);
        if geometry.handle_at(self, x, y).is_some() {
            return Some(crate::PointerShape::EwResize);
        }
        if geometry.header.contains(x, y)
            && self.grid.on_header.is_some()
            && geometry.column_at(x).is_some()
        {
            return Some(crate::PointerShape::Pointer);
        }
        let index = geometry.row_at(self, x, y)?;
        (self.rows.at(index).role == super::TableRowRole::Normal
            && (self.can_select() || self.can_activate() || self.on_click.is_some()))
        .then_some(crate::PointerShape::Pointer)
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
                || self.can_interact()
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
            && (self.on_click.is_some()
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

        let scrollbar_inner = self.body_rect(rect);
        if scrollbar_inner.is_empty() {
            return Vec::new();
        }

        compute_scrollbar_zones(ScrollbarZonesParams {
            id,
            rect,
            inner: scrollbar_inner,
            border: self.border,
            scrollbar: self.scrollbar,
            scrollbar_variant: self.scrollbar_variant,
            scrollbar_gap: self.scrollbar_gap,
            h_scrollbar: false,
            h_scrollbar_variant: ScrollbarVariant::default(),
            content_x: scrollbar_inner.x,
            content_width: scrollbar_inner.w,
            max_content_width: 0,
            wrap: false,
            parent_border_x,
            parent_border_y: None,
        })
    }
}

impl From<Table> for TableNode {
    fn from(value: Table) -> Self {
        let resolved_widths = super::layout::derived_table_widths(&value);
        Self::from_table_with_resolved_widths(value, resolved_widths)
    }
}

#[cfg(test)]
mod tests {
    use crate::core::node::{NodeId, WidgetNode};
    use crate::style::Rect;
    use crate::widgets::{Table, TableRow};

    #[test]
    fn scrollbar_zone_starts_after_header_gap() {
        let node = super::TableNode::from(
            Table::new()
                .header(["H"])
                .rows([TableRow::new(["A"]), TableRow::new(["B"])])
                .row_gap(2)
                .scrollbar(true),
        );

        let zones = node.scrollbar_zones(
            NodeId::default(),
            Rect {
                x: 0,
                y: 0,
                w: 10,
                h: 8,
            },
            None,
            None,
        );

        assert_eq!(zones.len(), 1);
        assert_eq!(zones[0].rect.y, 3);
        assert_eq!(zones[0].rect.h, 5);
    }
}
