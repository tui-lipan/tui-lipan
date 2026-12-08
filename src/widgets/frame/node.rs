use crate::callback::Callback;
use crate::core::node::WidgetNode;
use crate::style::{
    Align, BorderEdges, BorderStyle, Edge, Length, Padding, Rect, RichText, Style, StyleSlot,
    Theme, ThemeRole,
};
use crate::widgets::frame::{
    DecorationPlacement, EdgeDecoration, FrameJoinOverlap, TabEdge, compute_frame_geometry,
    frame_label_click_at, frame_label_hover_target_at,
};
use crate::widgets::{BorderMergeMode, FocusScope, TabVariant, TabsEvent};

/// Rarely-used focus/hover style overrides for [`FrameNode`].
///
/// Boxed behind `Option<Box<…>>` to avoid paying ~500+ bytes per frame when
/// no style overrides are configured (the common case).
#[derive(Clone, Default)]
pub struct FrameStyleOverrides {
    /// Style for the inner content area (distinct from border).
    pub inner_style: Option<Style>,
    /// Style applied when the frame or its children have focus.
    pub focus_style: Option<StyleSlot>,
    /// Style applied when the frame is hovered.
    pub hover_style: Option<StyleSlot>,
    /// Border style applied when focused.
    pub focus_border_style: Option<BorderStyle>,
    /// Style applied to the active tab when the frame is focused.
    pub focus_active_tab_style: Option<Style>,
    /// Style applied to inactive tabs when the frame is focused.
    pub focus_inactive_tab_style: Option<Style>,
}

/// Runtime state for a frame node.
#[derive(Clone)]
pub struct FrameNode {
    /// Labels rendered in the top border.
    pub header: Box<crate::widgets::frame::BorderLabels>,
    /// Labels rendered in the bottom border.
    pub footer: Box<crate::widgets::frame::BorderLabels>,
    /// Tab titles rendered on the border line named by `tab_edge`.
    pub tab_titles: Vec<RichText>,
    /// Active tab index for border tabs.
    pub active_tab: usize,
    /// Active tab style.
    pub active_tab_style: Style,
    /// Inactive tab style.
    pub inactive_tab_style: Style,
    /// Border tab variant.
    pub tab_variant: TabVariant,
    /// Which border line the tab strip is drawn on.
    /// Default: `TabEdge::Top`.
    pub tab_edge: TabEdge,
    /// Callback fired when a border tab is clicked.
    pub on_tab_change: Option<Callback<TabsEvent>>,
    /// Padding inside the border.
    /// Default: `Padding::default()`.
    pub padding: Padding,
    /// Edge decorations.
    pub decorations: Vec<EdgeDecoration>,
    /// Whether to render the border.
    pub border: bool,
    /// Border style.
    /// Default: `BorderStyle::Plain`.
    pub border_style: BorderStyle,
    /// Border edge geometry.
    /// Default: `BorderEdges::All`.
    pub border_edges: BorderEdges,
    /// Merge strategy for overlapping border symbols.
    pub border_merge_mode: BorderMergeMode,
    /// Optional horizontal RGB ramp for the frame's border glyphs.
    pub border_gradient: Option<crate::ColorGradient>,
    /// Join borders with neighboring frames when edges touch.
    pub join_frame: bool,
    /// Base style (border + background).
    pub style: Style,
    /// Optional width override.
    /// Default: `Length::Flex(1)`.
    pub width: Length,
    /// Optional height override.
    /// Default: `Length::Flex(1)`.
    pub height: Length,
    /// Optional height override when not focused.
    pub unfocused_height: Option<Length>,
    /// Minimum height when focused (includes borders).
    pub focus_min_height: Option<u16>,
    /// Compact single-line rendering mode.
    pub compact: bool,
    /// Allow the frame to collapse when space is constrained.
    pub collapsible: bool,
    pub has_header: bool,
    /// Explicitly control focusability.
    pub focusable: bool,
    /// Focus traversal behavior for this subtree.
    pub focus_scope: FocusScope,
    /// Alignment of child content within the frame's inner area.
    /// Default: `Align::Start`.
    pub child_align: Align,
    /// Boxed focus/hover style overrides (None when no overrides are set).
    pub style_overrides: Option<Box<FrameStyleOverrides>>,
    /// Join overlap computed during reconciliation so hit-testing matches rendered seams.
    pub(crate) join_overlap: FrameJoinOverlap,
}

