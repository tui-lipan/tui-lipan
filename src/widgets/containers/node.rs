use std::rc::Rc;
use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use crate::callback::Callback;
use crate::core::element::Key;
use crate::core::node::WidgetNode;
use crate::style::{Rect, RichText, Style, StyleSlot};
use crate::widgets::internal::StackProps;
use crate::widgets::{FocusScope, TabVariant, TabsEvent};

#[derive(Clone, Debug)]
pub struct StackLayoutCache {
    pub bounds: Rect,
    pub layout_hash: u64,
    pub child_rects: Rc<Vec<Rect>>,
}

/// Node for VStack and HStack.
#[derive(Clone)]
pub struct StackNode {
    pub props: StackProps,
    pub tab_titles: Vec<RichText>,
    pub active_tab: usize,
    pub on_tab_change: Option<Callback<TabsEvent>>,
    pub active_tab_style: StyleSlot,
    pub inactive_tab_style: Style,
    pub tab_variant: TabVariant,
    pub title_prefix: Option<Arc<str>>,
    pub layout_cache: Option<StackLayoutCache>,
    /// Children retained past removal so they can finish an
    /// [`Animated::auto_exit`](crate::widgets::Animated::auto_exit) collapse.
    pub exiting: Vec<super::exit_retention::ExitingChild>,
    /// Key of the last child that held real focus within this stack.
    /// Persists across frames; drives sticky accordion expansion automatically.
    pub last_focused_key: Option<Key>,
}

impl StackNode {
    /// The row of the top border the tabs are drawn in, after any title prefix and the border cell
    /// that follows it.
    fn border_tab_strip(&self, rect: Rect) -> Option<Rect> {
        if !self.props.border || self.tab_titles.is_empty() {
            return None;
        }
        let prefix = self.title_prefix.as_deref().map_or(0, |prefix| {
            u16::try_from(UnicodeWidthStr::width(prefix))
                .unwrap_or(u16::MAX)
                .saturating_add(1)
        });
        let width = rect.w.saturating_sub(2).saturating_sub(prefix);
        (width > 0).then(|| Rect {
            x: rect
                .x
                .saturating_add(1)
                .saturating_add(i16::try_from(prefix).unwrap_or(i16::MAX)),
            y: rect.y,
            w: width,
            h: rect.h.min(1),
        })
    }

    /// The border tab drawn at `(x, y)`.
    pub(crate) fn border_tab_at(&self, rect: Rect, x: i16, y: i16) -> Option<usize> {
        let strip = self
            .border_tab_strip(rect)
            .filter(|strip| strip.contains(x, y))?;
        super::VStack::border_index_at_col(
            &self.tab_titles,
            self.active_tab.min(self.tab_titles.len() - 1),
            self.tab_variant,
            usize::try_from(i32::from(x) - i32::from(strip.x)).ok()?,
        )
    }

    /// The tab strip and the visible cells of each tab in it.
    pub(crate) fn border_tabs(&self, rect: Rect) -> Option<(Rect, Vec<Rect>)> {
        let strip = self.border_tab_strip(rect)?;
        let active = self.active_tab.min(self.tab_titles.len() - 1);
        let tabs =
            super::VStack::border_tab_rects(strip, &self.tab_titles, active, self.tab_variant);
        Some((strip, tabs))
    }
}

impl WidgetNode for StackNode {
    fn focus_scope(&self) -> FocusScope {
        self.props.focus_scope
    }

    fn has_on_click(&self) -> bool {
        self.on_tab_change.is_some()
    }

    fn hit_test_refinement(&self, _x: i16, y: i16, rect: Rect) -> Option<bool> {
        if self.on_tab_change.is_some() {
            // Tabs are always on the top row (y == rect.y)
            if y != rect.y {
                return Some(false);
            }
        }
        None
    }
}
