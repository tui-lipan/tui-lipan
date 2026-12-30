//! Single-choice controls with automatic or explicit activation.

use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use crate::automation::SemanticRole;
use crate::render::common::resolve_interactive_style_raw;
use crate::style::{StyleSlot, ThemeRole};
use crate::utils::text::truncate_end_with_ellipsis;
use crate::widgets::choice::{Choice, IdControl, IdIndex};
use crate::widgets::item_ids::identity_hash;
use crate::{
    Callback, CustomCanvas, CustomWidget, Element, FocusGroup, HStack, IntoElement, ItemId, Key,
    KeyCode, KeyHandler, Length, Style,
};

/// When keyboard navigation commits a segment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SegmentedActivation {
    /// Select each segment as the highlight moves.
    #[default]
    Automatic,
    /// Preview until Enter, Space or a click.
    Manual,
}

/// A segment highlighted or selected in a [`SegmentedControl`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SegmentedEvent {
    /// Application ID, if supplied.
    pub id: Option<ItemId>,
    /// Position in the source options, including disabled choices.
    pub index: usize,
    /// Original label, before truncation.
    pub label: Arc<str>,
}

/// A controlled, single-row choice with one Tab stop.
///
/// Left and Right wrap across enabled segments. Home and End jump to the
/// first and last. Feed [`on_select`](Self::on_select) back into
/// [`selected`](Self::selected) or [`selected_id`](Self::selected_id).
#[derive(Clone)]
pub struct SegmentedControl {
    options: Vec<Choice>,
    identity: IdControl,
    selected: Option<usize>,
    activation: SegmentedActivation,
    on_select: Option<Callback<SegmentedEvent>>,
    on_highlight: Option<Callback<SegmentedEvent>>,
    disabled: bool,
    width: Length,
    focus_key: Option<Arc<str>>,
    style: Style,
    checked_style: StyleSlot,
    unchecked_style: StyleSlot,
    disabled_style: StyleSlot,
    hover_style: StyleSlot,
    focus_style: StyleSlot,
}

impl SegmentedControl {
    /// Create a row of equally sized segments from labels.
    pub fn new(options: impl IntoIterator<Item = impl Into<Arc<str>>>) -> Self {
        Self {
            options: options.into_iter().map(Choice::plain).collect(),
            identity: Default::default(),
            selected: None,
            activation: SegmentedActivation::Automatic,
            on_select: None,
            on_highlight: None,
            disabled: false,
            width: Length::Flex(1),
            focus_key: None,
            style: Style::default(),
            checked_style: StyleSlot::Inherit,
            unchecked_style: StyleSlot::Inherit,
            disabled_style: StyleSlot::Inherit,
            hover_style: StyleSlot::Inherit,
            focus_style: StyleSlot::Extend(Style::new().underline()),
        }
    }

    /// Create segments with stable IDs, accessible descriptions and disabled states.
    pub fn choices(choices: impl IntoIterator<Item = Choice>) -> Self {
        let mut control = Self::new(std::iter::empty::<&str>());
        control.options = choices.into_iter().collect();
        control
    }

    /// Choose whether keyboard movement also selects.
    pub fn activation(mut self, activation: SegmentedActivation) -> Self {
        self.activation = activation;
        self
    }

    /// Report the preview destination of each keyboard move, before selection.
    pub fn on_highlight(mut self, cb: Callback<SegmentedEvent>) -> Self {
        self.on_highlight = Some(cb);
        self
    }