impl FrameNode {
    pub fn has_border(&self) -> bool {
        self.border
    }

    /// Padding consumed by the currently rendered border edges.
    pub fn border_padding(&self) -> Padding {
        if self.has_border() {
            self.border_edges.padding()
        } else {
            Padding::default()
        }
    }

    /// Access the inner content style override.
    pub fn inner_style(&self) -> Option<Style> {
        self.style_overrides.as_ref()?.inner_style
    }

    /// Access the focused frame style override.
    pub fn focus_style(&self) -> Option<Style> {
        match self.style_overrides.as_ref()?.focus_style? {
            StyleSlot::Inherit => Some(Style::default()),
            StyleSlot::Extend(style) | StyleSlot::Replace(style) => Some(style),
        }
    }

    /// Access the hover style override.
    pub fn hover_style(&self) -> Option<Style> {
        match self.style_overrides.as_ref()?.hover_style? {
            StyleSlot::Inherit => Some(Style::default()),
            StyleSlot::Extend(style) | StyleSlot::Replace(style) => Some(style),
        }
    }

    /// Access the focused border style override.
    pub fn focus_border_style(&self) -> Option<BorderStyle> {
        self.style_overrides.as_ref()?.focus_border_style
    }

    /// Access the focused active tab style override.
    pub fn focus_active_tab_style(&self) -> Option<Style> {
        self.style_overrides.as_ref()?.focus_active_tab_style
    }

    /// Access the focused inactive tab style override.
    pub fn focus_inactive_tab_style(&self) -> Option<Style> {
        self.style_overrides.as_ref()?.focus_inactive_tab_style
    }

    pub(crate) fn has_clickable_labels(&self) -> bool {
        self.header.has_on_click() || self.footer.has_on_click()
    }

    pub(crate) fn has_hoverable_labels(&self) -> bool {
        self.header.has_hover_style() || self.footer.has_hover_style()
    }

    pub(crate) fn has_interactive_labels(&self) -> bool {
        self.header.has_interactive_labels() || self.footer.has_interactive_labels()
    }

    fn has_frame_hover_style_for_theme(&self, theme: &Theme) -> bool {
        self.style_overrides
            .as_ref()
            .and_then(|overrides| overrides.hover_style.as_ref())
            .is_some_and(|slot| {
                matches!(slot, StyleSlot::Inherit)
                    || slot.resolves_non_empty(theme, ThemeRole::Hover)
            })
    }

    fn is_on_border(&self, x: i16, y: i16, rect: Rect) -> bool {
        if !self.has_border() {
            return false;
        }
        let fr = compute_frame_geometry(self, rect, self.join_overlap, true).frame_rect;
        if fr.w == 0 || fr.h == 0 {
            return false;
        }
        let left =
            fr.x.saturating_sub(i16::from(self.join_frame && self.join_overlap.left));
        let top =
            fr.y.saturating_sub(i16::from(self.join_frame && self.join_overlap.top));
        let right = fr.x.saturating_add(fr.w as i16).saturating_sub(1);
        let bottom = fr.y.saturating_add(fr.h as i16).saturating_sub(1);

        let on_left = self.border_edges.has_left() && x == left && y >= top && y <= bottom;
        let on_right = self.border_edges.has_right() && x == right && y >= top && y <= bottom;
        let on_top = self.border_edges.has_top() && y == top && x >= left && x <= right;
        let on_bottom = self.border_edges.has_bottom() && y == bottom && x >= left && x <= right;
        on_left || on_right || on_top || on_bottom
    }

