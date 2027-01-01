use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::event::MouseEvent;
use crate::core::node::SecondaryPress;
use crate::core::node::WidgetNode;
use crate::style::{BorderStyle, Padding, Style, StyleSlot, Theme, ThemeRole};
use crate::widgets::item_ids::ItemIds;

use super::{Tab, Tabs, TabsEvent, TabsOverflow};

#[derive(Clone)]
pub struct TabsNode {
    pub tabs: Arc<[Tab]>,
    pub selected: Option<usize>,
    pub style: Style,
    pub focus_style: StyleSlot,
    pub hover_style: StyleSlot,
    pub tab_hover_style: StyleSlot,
    pub active_style: StyleSlot,
    pub divider: char,
    pub caps: Option<(char, char)>,
    pub overflow: TabsOverflow,
    pub border: bool,
    pub border_style: BorderStyle,
    pub padding: Padding,
    pub disabled: bool,
    pub disabled_style: Style,
    pub on_select: Option<Callback<TabsEvent>>,
    pub on_click: Option<Callback<MouseEvent>>,
    menu_ids: Option<ItemIds>,
    pub on_context_menu: Option<Callback<(Option<usize>, crate::core::event::MouseEvent)>>,
    pub on_key: Option<KeyHandler>,
    pub focusable: bool,
    pub tab_stop: bool,
    pub on_focus: Option<Callback<()>>,
    pub on_blur: Option<Callback<()>>,
}

impl TabsNode {
    /// Smallest requested animation interval among animated per-tab effects, if any.
    pub(crate) fn animated_effect_interval(&self) -> Option<std::time::Duration> {
        crate::style::effects_animation_interval(
            self.tabs.iter().flat_map(|tab| tab.effects.iter()),
        )
    }

    fn tab_at(&self, x: i16, y: i16, rect: crate::Rect) -> Option<usize> {
        let inner = rect.inner(self.border, self.padding);
        if y != inner.y || !inner.contains(x, y) {
            return None;
        }
        Tabs::index_at_col(
            &self.tabs,
            self.divider,
            self.overflow,
            inner.w as usize,
            (x - inner.x) as usize,
        )
    }

    fn menu_target(&self, press: SecondaryPress) -> Option<Option<usize>> {
        let index = self.tab_at(press.mouse.x as i16, press.mouse.y as i16, press.rect);
        if let Some(i) = index
            && (!self.tabs[i].selectable()
                || self
                    .menu_ids
                    .as_ref()
                    .is_some_and(|ids| ids.get(i).is_none()))
        {
            return None;
        }
        Some(index)
    }
}

impl WidgetNode for TabsNode {
    fn hit_test_refinement(&self, x: i16, y: i16, rect: crate::Rect) -> Option<bool> {
        if !self.tabs.iter().any(|tab| tab.disabled) {
            return None;
        }
        let index = self.tab_at(x, y, rect)?;
        (!self.tabs[index].selectable()).then_some(false)
    }

    fn secondary_hit_test_refinement(&self, press: SecondaryPress) -> Option<bool> {
        Some(self.menu_target(press).is_some())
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
            || self.menu_target(press),
        )
    }

    fn interactive_pointer_shape_at(
        &self,
        x: i16,
        y: i16,
        rect: crate::Rect,
    ) -> Option<crate::PointerShape> {
        if self.disabled || self.on_select.is_none() {
            return None;
        }
        self.tab_at(x, y, rect)
            .filter(|&i| self.tabs[i].selectable())
            .map(|_| crate::PointerShape::Pointer)
    }

    fn has_pointer_shape(&self) -> bool {
        self.tabs.iter().any(|tab| tab.pointer_shape.is_some())
    }

    fn pointer_shape_at(&self, x: i16, y: i16, rect: crate::Rect) -> Option<crate::PointerShape> {
        let inner = rect.inner(self.border, self.padding);
        if self.disabled || y != inner.y || !inner.contains(x, y) {
            return None;
        }
        let col = (i32::from(x) - i32::from(inner.x)) as usize;
        let index = Tabs::index_at_col(
            &self.tabs,
            self.divider,
            self.overflow,
            usize::from(inner.w),
            col,
        )?;
        self.tabs
            .get(index)
            .filter(|tab| tab.selectable())?
            .pointer_shape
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
        !self.disabled && (self.on_click.is_some() || self.on_select.is_some())
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        // Only hoverable if explicitly styled for hover, or has an on_click handler.
        // Having on_select alone does not make the widget hoverable since clicking
        // changes the selected tab without needing visual hover feedback.
        if !self.disabled && self.on_click.is_some() {
            return true;
        }
        !self.disabled
            && (self.hover_style.resolves_non_empty(theme, ThemeRole::Hover)
                || self
                    .tab_hover_style
                    .resolves_non_empty(theme, ThemeRole::ItemHover))
    }
}

impl From<Tabs> for TabsNode {
    fn from(value: Tabs) -> Self {
        Self {
            tabs: value.tabs,
            selected: value.selected,
            style: value.style,
            focus_style: value.focus_style,
            hover_style: value.hover_style,
            tab_hover_style: value.tab_hover_style,
            active_style: value.active_style,
            divider: value.divider,
            caps: value.caps,
            overflow: value.overflow,
            border: value.border,
            border_style: value.border_style,
            padding: value.padding,
            disabled: value.disabled,
            disabled_style: value.disabled_style,
            on_select: value.on_select,
            on_click: value.on_click,
            menu_ids: value.selection.menu_ids,
            on_context_menu: value.on_context_menu,
            on_key: value.on_key,
            focusable: value.focusable,
            tab_stop: value.tab_stop,
            on_focus: value.on_focus,
            on_blur: value.on_blur,
        }
    }
}
