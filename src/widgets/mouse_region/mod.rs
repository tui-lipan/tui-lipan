//! Mouse region widget.

mod layout;
mod node;
mod reconcile;

pub(crate) use self::layout::measure_mouse_region;
pub use self::node::MouseRegionNode;
pub(crate) use self::reconcile::reconcile_mouse_region;

use crate::callback::Callback;
use crate::core::element::{Element, ElementKind};
use crate::core::event::{KeyMods, MouseDragEvent, MouseMoveEvent, MouseRegionEvent};
use crate::core::mask::CellMask;
use crate::style::{Style, StyleSlot, VisualEffect};
use std::sync::Arc;

/// Pointer travel, in `(columns, rows)`, a drag must exceed before its callbacks start.
///
/// Columns are looser than rows because a cell is roughly twice as tall as it is wide, so the
/// same hand tremor covers more of them. Override per region with
/// [`MouseRegion::drag_threshold`].
pub const DEFAULT_DRAG_THRESHOLD: (u16, u16) = (3, 1);

/// A wrapper that handles pointer interactions for its subtree.
#[derive(Clone, Default)]
pub struct MouseRegion {
    pub(crate) child: Option<Box<Element>>,
    pub(crate) on_click: Option<Callback<MouseRegionEvent>>,
    pub(crate) on_middle_click: Option<Callback<MouseRegionEvent>>,
    pub(crate) on_context_menu: Option<Callback<MouseRegionEvent>>,
    pub(crate) on_mouse_down: Option<Callback<MouseRegionEvent>>,
    pub(crate) bubble_mouse_down: bool,
    pub(crate) on_mouse_up: Option<Callback<MouseRegionEvent>>,
    pub(crate) on_mouse_move: Option<Callback<MouseMoveEvent>>,
    pub(crate) on_drag_start: Option<Callback<MouseDragEvent>>,
    pub(crate) on_drag: Option<Callback<MouseDragEvent>>,
    pub(crate) on_drag_end: Option<Callback<MouseDragEvent>>,
    pub(crate) drag_required_mods: Option<KeyMods>,
    pub(crate) drag_threshold: Option<(u16, u16)>,
    pub(crate) on_right_drag_start: Option<Callback<MouseDragEvent>>,
    pub(crate) on_right_drag: Option<Callback<MouseDragEvent>>,
    pub(crate) on_right_drag_end: Option<Callback<MouseDragEvent>>,
    pub(crate) right_drag_required_mods: Option<KeyMods>,
    pub(crate) on_hover_change: Option<Callback<bool>>,
    /// Observe a press on a hovered region without making it a click target.
    pub(crate) on_hover_press: Option<Callback<()>>,
    pub(crate) hit_test: Option<Arc<dyn Fn(u16, u16) -> bool + Send + Sync>>,
    pub(crate) capture_click: bool,
    pub(crate) click_through: bool,
    pub(crate) wheel_passthrough: bool,
    pub(crate) capture_required_mods: Option<KeyMods>,
    pub(crate) hover_style: StyleSlot,
    pub(crate) hover_effects: Vec<VisualEffect>,
    pub(crate) enabled: bool,
    /// Shrink to the child's reconciled rectangle instead of keeping the whole allocation, so the
    /// region is geometrically transparent: for wrappers the framework inserts around an app's
    /// element, such as a tooltip's trigger.
    pub(crate) fit_child: bool,
    pub(crate) hover_identity: u64,
}

impl MouseRegion {
    /// Create an empty mouse region.
    pub fn new() -> Self {
        Self {
            enabled: true,
            ..Self::default()
        }
    }

    /// Say what the region stands for, when its node can outlive that: a keyed row that moves to
    /// another index keeps its node. While hovered, a change reports the region leaving, with the
    /// handler it last had, and entering again if the pointer is still over it once laid out.
    pub(crate) fn hover_identity(mut self, identity: u64) -> Self {
        self.hover_identity = identity;
        self
    }