    fn is_on_tab_row(&self, x: i16, y: i16, rect: Rect) -> bool {
        if !self.has_border() || self.tab_titles.is_empty() {
            return false;
        }
        let fr = compute_frame_geometry(self, rect, self.join_overlap, true).frame_rect;
        if fr.w == 0 || fr.h == 0 {
            return false;
        }
        let is_compact = self.compact || fr.h == 1 || (self.collapsible && fr.h < 3);
        if self.has_header && matches!(self.tab_edge, TabEdge::Top) {
            return false;
        }
        let left = if is_compact {
            fr.x
        } else {
            fr.x.saturating_sub(i16::from(self.join_frame && self.join_overlap.left))
        };
        let top = if is_compact {
            fr.y
        } else {
            fr.y.saturating_sub(i16::from(self.join_frame && self.join_overlap.top))
        };
        let right = fr.x.saturating_add(fr.w as i16).saturating_sub(1);
        let tab_row = if is_compact || matches!(self.tab_edge, TabEdge::Top) {
            top
        } else {
            fr.y.saturating_add(fr.h as i16).saturating_sub(1)
        };
        y == tab_row && x >= left && x <= right
    }

    pub(crate) fn has_clickable_chrome_at(&self, rect: Rect, x: i16, y: i16) -> bool {
        frame_label_click_at(self, rect, x, y).is_some()
            || (self.on_tab_change.is_some() && self.is_on_tab_row(x, y, rect))
    }

    fn has_focus_chrome(&self) -> bool {
        self.focus_min_height.is_some()
            || self.header.focus_style.is_some()
            || self.footer.focus_style.is_some()
            || self.style_overrides.as_ref().is_some_and(|overrides| {
                overrides
                    .focus_style
                    .is_some_and(|s| !matches!(s, StyleSlot::Inherit))
                    || overrides.focus_border_style.is_some()
                    || overrides
                        .focus_active_tab_style
                        .is_some_and(|s| !s.is_empty())
                    || overrides
                        .focus_inactive_tab_style
                        .is_some_and(|s| !s.is_empty())
            })
    }

    /// Get or initialize the style overrides box.
    pub fn overrides_mut(&mut self) -> &mut FrameStyleOverrides {
        self.style_overrides.get_or_insert_with(Default::default)
    }

    pub fn decoration_outside_padding(&self) -> Padding {
        let mut pad = Padding::default();
        for decoration in &self.decorations {
            if decoration.placement != crate::widgets::frame::DecorationPlacement::Outside {
                continue;
            }
            match decoration.edge {
                Edge::Left => pad.left = pad.left.saturating_add(decoration.thickness),
                Edge::Right => pad.right = pad.right.saturating_add(decoration.thickness),
                Edge::Top => pad.top = pad.top.saturating_add(decoration.thickness),
                Edge::Bottom => pad.bottom = pad.bottom.saturating_add(decoration.thickness),
            }
        }
        pad
    }

    /// Space to reserve inside the frame so [`DecorationPlacement::Border`] bands are not
    /// covered by child widgets when the frame has no drawn border.
    ///
    /// With `border: true`, the content rect is already inset like a border; Border-placement
    /// decorations align with that edge. With `border: false`, the same decorations still
    /// occupy cells on `body_rect` and must shrink the laid-out content area to match paint.
    pub fn decoration_border_content_inset(&self) -> Padding {
        if self.has_border() {
            return Padding::default();
        }
        let mut pad = Padding::default();
        for decoration in &self.decorations {
            if decoration.placement != DecorationPlacement::Border {
                continue;
            }
            let t = decoration.thickness;
            match decoration.edge {
                Edge::Left => pad.left = pad.left.saturating_add(t),
                Edge::Right => pad.right = pad.right.saturating_add(t),
                Edge::Top => pad.top = pad.top.saturating_add(t),
                Edge::Bottom => pad.bottom = pad.bottom.saturating_add(t),
            }
        }
        pad
    }
}

impl WidgetNode for FrameNode {
    fn focus_scope(&self) -> FocusScope {
        self.focus_scope
    }

    fn is_focusable(&self) -> bool {
        self.focusable
    }

    fn has_on_click(&self) -> bool {
        self.on_tab_change.is_some() || self.has_clickable_labels()
    }

    fn is_hoverable(&self) -> bool {
        if self.has_on_click() || self.has_hoverable_labels() {
            return true;
        }
        self.hover_style().is_some_and(|s| !s.is_empty())
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        if self.has_on_click() || self.has_hoverable_labels() {
            return true;
        }
        self.has_frame_hover_style_for_theme(theme)
    }

