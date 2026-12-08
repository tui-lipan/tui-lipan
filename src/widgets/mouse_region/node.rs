use crate::callback::Callback;
use crate::core::event::{KeyMods, MouseDragEvent, MouseMoveEvent, MouseRegionEvent};
use crate::core::node::{NodeKind, WidgetNode};
use crate::style::{Rect, StyleSlot, Theme, ThemeRole, VisualEffect};
use std::sync::Arc;

use super::MouseRegion;

/// Runtime node for pointer event routing.
#[derive(Clone, Default)]
pub struct MouseRegionNode {
    pub on_click: Option<Callback<MouseRegionEvent>>,
    pub on_middle_click: Option<Callback<MouseRegionEvent>>,
    pub on_context_menu: Option<Callback<MouseRegionEvent>>,
    pub on_mouse_down: Option<Callback<MouseRegionEvent>>,
    pub bubble_mouse_down: bool,
    pub on_mouse_up: Option<Callback<MouseRegionEvent>>,
    pub on_mouse_move: Option<Callback<MouseMoveEvent>>,
    pub on_drag_start: Option<Callback<MouseDragEvent>>,
    pub on_drag: Option<Callback<MouseDragEvent>>,
    pub on_drag_end: Option<Callback<MouseDragEvent>>,
    pub drag_required_mods: Option<KeyMods>,
    /// Pointer travel in `(columns, rows)` before drag callbacks start; see
    /// [`MouseRegion::drag_threshold`](super::MouseRegion::drag_threshold).
    pub drag_threshold: Option<(u16, u16)>,
    pub on_right_drag_start: Option<Callback<MouseDragEvent>>,
    pub on_right_drag: Option<Callback<MouseDragEvent>>,
    pub on_right_drag_end: Option<Callback<MouseDragEvent>>,
    pub right_drag_required_mods: Option<KeyMods>,
    pub on_hover_change: Option<Callback<bool>>,
    pub hit_test: Option<Arc<dyn Fn(u16, u16) -> bool + Send + Sync>>,
    pub capture_click: bool,
    pub click_through: bool,
    pub wheel_passthrough: bool,
    pub capture_required_mods: Option<KeyMods>,
    pub hover_style: StyleSlot,
    pub hover_effects: Vec<VisualEffect>,
    pub enabled: bool,
    /// What the region stands for; see [`MouseRegion::hover_identity`](super::MouseRegion).
    pub hover_identity: u64,
}

impl MouseRegionNode {
    pub(crate) fn drag_required_mods_for(
        &self,
        button: crate::core::event::MouseButton,
    ) -> Option<KeyMods> {
        match button {
            crate::core::event::MouseButton::Left => self.drag_required_mods,
            crate::core::event::MouseButton::Right => self.right_drag_required_mods,
            crate::core::event::MouseButton::Middle => None,
        }
    }

    pub(crate) fn drag_accepts_mods(
        &self,
        button: crate::core::event::MouseButton,
        mods: KeyMods,
    ) -> bool {
        self.enabled && mods_satisfy_required(self.drag_required_mods_for(button), mods)
    }

    pub(crate) fn accepts_drag_press(
        &self,
        button: crate::core::event::MouseButton,
        mods: KeyMods,
    ) -> bool {
        let has_callbacks = match button {
            crate::core::event::MouseButton::Left => {
                self.on_drag_start.is_some() || self.on_drag.is_some() || self.on_drag_end.is_some()
            }
            crate::core::event::MouseButton::Right => {
                self.on_right_drag_start.is_some()
                    || self.on_right_drag.is_some()
                    || self.on_right_drag_end.is_some()
            }
            crate::core::event::MouseButton::Middle => false,
        };
        has_callbacks && self.drag_accepts_mods(button, mods)
    }
}

fn mods_satisfy_required(required: Option<KeyMods>, actual: KeyMods) -> bool {
    required.is_none_or(|required| {
        (!required.ctrl || actual.ctrl)
            && (!required.alt || actual.alt)
            && (!required.shift || actual.shift)
            && (!required.super_key || actual.super_key)
    })
}