    /// Set wrapped child content.
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.child = Some(Box::new(child.into()));
        self
    }

    /// Set pointer-move callback.
    pub fn on_mouse_move(mut self, cb: Callback<MouseMoveEvent>) -> Self {
        self.on_mouse_move = Some(cb);
        self
    }

    /// Set drag-start callback (fires once after left-button movement exceeds click threshold).
    pub fn on_drag_start(mut self, cb: Callback<MouseDragEvent>) -> Self {
        self.on_drag_start = Some(cb);
        self
    }

    /// Set drag callback (fires on each left-button drag tick after drag start).
    pub fn on_drag(mut self, cb: Callback<MouseDragEvent>) -> Self {
        self.on_drag = Some(cb);
        self
    }

    /// Set drag-end callback (fires on left-button release after a drag started).
    ///
    /// A started drag belongs to the pointer rather than to the region: if a re-render removes the
    /// region, its last `on_drag` and `on_drag_end` keep receiving the gesture until the release.
    pub fn on_drag_end(mut self, cb: Callback<MouseDragEvent>) -> Self {
        self.on_drag_end = Some(cb);
        self
    }

    /// Require these modifiers before left-button drag callbacks can start.
    ///
    /// Each `true` flag in `mods` must be held when the mouse button is pressed;
    /// extra modifiers are allowed. `KeyMods::ALT` therefore means "Alt must be
    /// held", not "Alt and no other modifiers".
    pub fn drag_requires_mods(mut self, mods: KeyMods) -> Self {
        self.drag_required_mods = Some(mods);
        self
    }

    /// Pointer travel, in cells, that must be exceeded before drag callbacks start.
    ///
    /// Defaults to [`DEFAULT_DRAG_THRESHOLD`]: 3 columns or 1 row, which keeps a jittery
    /// click from selecting text or dragging a list item. A region whose whole purpose is
    /// dragging - a resize handle, a split divider, a slider thumb - has no click gesture to
    /// disambiguate from, so it wants `(1, 1)` and the pointer tracked from its first step.
    ///
    /// Applies to both buttons. Either axis satisfies it, so `(1, 1)` reacts to the first
    /// movement in any direction.
    pub fn drag_threshold(mut self, columns: u16, rows: u16) -> Self {
        self.drag_threshold = Some((columns, rows));
        self
    }

    /// Set right-button drag-start callback.
    ///
    /// Fires once after right-button movement exceeds the click threshold.
    pub fn on_right_drag_start(mut self, cb: Callback<MouseDragEvent>) -> Self {
        self.on_right_drag_start = Some(cb);
        self
    }

    /// Set right-button drag callback.
    ///
    /// Fires on each right-button drag tick after drag start.
    pub fn on_right_drag(mut self, cb: Callback<MouseDragEvent>) -> Self {
        self.on_right_drag = Some(cb);
        self
    }

    /// Set right-button drag-end callback.
    ///
    /// Fires on right-button release after a drag started.
    pub fn on_right_drag_end(mut self, cb: Callback<MouseDragEvent>) -> Self {
        self.on_right_drag_end = Some(cb);
        self
    }

    /// Require these modifiers before right-button drag callbacks can start.
    ///
    /// Each `true` flag in `mods` must be held when the mouse button is pressed;
    /// extra modifiers are allowed.
    pub fn right_drag_requires_mods(mut self, mods: KeyMods) -> Self {
        self.right_drag_required_mods = Some(mods);
        self
    }

    /// Set hover change callback (fires true on enter, false on leave).
    ///
    /// A hover transition repaints on its own only when the region has hover
    /// visuals (`hover_style` or `hover_effects`). For click-only regions the
    /// `Update` returned from this callback's message decides — return
    /// `Update::none()` when nothing rendered depends on hover state.
    pub fn on_hover_change(mut self, cb: Callback<bool>) -> Self {
        self.on_hover_change = Some(cb);
        self
    }

    /// Set click callback (fires on mouse-up after a press on the same node).
    pub fn on_click(mut self, cb: Callback<MouseRegionEvent>) -> Self {
        self.on_click = Some(cb);
        self
    }

    /// Handle a middle-button press before terminal forwarding or clipboard paste.
    ///
    /// The nearest enabled handler owns the entire gesture without changing focus.
    pub fn on_middle_click(mut self, cb: Callback<MouseRegionEvent>) -> Self {
        self.on_middle_click = Some(cb);
        self
    }

    /// Handle a right-button press before clipboard or ancestor drag behavior.
    /// The nearest enabled handler owns the event without changing focus.
    pub fn on_context_menu(mut self, cb: Callback<MouseRegionEvent>) -> Self {
        self.on_context_menu = Some(cb);
        self
    }

    /// Set custom hit-test predicate using local coordinates.
    pub fn hit_test(mut self, f: impl Fn(u16, u16) -> bool + Send + Sync + 'static) -> Self {
        self.hit_test = Some(Arc::new(f));
        self
    }

    /// Pointer hit testing against a [`CellMask`] in region-local coordinates (same as effect scope).
    pub fn cell_mask(mut self, mask: Arc<CellMask>) -> Self {
        let m = Arc::clone(&mask);
        self.hit_test = Some(Arc::new(move |x, y| m.test_scope_local(x as i16, y as i16)));
        self
    }

    /// Set mouse-down callback (fires immediately on left button press).
    pub fn on_mouse_down(mut self, cb: Callback<MouseRegionEvent>) -> Self {
        self.on_mouse_down = Some(cb);
        self
    }

    /// Also fire `on_mouse_down` when a descendant receives the left-button press.
    ///
    /// This is non-consuming: the descendant still receives its normal click or
    /// focus handling. It is useful for container-level focus policies such as a
    /// window manager focusing a pane when any child is clicked.
    pub fn bubble_mouse_down(mut self, bubble: bool) -> Self {
        self.bubble_mouse_down = bubble;
        self
    }

    /// Set mouse-up callback (fires immediately on left button release over the region).
    pub fn on_mouse_up(mut self, cb: Callback<MouseRegionEvent>) -> Self {
        self.on_mouse_up = Some(cb);
        self
    }

    /// Let wheel events reach a lower layer while retaining this region's click and hover guard.
    /// The whole region subtree is transparent to wheel hit testing. Defaults to false.
    pub fn wheel_passthrough(mut self, passthrough: bool) -> Self {
        self.wheel_passthrough = passthrough;
        self
    }

    /// Control whether this region captures left-clicks over interactive children.
    pub fn capture_click(mut self, capture: bool) -> Self {
        self.capture_click = capture;
        self
    }

    /// Let a left-button press that never becomes a drag reach whatever lies below this region,
    /// as if the region were not there.
    ///
    /// While enabled, left-button presses on this region that cross its
    /// [`drag_threshold`](Self::drag_threshold) (and satisfy
    /// [`drag_requires_mods`](Self::drag_requires_mods)) still run its drag callbacks
    /// (`on_drag_start`, `on_drag`, `on_drag_end`). A press released before starting a drag is
    /// delivered to whatever lies beneath, with normal focus, `on_mouse_down`, and `on_click`
    /// semantics. When this region has no eligible left drag for the press, left clicks pass
    /// straight through immediately.
    ///
    /// Own left-click callbacks (`on_click`, `on_mouse_down`, `on_mouse_up`) do not fire while
    /// `click_through` is enabled. Secondary buttons (`Right`, `Middle`) also pass through unless
    /// this region sets its own handler for them (`on_context_menu`, `on_right_drag_*`,
    /// `on_middle_click`). Hover passes through unless this region defines hover visuals or
    /// `on_hover_change`. Pair with [`capture_click`](Self::capture_click) when wrapping
    /// interactive children that should remain clickable unless dragged. Wheel routing stays
    /// independent and is controlled by [`wheel_passthrough`](Self::wheel_passthrough).
    pub fn click_through(mut self, click_through: bool) -> Self {
        self.click_through = click_through;
        self
    }

    /// Capture pointer handling over descendants while these modifiers are held.
    ///
    /// A right press must be inside the region's hit area, including its custom
    /// hit test or cell mask. A matching press goes to this region's right-drag
    /// gesture when configured. Outside right-button gestures, matching modifiers
    /// suppress terminal mouse forwarding throughout the wrapper.
    ///
    /// This is useful for compositor-style wrappers around focusable children such as
    /// terminals: `capture_requires_mods(KeyMods::ALT)` lets Alt-click/Alt-drag be
    /// consumed by the wrapper instead of starting terminal selection or forwarding a
    /// mouse report to the PTY. Extra modifiers are allowed.
    pub fn capture_requires_mods(mut self, mods: KeyMods) -> Self {
        self.capture_required_mods = Some(mods);
        self
    }

    /// Set style applied while hovered as an underlay block.
    ///
    /// Painted before children, so it is effective for `bg` color and modifier
    /// changes (e.g. `BOLD`, `UNDERLINE`). Setting only `fg` has no visible
    /// effect because child content overwrites foreground colors on top. To
    /// change text color on hover use
    /// `hover_effect(VisualEffect::transform_fg(ColorTransform::tint(color, 1.0)))`.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's hover style with additional fields.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit hover style from the active theme.
    pub fn inherit_hover_style(mut self) -> Self {
        self.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set the hover style slot directly.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Add a visual effect applied while hovered (post-processing, affects text fg/bg).
    ///
    /// Use [`VisualEffect`] constructors for common cases:
    /// `VisualEffect::transform_fg(ColorTransform::tint(color, 1.0))`,
    /// `VisualEffect::dim(0.3)`, etc.
    pub fn hover_effect(mut self, effect: VisualEffect) -> Self {
        self.hover_effects.push(effect);
        self
    }

    /// Take the child's reconciled rectangle as this region's own, as `fit_child` describes.
    pub(crate) fn fitted_to_child(mut self) -> Self {
        self.fit_child = true;
        self
    }

    /// Disable/enable click, move, and hover behavior.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.enabled = !disabled;
        self
    }
}