    /// Control the committed option by ID. Even `None` overrides an index.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.identity.by_id = Some(id.into());
        self
    }

    /// Set selected index.
    ///
    /// Pass `None` for no selected option. Bare integers still work via
    /// `From<T> for Option<T>` (`control.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.identity.index_set = true;
        self.selected = selected.into();
        self
    }

    /// Report a committed segment, including explicit activation of the current value.
    pub fn on_select(mut self, cb: Callback<SegmentedEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Key for programmatic entry. Give controls with the same options distinct keys.
    pub fn focus_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.focus_key = Some(key.into());
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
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
        self.checked_style = StyleSlot::Replace(style);
        self
    }

    /// Patch the default checked segment style.
    pub fn extend_checked_style(mut self, style: Style) -> Self {
        self.checked_style = StyleSlot::Extend(style);
        self
    }

    /// Restore the default checked segment style.
    pub fn inherit_checked_style(mut self) -> Self {
        self.checked_style = StyleSlot::Inherit;
        self
    }

    /// Forward a checked style slot.
    pub fn checked_style_slot(mut self, slot: StyleSlot) -> Self {
        self.checked_style = slot;
        self
    }

    /// Set unchecked style.
    pub fn unchecked_style(mut self, style: Style) -> Self {
        self.unchecked_style = StyleSlot::Replace(style);
        self
    }

    /// Patch the default unchecked segment style.
    pub fn extend_unchecked_style(mut self, style: Style) -> Self {
        self.unchecked_style = StyleSlot::Extend(style);
        self
    }

    /// Restore the default unchecked segment style.
    pub fn inherit_unchecked_style(mut self) -> Self {
        self.unchecked_style = StyleSlot::Inherit;
        self
    }

    /// Forward an unchecked style slot.
    pub fn unchecked_style_slot(mut self, slot: StyleSlot) -> Self {
        self.unchecked_style = slot;
        self
    }

    /// Set the width of the whole row.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = StyleSlot::Replace(style);
        self
    }

    /// Patch the default disabled segment style.
    pub fn extend_disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = StyleSlot::Extend(style);
        self
    }

    /// Restore the default disabled segment style.
    pub fn inherit_disabled_style(mut self) -> Self {
        self.disabled_style = StyleSlot::Inherit;
        self
    }

    /// Forward a disabled style slot.
    pub fn disabled_style_slot(mut self, slot: StyleSlot) -> Self {
        self.disabled_style = slot;
        self
    }

    fn key_namespace(&self) -> u64 {
        // Focus restoration uses tree-wide keys. Keep the namespace stable on reorder.
        self.focus_key.as_ref().map_or_else(
            || {
                let mut keys: Vec<_> = self
                    .options
                    .iter()
                    .map(|option| {
                        option
                            .id
                            .as_ref()
                            .map_or_else(|| identity_hash(&option.label), identity_hash)
                    })
                    .collect();
                keys.sort_unstable();
                identity_hash(keys)
            },
            identity_hash,
        )
    }
}

// Resolve at paint time so both the scoped theme and the allocated width are known.
struct Segment {
    label: Arc<str>,
    checked: bool,
    base: Style,
    state: StyleSlot,
    focus: StyleSlot,
    hover: StyleSlot,
    disabled: StyleSlot,
}

impl Segment {
    fn draw(&self, canvas: &mut CustomCanvas<'_>) {
        let theme = canvas.theme();
        let mut surface = theme.role(ThemeRole::Base);
        let element = theme.surface.element;
        surface.bg = (!element.is_sentinel()).then(|| element.into());
        let decoration = if self.checked {
            theme.role(ThemeRole::Selection).bold()
        } else {
            Style::default()
        };
        let base = surface
            .patch(self.base)
            .patch(segment_overlay(self.state, decoration));

        // In a 16-color palette the focus foreground can be the selection
        // background. Preserve the selected pair, including on pointer hover.
        let overlay = |slot: StyleSlot, role| {
            let mut inherited = theme.role(role);
            if self.checked {
                inherited.fg = None;
                inherited.bg = None;
            }
            segment_overlay(slot, inherited)
        };
        let style = resolve_interactive_style_raw(
            base,
            overlay(self.focus, ThemeRole::Focus),
            overlay(self.hover, ThemeRole::Accent),
            segment_overlay(self.disabled, theme.muted.dim()),
            canvas.focused(),
            canvas.hovered(),
            canvas.disabled(),
        );
        canvas.fill(style);
        let width = usize::from(canvas.width());
        let mark = if !self.checked {
            ""
        } else if self.label.width() + 2 <= width {
            "✓ "
        } else {
            "✓"
        };
        let mark_width = mark.width();
        let label = truncate_end_with_ellipsis(&self.label, width.saturating_sub(mark_width));
        let x = width.saturating_sub(mark_width + label.width()) / 2;
        if self.checked {
            canvas.text(x as u16, 0, mark, style);
        }
        canvas.text((x + mark_width) as u16, 0, &label, style);
    }
}