    fn hover_affects_paint(&self, theme: &Theme) -> bool {
        self.has_hoverable_labels() || self.has_frame_hover_style_for_theme(theme)
    }

    fn interactive_pointer_shape_at(
        &self,
        x: i16,
        y: i16,
        rect: Rect,
    ) -> Option<crate::PointerShape> {
        frame_label_click_at(self, rect, x, y)
            .is_some()
            .then_some(crate::PointerShape::Pointer)
    }

    fn hit_test_refinement(&self, x: i16, y: i16, rect: Rect) -> Option<bool> {
        let on_border = self.is_on_border(x, y, rect);
        if self.focusable {
            if !rect.contains(x, y) {
                return Some(on_border);
            }
            return None;
        }

        if self.has_clickable_chrome_at(rect, x, y) {
            return Some(true);
        }

        if self.has_on_click() {
            return Some(on_border && self.has_focus_chrome());
        }

        if on_border && self.has_focus_chrome() {
            return Some(true);
        }

        None
    }

    fn hover_test_refinement(&self, x: i16, y: i16, rect: Rect) -> Option<bool> {
        let has_own_hover = self
            .style_overrides
            .as_ref()
            .and_then(|overrides| overrides.hover_style.as_ref())
            .is_some();
        if has_own_hover {
            if !rect.contains(x, y) {
                return Some(self.is_on_border(x, y, rect));
            }
            return None;
        }

        let on_label = frame_label_hover_target_at(self, rect, x, y).is_some();
        let on_tab_row = self.on_tab_change.is_some() && self.is_on_tab_row(x, y, rect);
        if on_label || on_tab_row {
            return Some(true);
        }
        if self.has_interactive_labels() || self.on_tab_change.is_some() {
            return Some(false);
        }

        None
    }
}

impl Default for FrameNode {
    fn default() -> Self {
        Self {
            header: Box::new(crate::widgets::frame::BorderLabels::default()),
            footer: Box::new(crate::widgets::frame::BorderLabels::default()),
            tab_titles: Vec::new(),
            active_tab: 0,
            active_tab_style: Style::default(),
            inactive_tab_style: Style::default(),
            tab_variant: TabVariant::default(),
            tab_edge: TabEdge::default(),
            on_tab_change: None,
            padding: Padding::default(),
            decorations: Vec::new(),
            border: true,
            border_style: BorderStyle::Plain,
            border_edges: BorderEdges::All,
            border_merge_mode: BorderMergeMode::Exact,
            border_gradient: None,
            join_frame: false,
            style: Style::default(),
            width: Length::Flex(1),
            height: Length::Flex(1),
            unfocused_height: None,
            focus_min_height: None,
            compact: false,
            collapsible: true,
            has_header: false,
            focusable: false,
            focus_scope: FocusScope::None,
            child_align: Align::Start,
            style_overrides: None,
            join_overlap: FrameJoinOverlap::default(),
        }
    }
}

// Backward compatibility alias if needed, but we are refactoring.
pub type FrameProps = FrameNode;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_focusable_frame_focus_chrome_is_hit_testable_on_border() {
        let mut frame = FrameNode {
            focusable: false,
            focus_min_height: Some(4),
            ..FrameNode::default()
        };
        frame.overrides_mut().focus_style = Some(StyleSlot::Replace(
            Style::new().fg(crate::style::Color::LightCyan),
        ));

        let rect = Rect {
            x: 2,
            y: 3,
            w: 10,
            h: 4,
        };

        assert_eq!(frame.hit_test_refinement(4, 3, rect), Some(true));
        assert_eq!(frame.hit_test_refinement(2, 5, rect), Some(true));
        assert_eq!(frame.hit_test_refinement(4, 5, rect), None);
    }

    #[test]
    fn inherited_frame_hover_slot_is_hoverable_even_before_theme_resolution() {
        let mut frame = FrameNode::default();
        frame.overrides_mut().hover_style = Some(StyleSlot::Inherit);

        assert!(frame.is_hoverable_for_theme(&Theme::default()));
    }
}
