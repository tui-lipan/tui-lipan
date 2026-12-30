//! Application-defined leaves in the shared cell tree.

mod node;
pub(crate) use node::{CustomWidgetNode, Drawing, reconcile_custom_widget};

use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use crate::automation::{SemanticChecked, SemanticRole};
use crate::callback::{Callback, KeyHandler};
use crate::core::element::{Element, ElementKind};
use crate::core::event::{MouseMoveEvent, MouseRegionEvent};
use crate::style::{Length, Style, Theme};

/// A local cell surface valid only for the duration of a [draw callback](CustomWidget::new).
///
/// The origin is the top left of the full allocation, even when scrolled.
/// Only cells in both visible ranges can change. Untouched cells show the underlying surface.
pub struct CustomCanvas<'a> {
    pub(crate) area: &'a CustomArea,
    pub(crate) theme: &'a Theme,
    pub(crate) write: &'a mut dyn FnMut(u16, u16, &str, Style),
}

#[derive(Clone, PartialEq)]
pub(crate) struct CustomArea {
    pub width: u16,
    pub height: u16,
    pub columns: Range<u16>,
    pub rows: Range<u16>,
    pub focused: bool,
    pub focus_visible: bool,
    pub hovered: bool,
    pub disabled: bool,
}

impl CustomCanvas<'_> {
    /// Allocated columns, including columns outside the clip.
    pub fn width(&self) -> u16 {
        self.area.width
    }
    /// Allocated rows, including rows outside the clip.
    pub fn height(&self) -> u16 {
        self.area.height
    }
    /// Local columns inside the current clip, for skipping expensive offscreen work.
    pub fn visible_columns(&self) -> Range<u16> {
        self.area.columns.clone()
    }
    /// Local rows inside the current clip.
    pub fn visible_rows(&self) -> Range<u16> {
        self.area.rows.clone()
    }
    /// Whether this leaf owns keyboard focus.
    pub fn focused(&self) -> bool {
        self.area.focused
    }
    /// Whether to paint a keyboard focus indicator. Use [`Self::focused`] for selection.
    pub fn focus_visible(&self) -> bool {
        self.area.focus_visible
    }
    /// Whether this leaf is the current hover target.
    pub fn hovered(&self) -> bool {
        self.area.hovered
    }
    /// Whether input is disabled.
    pub fn disabled(&self) -> bool {
        self.area.disabled
    }
    /// The theme in scope at this leaf.
    pub fn theme(&self) -> &Theme {
        self.theme
    }

    /// Write one unwrapped line in local cells. Control characters and partially
    /// clipped graphemes are skipped. Styles patch the cells underneath.
    pub fn text(&mut self, x: u16, y: u16, text: &str, style: Style) {
        if self.area.rows.contains(&y) && x < self.area.columns.end {
            (self.write)(x, y, text, style);
        }
    }

    /// Draw one character. A wide character needs room for both columns.
    pub fn cell(&mut self, x: u16, y: u16, ch: char, style: Style) {
        self.text(x, y, ch.encode_utf8(&mut [0; 4]), style);
    }

    /// Cover the visible surface with styled spaces.
    pub fn fill(&mut self, style: Style) {
        let line = " ".repeat(self.visible_columns().len());
        for y in self.visible_rows() {
            self.text(self.area.columns.start, y, &line, style);
        }
    }
}

type Measure = dyn Fn(Option<u16>, Option<u16>) -> (u16, u16);

