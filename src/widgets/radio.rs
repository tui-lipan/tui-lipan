//! Radio widget.

use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rustc_hash::FxHasher;

use crate::ItemId;
use crate::callback::{Callback, KeyHandler};
use crate::core::element::{Element, IntoElement};
use crate::core::event::{KeyCode, KeyEvent, MouseEvent};
use crate::style::{Length, Padding, Style, StyleSlot};
use crate::widgets::choice::{Choice, IdControl, IdIndex};
use crate::widgets::{Checkbox, CheckboxEvent, CheckboxVariant, HStack, VStack};

/// Layout direction for radio groups.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RadioLayout {
    /// Stack options vertically.
    #[default]
    Vertical,
    /// Stack options horizontally.
    Horizontal,
}

/// Selection event emitted by [`Radio`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct RadioEvent {
    /// Application ID of the option, when supplied.
    pub id: Option<ItemId>,
    /// Selected option index.
    pub index: usize,
    /// Selected option label.
    pub label: Arc<str>,
}

/// A radio button group.
///
/// Keyboard model (WAI-ARIA radio group / roving tabindex):
/// - The selected option (or the first option when none is selected) is the
///   sole tab stop and focus entry.
/// - Other options stay mouse-activatable but are not focusable.
/// - Arrow keys move the selection (and focus follows via [`Radio::focus_key`]).
#[derive(Clone)]
pub struct Radio {
    options: Vec<Choice>,
    identity: IdControl,
    selected: Option<usize>,
    on_select: Option<Callback<RadioEvent>>,
    disabled: bool,
    gap: u16,
    layout: RadioLayout,
    variant: CheckboxVariant,
    style: Style,
    hover_style: StyleSlot,
    focus_style: StyleSlot,
    checked_style: Style,
    unchecked_style: Style,
    label_style: Style,
    padding: Padding,
    width: Length,
    height: Length,
    disabled_style: Style,
    focusable: bool,
    tab_stop: bool,
    focus_key: Option<Arc<str>>,
    on_focus: Option<Callback<usize>>,
    on_blur: Option<Callback<usize>>,
    on_key: Option<KeyHandler>,
}

fn derived_focus_key(options: &[Choice]) -> Arc<str> {
    let mut hasher = FxHasher::default();
    options.len().hash(&mut hasher);
    for option in options {
        option.label.hash(&mut hasher);
    }
    Arc::from(format!("__tui_lipan_radio:{:016x}", hasher.finish()))
}

impl Radio {
    /// Create a new radio group.
    pub fn new(options: impl IntoIterator<Item = impl Into<Arc<str>>>) -> Self {
        Self {
            options: options.into_iter().map(Choice::plain).collect(),
            identity: Default::default(),
            selected: None,
            on_select: None,
            disabled: false,
            gap: 0,
            layout: RadioLayout::Vertical,
            variant: CheckboxVariant::Circle,
            style: Style::default(),
            hover_style: StyleSlot::Inherit,
            focus_style: StyleSlot::Inherit,
            checked_style: Style::default(),
            unchecked_style: Style::default(),
            label_style: Style::default(),
            padding: Padding::default(),
            width: Length::Auto,
            height: Length::Auto,
            disabled_style: Style::default(),
            focusable: true,
            tab_stop: true,
            focus_key: None,
            on_focus: None,
            on_blur: None,
            on_key: None,
        }
    }

    /// Create a radio group from options with stable IDs.
    pub fn choices(choices: impl IntoIterator<Item = Choice>) -> Self {
        let mut group = Self::new(std::iter::empty::<&str>());
        group.options = choices.into_iter().collect();
        group
    }