impl From<MouseRegion> for Element {
    fn from(value: MouseRegion) -> Self {
        Element::new(ElementKind::MouseRegion(value))
    }
}

impl crate::layout::hash::LayoutHash for MouseRegion {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use std::hash::Hash;
        self.enabled.hash(hasher);
        self.fit_child.hash(hasher);
        self.on_click.is_some().hash(hasher);
        self.on_context_menu.is_some().hash(hasher);
        self.on_middle_click.is_some().hash(hasher);
        self.on_mouse_down.is_some().hash(hasher);
        self.bubble_mouse_down.hash(hasher);
        self.on_mouse_up.is_some().hash(hasher);
        self.on_mouse_move.is_some().hash(hasher);
        self.on_drag_start.is_some().hash(hasher);
        self.on_drag.is_some().hash(hasher);
        self.on_drag_end.is_some().hash(hasher);
        self.drag_required_mods.hash(hasher);
        self.drag_threshold.hash(hasher);
        self.on_right_drag_start.is_some().hash(hasher);
        self.on_right_drag.is_some().hash(hasher);
        self.on_right_drag_end.is_some().hash(hasher);
        self.right_drag_required_mods.hash(hasher);
        self.on_hover_change.is_some().hash(hasher);
        self.on_hover_press.is_some().hash(hasher);
        self.capture_click.hash(hasher);
        self.click_through.hash(hasher);
        self.wheel_passthrough.hash(hasher);
        self.capture_required_mods.hash(hasher);
        self.hover_style.hash(hasher);
        self.hover_effects.hash(hasher);
        if let Some(child) = self.child.as_ref() {
            recurse(child.as_ref())?.hash(hasher);
        }
        Some(())
    }
}