/// A leaf with application-defined intrinsic size and cell drawing on every host.
///
/// Keep state in the owning component and pass immutable inputs to the callbacks.
/// Measurement and drawing can run multiple times or be skipped. Use input callbacks
/// to send messages, and provide an accessible name and role for interactive leaves.
///
/// ```
/// use tui_lipan::{CustomWidget, SemanticRole, Style};
/// let label = CustomWidget::new(|canvas| canvas.text(0, 0, "Ready", Style::new()))
///     .measure(|_, _| (5, 1))
///     .semantic_role(SemanticRole::Status)
///     .semantic_name("Ready");
/// ```
#[derive(Clone)]
pub struct CustomWidget {
    pub(crate) width: Length,
    pub(crate) height: Length,
    measure: Option<Rc<Measure>>,
    pub(crate) draw: Rc<dyn Fn(&mut CustomCanvas<'_>)>,
    pub(crate) revision: Option<u64>,
    focusable: Option<bool>,
    tab_stop: bool,
    pub(crate) disabled: bool,
    on_focus: Option<Callback<()>>,
    on_blur: Option<Callback<()>>,
    pub(crate) on_key: Option<KeyHandler>,
    pub(crate) on_click: Option<Callback<MouseRegionEvent>>,
    pub(crate) on_mouse_down: Option<Callback<MouseRegionEvent>>,
    pub(crate) on_mouse_up: Option<Callback<MouseRegionEvent>>,
    pub(crate) on_mouse_move: Option<Callback<MouseMoveEvent>>,
    role: Option<SemanticRole>,
    name: Option<Arc<str>>,
    pub(crate) description: Option<Arc<str>>,
    pub(crate) value: Option<Arc<str>>,
    pub(crate) checked: Option<SemanticChecked>,
    selected: Option<bool>,
    expanded: Option<bool>,
}

impl CustomWidget {
    /// Create a passive leaf with an intrinsic size of one cell.
    pub fn new(draw: impl Fn(&mut CustomCanvas<'_>) + 'static) -> Self {
        Self {
            width: Length::Auto,
            height: Length::Auto,
            measure: None,
            draw: Rc::new(draw),
            revision: None,
            focusable: None,
            tab_stop: true,
            disabled: false,
            on_focus: None,
            on_blur: None,
            on_key: None,
            on_click: None,
            on_mouse_down: None,
            on_mouse_up: None,
            on_mouse_move: None,
            role: None,
            name: None,
            description: None,
            value: None,
            checked: None,
            selected: None,
            expanded: None,
        }
    }

    /// Compute intrinsic (width, height) from optional maximum columns and rows.
    /// An absent maximum means unbounded. The layout engine applies explicit lengths.
    pub fn measure(
        mut self,
        measure: impl Fn(Option<u16>, Option<u16>) -> (u16, u16) + 'static,
    ) -> Self {
        self.measure = Some(Rc::new(measure));
        self
    }

    pub(crate) fn intrinsic(&self, w: Option<u16>, h: Option<u16>) -> (u16, u16) {
        let (width, height) = self
            .measure
            .as_ref()
            .map_or((1, 1), |measure| measure(w, h));
        (
            width.min(w.unwrap_or(u16::MAX)),
            height.min(h.unwrap_or(u16::MAX)),
        )
    }

    /// Reuse this mounted leaf's last drawing while the revision and canvas inputs match.
    /// Change the revision for every change in captured drawing data, including replacing
    /// the draw function. Measurement, semantics and callbacks are independent of this cache.
    pub fn revision(mut self, revision: u64) -> Self {
        self.revision = Some(revision);
        self
    }

    /// Request a width. Defaults to auto.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Request a height. Defaults to auto.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Override focus eligibility. By default only a leaf with a key handler takes focus.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = Some(focusable);
        self
    }

    /// Include this focusable leaf in Tab traversal. Defaults to true.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Suppress input, hover and focus. Defaults to false.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Receive focus notifications.
    pub fn on_focus(mut self, on_focus: Callback<()>) -> Self {
        self.on_focus = Some(on_focus);
        self
    }

    /// Receive blur notifications.
    pub fn on_blur(mut self, on_blur: Callback<()>) -> Self {
        self.on_blur = Some(on_blur);
        self
    }

    /// Handle focused keys. Return false to allow normal bubbling and traversal.
    pub fn on_key(mut self, on_key: KeyHandler) -> Self {
        self.on_key = Some(on_key);
        self
    }

    /// Handle a primary click with local and content coordinates.
    pub fn on_click(mut self, on_click: Callback<MouseRegionEvent>) -> Self {
        self.on_click = Some(on_click);
        self
    }

    /// Handle a primary press inside the leaf.
    pub fn on_mouse_down(mut self, on_mouse_down: Callback<MouseRegionEvent>) -> Self {
        self.on_mouse_down = Some(on_mouse_down);
        self
    }

    /// Handle a primary release over the leaf.
    pub fn on_mouse_up(mut self, on_mouse_up: Callback<MouseRegionEvent>) -> Self {
        self.on_mouse_up = Some(on_mouse_up);
        self
    }

    /// Handle motion over the leaf without a pressed button.
    pub fn on_mouse_move(mut self, on_mouse_move: Callback<MouseMoveEvent>) -> Self {
        self.on_mouse_move = Some(on_mouse_move);
        self
    }

    /// Set the accessible role. Defaults to generic.
    pub fn semantic_role(mut self, role: SemanticRole) -> Self {
        self.role = Some(role);
        self
    }

    /// Set the accessible name. Drawing text never creates a name automatically.
    pub fn semantic_name(mut self, name: impl Into<Arc<str>>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Describe the control or its usage to assistive technology.
    pub fn semantic_description(mut self, description: impl Into<Arc<str>>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Set the accessible value. Use `sensitive_value(true)` to redact it.
    pub fn semantic_value(mut self, value: impl Into<Arc<str>>) -> Self {
        self.value = Some(value.into());
        self
    }

    /// Report checked, unchecked or mixed state.
    pub fn semantic_checked(mut self, checked: SemanticChecked) -> Self {
        self.checked = Some(checked);
        self
    }

    /// Report selection state.
    pub fn semantic_selected(mut self, selected: bool) -> Self {
        self.selected = Some(selected);
        self
    }

    /// Report expansion state.
    pub fn semantic_expanded(mut self, expanded: bool) -> Self {
        self.expanded = Some(expanded);
        self
    }
}

impl From<CustomWidget> for Element {
    fn from(mut widget: CustomWidget) -> Self {
        let name = widget.name.take();
        let role = widget.role;
        let selected = widget.selected;
        let expanded = widget.expanded;
        let mut element = Element::new(ElementKind::CustomWidget(Box::new(widget)));
        element.semantic_name = name;
        element.semantic_role = role;
        element.semantic_selected = selected;
        element.semantic_expanded = expanded;
        element
    }
}