    /// Control the committed option by ID. Even `None` overrides an index.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.identity.by_id = Some(id.into());
        self
    }

    /// Set selected index.
    ///
    /// Pass `None` for no selected option. Bare integers still work via
    /// `From<T> for Option<T>` (`radio.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.identity.index_set = true;
        self.selected = selected.into();
        self
    }

    /// Set selection callback fired when the selected option changes.
    pub fn on_select(mut self, cb: Callback<RadioEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Set gap between options.
    pub fn gap(mut self, gap: u16) -> Self {
        self.gap = gap;
        self
    }

    /// Set layout direction.
    pub fn layout(mut self, layout: RadioLayout) -> Self {
        self.layout = layout;
        self
    }

    /// Set checkbox variant.
    pub fn variant(mut self, variant: CheckboxVariant) -> Self {
        self.variant = variant;
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set hover style.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed hover style with the given style.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit hover style from the active theme.
    pub fn inherit_hover_style(mut self) -> Self {
        self.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set hover style slot directly for composite forwarding.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Set focus style.
    pub fn focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed focus style with the given style.
    pub fn extend_focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit focus style from the active theme.
    pub fn inherit_focus_style(mut self) -> Self {
        self.focus_style = StyleSlot::Inherit;
        self
    }

    /// Set focus style slot directly for composite forwarding.
    pub fn focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.focus_style = slot;
        self
    }

    /// Set checked style.
    pub fn checked_style(mut self, style: Style) -> Self {
        self.checked_style = style;
        self
    }

    /// Set unchecked style.
    pub fn unchecked_style(mut self, style: Style) -> Self {
        self.unchecked_style = style;
        self
    }

    /// Set label style.
    pub fn label_style(mut self, style: Style) -> Self {
        self.label_style = style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = style;
        self
    }

    /// Control whether the active option is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the active option participates in tab traversal.
    ///
    /// Non-active options are never tab stops (roving focus).
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Key applied to the active option so focus follows arrow-driven selection.
    ///
    /// When omitted, a key is derived from the option labels so distinct groups
    /// in the same tree do not collide. Override when two groups share the same
    /// labels (or to give the group a stable app-owned key).
    pub fn focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.focus_key = Some(key.into());
        self
    }

    /// Set the callback fired when the active option gains focus.
    pub fn on_focus(mut self, cb: Callback<usize>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the active option loses focus.
    pub fn on_blur(mut self, cb: Callback<usize>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    /// Set focused key handler on the active option (runs before built-in arrows).
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }
}

impl From<Radio> for Element {
    fn from(mut radio: Radio) -> Self {
        let ids = IdIndex::choices("Radio", &mut radio.options, radio.identity.by_id.is_some());
        radio.selected = radio.identity.resolve(&ids, radio.selected);
        let options: Arc<[Choice]> = radio.options.into();
        let len = options.len();
        let active = radio
            .selected
            .filter(|&i| i < len && !options[i].disabled)
            .or_else(|| options.iter().position(|option| !option.disabled));
        let focus_key = radio
            .focus_key
            .clone()
            .unwrap_or_else(|| derived_focus_key(&options));

        let items: Vec<Element> = options
            .iter()
            .cloned()
            .enumerate()
            .map(|(i, option)| {
                let disabled = radio.disabled || option.disabled;
                let is_selected = radio.selected == Some(i);
                let is_active = active == Some(i);
                let on_select = radio.on_select.clone();
                let name = option.label.clone();
                let detail = option.description.clone();
                let unique_id = option.id.clone().filter(|id| ids.get(id) == Some(i));

                let mut checkbox = Checkbox::new(is_selected)
                    .label(match &option.description {
                        None => option.label.clone(),
                        Some(detail) => Arc::from(format!("{} — {detail}", option.label)),
                    })
                    .variant(radio.variant)
                    .gap(1)
                    .style(radio.style)
                    .hover_style_slot(radio.hover_style)
                    .focus_style_slot(radio.focus_style)
                    .checked_style(radio.checked_style)
                    .unchecked_style(radio.unchecked_style)
                    .label_style(radio.label_style)
                    .padding(radio.padding)
                    .width(radio.width)
                    .height(radio.height)
                    .disabled(disabled)
                    .disabled_style(radio.disabled_style)
                    .focusable(radio.focusable && is_active && !disabled)
                    .tab_stop(radio.tab_stop && is_active && !disabled);

                if is_active {
                    if let Some(cb) = radio.on_focus.clone() {
                        checkbox = checkbox.on_focus(Callback::new(move |_| cb.emit(i)));
                    }
                    if let Some(cb) = radio.on_blur.clone() {
                        checkbox = checkbox.on_blur(Callback::new(move |_| cb.emit(i)));
                    }
                }

                if is_active && !disabled {
                    let select_cb = radio.on_select.clone();
                    let caller_on_key = radio.on_key.clone();
                    let current = radio.selected.filter(|&index| index < len).unwrap_or(i);
                    let key_options = Arc::clone(&options);
                    checkbox = checkbox.on_key(KeyHandler::new(move |key: KeyEvent| {
                        if caller_on_key
                            .as_ref()
                            .is_some_and(|handler| handler.handle(key))
                        {
                            return true;
                        }
                        handle_radio_key(key, current, &key_options, &select_cb)
                    }));
                }

                if let Some(cb) = on_select
                    && !disabled
                {
                    let cb_toggle = cb.clone();
                    let toggle = option.clone();
                    checkbox = checkbox.on_toggle(Callback::new(move |ev: CheckboxEvent| {
                        if ev.state.is_checked() {
                            cb_toggle.emit(RadioEvent {
                                index: i,
                                label: toggle.label.clone(),
                                id: toggle.id.clone(),
                            });
                        }
                    }));

                    checkbox = checkbox.on_click(Callback::new(move |_: MouseEvent| {
                        cb.emit(RadioEvent {
                            index: i,
                            label: option.label.clone(),
                            id: option.id.clone(),
                        });
                    }));
                }

                let element = if is_active {
                    checkbox.key(focus_key.clone())
                } else {
                    checkbox.into()
                };
                // The active option takes the focus key, and the node with it, from the last one.
                let element = match unique_id {
                    Some(id) => element.semantic_item(id),
                    None => element.semantic_item(i),
                };
                let element = element
                    .semantic_role(crate::automation::SemanticRole::Radio)
                    .semantic_default_name(name)
                    .semantic_selected(is_selected);
                match detail {
                    Some(detail) => element.semantic_description(detail),
                    None => element,
                }
            })
            .collect();

        let group: Element = match radio.layout {
            RadioLayout::Vertical => {
                let mut stack = VStack::new().gap(radio.gap);
                for item in items {
                    stack = stack.child(item);
                }
                stack.into()
            }
            RadioLayout::Horizontal => {
                let mut stack = HStack::new().gap(radio.gap);
                for item in items {
                    stack = stack.child(item);
                }
                stack.into()
            }
        };
        group.semantic_role(crate::automation::SemanticRole::RadioGroup)
    }
}

fn handle_radio_key(
    key: KeyEvent,
    current: usize,
    options: &[Choice],
    on_select: &Option<Callback<RadioEvent>>,
) -> bool {
    let len = options.len();
    if len == 0 || key.mods.ctrl || key.mods.alt || key.mods.super_key {
        return false;
    }

    let enabled = |&index: &usize| !options[index].disabled;
    let next = match key.code {
        KeyCode::Up | KeyCode::Left => (0..current).rev().chain((current..len).rev()).find(enabled),
        KeyCode::Down | KeyCode::Right => (current + 1..len).chain(0..=current).find(enabled),
        KeyCode::Home => (0..len).find(enabled),
        KeyCode::End => (0..len).rfind(enabled),
        _ => return false,
    };

    if let Some(next) = next.filter(|&next| next != current)
        && let Some(cb) = on_select
    {
        cb.emit(RadioEvent {
            index: next,
            id: options[next].id.clone(),
            label: options[next].label.clone(),
        });
    }
    true
}