impl WidgetNode for MouseRegionNode {
    fn primary_hit_test_refinement(&self, x: i16, y: i16, rect: Rect) -> Option<bool> {
        if !self.has_on_click() {
            return Some(false);
        }
        self.hit_test_refinement(x, y, rect)
    }

    fn has_secondary_click(
        &self,
        button: crate::core::event::MouseButton,
        mods: crate::core::event::KeyMods,
    ) -> bool {
        self.enabled
            && match button {
                crate::core::event::MouseButton::Right => {
                    self.on_context_menu.is_some() || self.accepts_drag_press(button, mods)
                }
                crate::core::event::MouseButton::Middle => self.on_middle_click.is_some(),
                crate::core::event::MouseButton::Left => false,
            }
    }

    fn interactive_pointer_shape_at(
        &self,
        x: i16,
        y: i16,
        rect: crate::Rect,
    ) -> Option<crate::PointerShape> {
        let _ = (x, y, rect);
        (self.enabled && !self.click_through && self.on_click.is_some())
            .then_some(crate::PointerShape::Pointer)
    }

    fn has_on_click(&self) -> bool {
        if !self.enabled {
            return false;
        }
        let has_left_drag =
            self.on_drag_start.is_some() || self.on_drag.is_some() || self.on_drag_end.is_some();
        if self.click_through {
            return has_left_drag;
        }
        has_left_drag
            || self.on_click.is_some()
            || self.on_mouse_down.is_some()
            || self.on_mouse_up.is_some()
    }

    fn has_on_mouse_move(&self) -> bool {
        self.enabled
            && (self.on_mouse_move.is_some()
                || self.on_drag_start.is_some()
                || self.on_drag.is_some()
                || self.on_drag_end.is_some()
                || self.on_right_drag_start.is_some()
                || self.on_right_drag.is_some()
                || self.on_right_drag_end.is_some())
    }

    fn is_hoverable_for_theme(&self, theme: &Theme) -> bool {
        self.enabled
            && ((!self.click_through && (self.on_click.is_some() || self.on_mouse_up.is_some()))
                || self.on_hover_change.is_some()
                || self.hover_style.resolves_non_empty(theme, ThemeRole::Hover)
                || !self.hover_effects.is_empty())
    }

    fn hover_affects_paint(&self, theme: &Theme) -> bool {
        self.enabled
            && (self.hover_style.resolves_non_empty(theme, ThemeRole::Hover)
                || !self.hover_effects.is_empty())
    }

    fn hit_test_refinement(&self, x: i16, y: i16, rect: Rect) -> Option<bool> {
        let f = self.hit_test.as_ref()?;
        let local_x = x.saturating_sub(rect.x) as u16;
        let local_y = y.saturating_sub(rect.y) as u16;
        Some(f(local_x, local_y))
    }
}

impl From<MouseRegion> for MouseRegionNode {
    fn from(value: MouseRegion) -> Self {
        Self {
            on_click: value.on_click,
            on_context_menu: value.on_context_menu,
            on_middle_click: value.on_middle_click,
            on_mouse_down: value.on_mouse_down,
            bubble_mouse_down: value.bubble_mouse_down,
            on_mouse_up: value.on_mouse_up,
            on_mouse_move: value.on_mouse_move,
            on_drag_start: value.on_drag_start,
            on_drag: value.on_drag,
            on_drag_end: value.on_drag_end,
            drag_required_mods: value.drag_required_mods,
            drag_threshold: value.drag_threshold,
            on_right_drag_start: value.on_right_drag_start,
            on_right_drag: value.on_right_drag,
            on_right_drag_end: value.on_right_drag_end,
            right_drag_required_mods: value.right_drag_required_mods,
            on_hover_change: value.on_hover_change,
            hit_test: value.hit_test,
            capture_click: value.capture_click,
            click_through: value.click_through,
            wheel_passthrough: value.wheel_passthrough,
            capture_required_mods: value.capture_required_mods,
            hover_style: value.hover_style,
            hover_effects: value.hover_effects,
            enabled: value.enabled,
            hover_identity: value.hover_identity,
        }
    }
}

impl From<MouseRegionNode> for NodeKind {
    fn from(node: MouseRegionNode) -> Self {
        NodeKind::MouseRegion(node)
    }
}