fn segment_overlay(slot: StyleSlot, default: Style) -> Style {
    match slot {
        StyleSlot::Inherit => default,
        StyleSlot::Extend(style) => default.patch(style),
        StyleSlot::Replace(style) => style,
    }
}

impl From<SegmentedControl> for Element {
    fn from(mut control: SegmentedControl) -> Self {
        let ids = IdIndex::choices(
            "SegmentedControl",
            &mut control.options,
            control.identity.by_id.is_some(),
        );
        let selected = control.identity.resolve(&ids, control.selected);
        let mut row = HStack::new().height(Length::Px(1)).width(control.width);
        let mut group = FocusGroup::horizontal().wrap(true).remember(false);
        let namespace = control.key_namespace();
        let mut destinations = Vec::with_capacity(control.options.len());

        for (index, option) in control.options.into_iter().enumerate() {
            let checked = selected == Some(index);
            let disabled = control.disabled || option.disabled;
            let id = option.id.as_ref().filter(|id| ids.get(id) == Some(index));
            let identity = identity_hash((id, id.is_none().then_some(index)));
            let key = Key::from(format!(
                "__tui_lipan_segment:{namespace:016x}:{identity:016x}"
            ));
            if checked && !disabled {
                group = group.current_key(key.clone());
            }

            let face = Segment {
                label: option.label.clone(),
                checked,
                base: control.style,
                state: if checked {
                    control.checked_style
                } else {
                    control.unchecked_style
                },
                focus: control.focus_style,
                hover: control.hover_style,
                disabled: control.disabled_style,
            };
            let mut segment = CustomWidget::new(move |canvas| face.draw(canvas))
                .width(Length::Flex(1))
                .height(Length::Px(1))
                .focusable(true)
                .disabled(disabled)
                .semantic_role(SemanticRole::Radio)
                .semantic_name(option.label.clone())
                .semantic_selected(checked);
            if let Some(detail) = option.description {
                segment = segment.semantic_description(detail);
            }
            if !disabled {
                let event = SegmentedEvent {
                    index,
                    id: option.id.clone(),
                    label: option.label.clone(),
                };
                if let Some(select) = control.on_select.clone() {
                    let choice = event.clone();
                    let activate = move || select.emit(choice.clone());
                    let click = activate.clone();
                    segment =
                        segment
                            .on_click(Callback::new(move |_| click()))
                            .on_key(KeyHandler::new(move |key| {
                                if key.is(KeyCode::Enter) || key.is(KeyCode::Char(' ')) {
                                    activate();
                                    return true;
                                }
                                false
                            }));
                }
                destinations.push((key.clone(), event));
            }
            row = row.child(
                segment
                    .key(key)
                    .min_width(Length::Px(1))
                    .semantic_item(identity),
            );
        }
        let select = control
            .on_select
            .filter(|_| control.activation == SegmentedActivation::Automatic);
        if select.is_some() || control.on_highlight.is_some() {
            group = group.on_move(Callback::new(move |key| {
                if let Some((_, event)) = destinations.iter().find(|(k, _)| *k == key) {
                    if let Some(cb) = &control.on_highlight {
                        cb.emit(event.clone());
                    }
                    if let Some(cb) = &select {
                        cb.emit(event.clone());
                    }
                }
            }));
        }
        let row = row
            .focus_group(group)
            .semantic_role(SemanticRole::RadioGroup);
        match control.focus_key {
            Some(key) => row.key(key),
            None => row,
        }
    }
}
