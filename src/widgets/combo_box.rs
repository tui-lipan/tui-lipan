//! Combo box widget.

use crate::animation::VisibilityAnimation;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use crate::ItemId;
use crate::callback::{Callback, KeyHandler};
use crate::core::element::Element;
use crate::core::event::{KeyCode, KeyEvent};
use crate::style::{BorderStyle, Length, Padding, Paint, ScrollbarConfig, Style, StyleSlot};
use crate::widgets::choice::{Choice, IdControl, IdIndex};
use crate::widgets::popover::TriggerSemantics;
use crate::widgets::{
    Input, InputEvent, ListConfig, ListEvent, Popover, PopoverOffset, PopoverPlacement,
};

/// What Enter commits when the user has typed a nonempty query.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComboBoxCustomValue {
    /// Only commit enabled options.
    #[default]
    Never,
    /// Prefer the highlighted option, otherwise commit text (legacy opt-in).
    WhenNoSelection,
    /// Commit the query even if there is a suggestion. Click still picks a row.
    PreferQuery,
}

/// Commit event emitted by [`ComboBox`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ComboBoxCommitEvent {
    /// Application ID of the option, when supplied.
    pub id: Option<ItemId>,
    /// Index in the source `items` list when an existing item is committed.
    pub index: Option<usize>,
    /// Committed value.
    pub value: Arc<str>,
    /// `true` when the committed value comes from free-form query text.
    pub from_custom_value: bool,
}

/// A controlled input + dropdown list widget.
#[derive(Clone)]
pub struct ComboBox {
    items: Vec<Choice>,
    query: Arc<str>,
    placeholder: Option<Arc<str>>,
    open: bool,
    pub(crate) animation: Option<VisibilityAnimation>,
    highlighted: Option<usize>,
    identity: IdControl,
    selected: Option<usize>,
    custom_value_policy: ComboBoxCustomValue,
    committed_custom_value: Option<Arc<str>>,
    external: Option<(Arc<str>, Vec<ItemId>)>,
    highlight_identity: IdControl,
    on_highlight_id: Option<Callback<crate::ChoiceEvent>>,
    width: Length,
    list_width: Option<Length>,
    list_height: Option<Length>,
    list_border_color: Option<Paint>,
    match_input_width: bool,
    disabled: bool,
    placement: PopoverPlacement,
    offset: PopoverOffset,
    clamp: bool,
    auto_flip: bool,
    input_style: Style,
    input_hover_style: StyleSlot,
    input_focus_style: StyleSlot,
    input_focus_content_style: Style,
    input_disabled_style: Style,
    input_hover_border_style: Option<BorderStyle>,
    input_placeholder_style: Style,
    input_focus_placeholder_style: Style,
    input_suffix_open: Arc<str>,
    input_suffix_closed: Arc<str>,
    input_suffix_style: Style,
    input_focus_suffix_style: Style,
    list_config: ListConfig,
    empty_text: Option<Arc<str>>,
    on_query_change: Option<Callback<Arc<str>>>,
    on_open_change: Option<Callback<bool>>,
    on_highlight: Option<Callback<Option<usize>>>,
    on_commit: Option<Callback<ComboBoxCommitEvent>>,
    focusable: bool,
    tab_stop: bool,
    on_focus: Option<Callback<()>>,
    on_blur: Option<Callback<()>>,
    on_key: Option<KeyHandler>,
}

impl Default for ComboBox {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            query: Arc::from(""),
            placeholder: Some("Type to filter...".into()),
            open: false,
            animation: None,
            highlighted: None,
            identity: Default::default(),
            selected: None,
            custom_value_policy: ComboBoxCustomValue::Never,
            committed_custom_value: None,
            external: None,
            highlight_identity: Default::default(),
            on_highlight_id: None,
            width: Length::Flex(1),
            list_width: None,
            list_height: None,
            match_input_width: false,
            disabled: false,
            placement: PopoverPlacement::BelowStart,
            offset: PopoverOffset::ZERO,
            clamp: true,
            auto_flip: true,
            input_style: Style::default(),
            input_hover_style: StyleSlot::Inherit,
            input_focus_style: StyleSlot::Inherit,
            input_focus_content_style: Style::default(),
            input_disabled_style: Style::default(),
            input_hover_border_style: None,
            input_placeholder_style: Style::default(),
            input_focus_placeholder_style: Style::default(),
            input_suffix_open: " ▲".into(),
            input_suffix_closed: " ▼".into(),
            input_suffix_style: Style::default(),
            input_focus_suffix_style: Style::default(),
            list_config: ListConfig::dropdown(),
            list_border_color: None,
            empty_text: Some("No matches".into()),
            on_query_change: None,
            on_open_change: None,
            on_highlight: None,
            on_commit: None,
            focusable: true,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            on_key: None,
        }
    }
}

impl ComboBox {
    /// Animate popup content using shared visibility timing and effects.
    /// Root-portal scope only; the trigger remains active while content closes.
    pub fn animation(mut self, animation: impl Into<Option<VisibilityAnimation>>) -> Self {
        self.animation = animation.into();
        self
    }

    /// Create a new combo box.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set source items.
    pub fn items(mut self, items: impl IntoIterator<Item = impl Into<Arc<str>>>) -> Self {
        self.items = items.into_iter().map(Choice::plain).collect();
        self
    }

    /// Set current query.
    pub fn query(mut self, query: impl Into<Arc<str>>) -> Self {
        self.query = query.into();
        self
    }

    /// Set the text shown while the query is empty. It also names the control for assistive tools,
    /// unless a field label or [`Element::semantic_name`] does.
    pub fn placeholder(mut self, placeholder: impl Into<Arc<str>>) -> Self {
        self.placeholder = Some(placeholder.into());
        self
    }

    /// Set controlled open state.
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self
    }

    /// Set highlighted source index inside the dropdown list.
    ///
    /// Pass `None` to clear the explicit highlight. Bare integers still work
    /// via `From<T> for Option<T>` (`combo.highlighted(0)`).
    pub fn highlighted(mut self, highlighted: impl Into<Option<usize>>) -> Self {
        self.highlight_identity.index_set = true;
        self.highlighted = highlighted.into();
        self
    }

    /// Replace the source with options carrying identity, detail and availability.
    pub fn choices(mut self, choices: impl IntoIterator<Item = Choice>) -> Self {
        self.items = choices.into_iter().collect();
        self
    }

    /// Control the committed option by ID. Even `None` overrides an index.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.identity.by_id = Some(id.into());
        self
    }

    /// Set selected source index.
    ///
    /// Pass `None` for no current selection. Bare integers still work via
    /// `From<T> for Option<T>` (`combo.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.identity.index_set = true;
        self.selected = selected.into();
        self
    }

    /// Control the active suggestion by ID. An absent, disabled or filtered
    /// ID clears the cursor instead of picking another result.
    pub fn highlighted_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.highlight_identity.by_id = Some(id.into());
        self
    }

    /// Report the highlighted source option alongside `on_highlight`.
    pub fn on_highlight_id(mut self, cb: Callback<crate::ChoiceEvent>) -> Self {
        self.on_highlight_id = Some(cb);
        self
    }

    /// Show externally ranked IDs in the given order, bypassing local matching.
    /// Results for another query are ignored. Use LatestOnly for repeated queries.
    pub fn external_results(
        mut self,
        query: impl Into<Arc<str>>,
        ids: impl IntoIterator<Item = ItemId>,
    ) -> Self {
        self.external = Some((query.into(), ids.into_iter().collect()));
        self
    }

    /// Set the Enter policy. Mouse activation always chooses the clicked option.
    pub fn custom_value_policy(mut self, policy: ComboBoxCustomValue) -> Self {
        self.custom_value_policy = policy;
        self
    }

    /// Expose a committed free-form value independently of in-progress edits.
    /// A selected source option or explicit ID control takes precedence.
    pub fn committed_custom_value(mut self, value: impl Into<Arc<str>>) -> Self {
        self.committed_custom_value = Some(value.into());
        self
    }

    /// Allow Enter to commit free-form query text when no item is chosen.
    pub fn allow_custom_value(self, allow: bool) -> Self {
        self.custom_value_policy(if allow {
            ComboBoxCustomValue::WhenNoSelection
        } else {
            ComboBoxCustomValue::Never
        })
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set dropdown width override.
    pub fn list_width(mut self, width: Length) -> Self {
        self.list_width = Some(width);
        self
    }

    /// Override the total popup height, including padding and borders.
    /// By default the popup fits up to eight options. Use `Length::Auto` for no cap.
    pub fn list_height(mut self, height: Length) -> Self {
        self.list_height = Some(height);
        self
    }

    /// Force dropdown width to exactly match rendered input width.
    pub fn match_input_width(mut self, match_input_width: bool) -> Self {
        self.match_input_width = match_input_width;
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Control whether the input is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the input participates in tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the input gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the input loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    /// Set focused key handler. Returning `true` consumes the key before built-in navigation.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }

    /// Set popover placement.
    pub fn placement(mut self, placement: PopoverPlacement) -> Self {
        self.placement = placement;
        self
    }

    /// Set popover offset.
    pub fn offset(mut self, offset: impl Into<PopoverOffset>) -> Self {
        self.offset = offset.into();
        self
    }

    /// Clamp dropdown to viewport bounds.
    pub fn clamp(mut self, clamp: bool) -> Self {
        self.clamp = clamp;
        self
    }

    /// Auto-flip dropdown placement when overflowing viewport.
    pub fn auto_flip(mut self, auto_flip: bool) -> Self {
        self.auto_flip = auto_flip;
        self
    }

    /// Set input base style.
    pub fn input_style(mut self, style: Style) -> Self {
        self.input_style = style;
        self
    }

    /// Set input hover style.
    pub fn input_hover_style(mut self, style: Style) -> Self {
        self.input_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed input hover style.
    pub fn extend_input_hover_style(mut self, style: Style) -> Self {
        self.input_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed input hover style.
    pub fn inherit_input_hover_style(mut self) -> Self {
        self.input_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set input hover style slot directly for composite forwarding.
    pub fn input_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.input_hover_style = slot;
        self
    }

    /// Set input focus chrome style.
    pub fn input_focus_style(mut self, style: Style) -> Self {
        self.input_focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed input focus style.
    pub fn extend_input_focus_style(mut self, style: Style) -> Self {
        self.input_focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed input focus style.
    pub fn inherit_input_focus_style(mut self) -> Self {
        self.input_focus_style = StyleSlot::Inherit;
        self
    }

    /// Set input focus style slot directly for composite forwarding.
    pub fn input_focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.input_focus_style = slot;
        self
    }

    /// Set focused input content text style.
    pub fn input_focus_content_style(mut self, style: Style) -> Self {
        self.input_focus_content_style = style;
        self
    }

    /// Set input disabled style.
    pub fn input_disabled_style(mut self, style: Style) -> Self {
        self.input_disabled_style = style;
        self
    }

    /// Set input border style while hovered.
    pub fn input_hover_border_style(mut self, border_style: BorderStyle) -> Self {
        self.input_hover_border_style = Some(border_style);
        self
    }

    /// Set input placeholder style.
    pub fn input_placeholder_style(mut self, style: Style) -> Self {
        self.input_placeholder_style = style;
        self
    }

    /// Set input placeholder style when focused.
    pub fn input_focus_placeholder_style(mut self, style: Style) -> Self {
        self.input_focus_placeholder_style = style;
        self
    }

    /// Set suffix displayed when dropdown is open.
    pub fn input_open_suffix(mut self, suffix: impl Into<Arc<str>>) -> Self {
        self.input_suffix_open = suffix.into();
        self
    }

    /// Set suffix displayed when dropdown is closed.
    pub fn input_closed_suffix(mut self, suffix: impl Into<Arc<str>>) -> Self {
        self.input_suffix_closed = suffix.into();
        self
    }

    /// Set input suffix style.
    pub fn input_suffix_style(mut self, style: Style) -> Self {
        self.input_suffix_style = style;
        self
    }

    /// Set input suffix style when focused.
    pub fn input_focus_suffix_style(mut self, style: Style) -> Self {
        self.input_focus_suffix_style = style;
        self
    }

    /// Set list config.
    pub fn list_config(mut self, config: ListConfig) -> Self {
        self.list_config = config;
        self
    }

    /// Set dropdown border visibility.
    pub fn list_border(mut self, list_border: bool) -> Self {
        self.list_config.border = list_border;
        self
    }

    /// Set dropdown border style.
    pub fn list_border_style(mut self, border_style: BorderStyle) -> Self {
        self.list_config.border_style = border_style;
        self
    }

    /// Override the theme's border color without changing the option text.
    pub fn list_border_color(mut self, color: impl Into<Paint>) -> Self {
        self.list_border_color = Some(color.into());
        self
    }

    /// Set dropdown padding.
    pub fn list_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.list_config.padding = padding.into();
        self
    }

    /// Set dropdown base style.
    pub fn list_style(mut self, style: Style) -> Self {
        self.list_config.style = style;
        self
    }

    /// Set dropdown highlighted-item style.
    pub fn list_selection_style(mut self, style: Style) -> Self {
        self.list_config.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed dropdown highlighted-item style.
    pub fn extend_list_selection_style(mut self, style: Style) -> Self {
        self.list_config.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed dropdown highlighted-item style.
    pub fn inherit_list_selection_style(mut self) -> Self {
        self.list_config.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set dropdown highlighted-item style slot directly for composite forwarding.
    pub fn list_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.selection_style = slot;
        self
    }

    /// Set dropdown highlighted-item style while the list is not focused.
    pub fn list_unfocused_selection_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed dropdown highlighted-item style while the list is not focused.
    pub fn extend_list_unfocused_selection_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed dropdown highlighted-item style while the list is not focused.
    pub fn inherit_list_unfocused_selection_style(mut self) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set dropdown unfocused highlighted-item style slot directly for composite forwarding.
    pub fn list_unfocused_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.unfocused_selection_style = slot;
        self
    }

    /// Set dropdown hovered-item style.
    pub fn list_hover_style(mut self, style: Style) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Replace(style));
        self
    }

    /// Extend the themed dropdown hovered-item style.
    pub fn extend_list_hover_style(mut self, style: Style) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Extend(style));
        self
    }

    /// Inherit the themed dropdown hovered-item style.
    pub fn inherit_list_hover_style(mut self) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Inherit);
        self
    }

    /// Set dropdown hovered-item style slot directly for composite forwarding.
    pub fn list_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.item_hover_style = Some(slot);
        self
    }

    /// Set dropdown highlighted-item symbol.
    pub fn list_selection_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.list_config.selection_symbol = symbol.map(Into::into);
        self
    }

    /// Set the trailing dropdown selection symbol (right "pill" cap). Pairs with
    /// [`Self::list_selection_symbol`] and shares the selection symbol style.
    pub fn list_selection_symbol_right(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.list_config.selection_symbol_right = symbol.map(Into::into);
        self
    }

    /// Set dropdown highlighted-item symbol style.
    pub fn list_selection_symbol_style(mut self, style: Style) -> Self {
        self.list_config.selection_symbol_style = Some(style);
        self
    }

    /// Set dropdown highlighted-item symbol style while the list is not focused.
    pub fn list_unfocused_selection_symbol_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_symbol_style = Some(style);
        self
    }

    /// Enable dropdown scrollbar.
    pub fn list_scrollbar(mut self, scrollbar: bool) -> Self {
        self.list_config.scrollbar = scrollbar;
        self
    }

    /// Set dropdown scrollbar configuration.
    pub fn list_scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.list_config.scrollbar_config = config;
        self
    }

    /// Set empty-list text.
    pub fn empty_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.empty_text = Some(text.into());
        self
    }

    /// Set empty-list text style.
    pub fn empty_text_style(mut self, style: Style) -> Self {
        self.list_config.empty_text_style = style;
        self
    }

    /// Callback fired when query changes.
    pub fn on_query_change(mut self, cb: Callback<Arc<str>>) -> Self {
        self.on_query_change = Some(cb);
        self
    }

    /// Callback fired when open state should change.
    pub fn on_open_change(mut self, cb: Callback<bool>) -> Self {
        self.on_open_change = Some(cb);
        self
    }

    /// Callback fired when the highlighted source index changes.
    pub fn on_highlight(mut self, cb: Callback<Option<usize>>) -> Self {
        self.on_highlight = Some(cb);
        self
    }

    /// Callback fired when an item or custom value is committed.
    pub fn on_commit(mut self, cb: Callback<ComboBoxCommitEvent>) -> Self {
        self.on_commit = Some(cb);
        self
    }
}

impl From<ComboBox> for Element {
    fn from(mut combo: ComboBox) -> Self {
        let controlled = combo.identity.by_id.is_some() || combo.highlight_identity.by_id.is_some();
        let ids = IdIndex::choices("ComboBox", &mut combo.items, controlled);
        let selected = combo.identity.resolve(&ids, combo.selected);
        let highlighted = combo.highlight_identity.resolve(&ids, combo.highlighted);
        let items: Rc<[Choice]> = combo.items.into();
        let committed = selected
            .and_then(|index| items.get(index))
            .map(|option| (option.label.clone(), option.disabled))
            .or_else(|| {
                combo
                    .committed_custom_value
                    .filter(|_| combo.identity.by_id.is_none())
                    .map(|value| (value, false))
            });
        let filtered_indices: Rc<[usize]> = match combo.external {
            Some((query, results)) if query == combo.query => {
                let mut seen = rustc_hash::FxHashSet::default();
                results
                    .iter()
                    .filter_map(|id| ids.get(id))
                    .filter(|&index| seen.insert(index))
                    .collect()
            }
            Some(_) => Rc::from([]),
            None => filtered_item_indices(&items, &combo.query).into(),
        };
        let enabled: Vec<usize> = filtered_indices
            .iter()
            .copied()
            .filter(|&index| !items[index].disabled)
            .collect();
        let effective_highlight = if combo.highlight_identity.by_id.is_some() {
            highlighted.filter(|index| enabled.contains(index))
        } else if combo.identity.by_id.is_some() {
            highlighted
                .or(selected)
                .filter(|index| enabled.contains(index))
        } else {
            normalized_highlighted(highlighted, selected, &enabled)
        };
        let list_selected =
            effective_highlight.and_then(|index| filtered_indices.iter().position(|&i| i == index));
        let on_highlight = {
            let items = items.clone();
            let legacy = combo.on_highlight;
            let with_id = combo.on_highlight_id;
            Callback::new(move |index: usize| {
                if let Some(cb) = &legacy {
                    cb.emit(Some(index));
                }
                if let Some(cb) = &with_id {
                    cb.emit(items[index].event(index));
                }
            })
        };
        let open = combo.open && !combo.disabled;

        let height = combo
            .list_config
            .dropdown_height(filtered_indices.len(), combo.list_height);
        let viewport_rows = Rc::new(Cell::new(0usize));
        let mut input = Input::new(combo.query.clone())
            .width(combo.width)
            .style(if !open && matches!(committed, Some((_, true))) {
                combo.input_style.dim()
            } else {
                combo.input_style
            })
            .hover_style_slot(combo.input_hover_style)
            .focus_style_slot(combo.input_focus_style)
            .focus_content_style(combo.input_focus_content_style)
            .disabled_style(combo.input_disabled_style)
            .placeholder_style(combo.input_placeholder_style)
            .focus_placeholder_style(combo.input_focus_placeholder_style)
            .suffix(if open {
                combo.input_suffix_open.clone()
            } else {
                combo.input_suffix_closed.clone()
            })
            .suffix_style(combo.input_suffix_style)
            .focus_suffix_style(combo.input_focus_suffix_style)
            .read_only(combo.disabled)
            .disabled(combo.disabled)
            .focusable(combo.focusable)
            .tab_stop(combo.tab_stop);

        if let Some(cb) = combo.on_focus.clone() {
            input = input.on_focus(cb);
        }
        if let Some(cb) = combo.on_blur.clone() {
            input = input.on_blur(cb);
        }

        if let Some(hover_border_style) = combo.input_hover_border_style {
            input = input.hover_border_style(hover_border_style);
        }

        // Preserve the editable query (including an intentional empty string).
        // A closed ID-controlled picker can still show its committed label.
        let display = committed
            .as_ref()
            .filter(|_| !open && (controlled || selected.is_none()))
            .map(|(label, _)| label.clone())
            .or_else(|| combo.placeholder.clone());
        if let Some(placeholder) = display {
            input = input.placeholder(placeholder);
        }

        if combo.on_query_change.is_some() || combo.on_open_change.is_some() {
            let on_query_change = combo.on_query_change.clone();
            let on_open_change = combo.on_open_change.clone();
            input = input.on_change(Callback::new(move |event: InputEvent| {
                if let Some(cb) = on_query_change.as_ref() {
                    cb.emit(event.value.clone());
                }
                if let Some(cb) = on_open_change.as_ref() {
                    cb.emit(true);
                }
            }));
        }

        {
            let on_open_change = combo.on_open_change.clone();
            let on_highlight = on_highlight.clone();
            let caller_on_key = combo.on_key.clone();
            let rows = viewport_rows.clone();
            // Plain arrows navigate results before the single-line editor can
            // interpret them as Home/End. Leave modified keys to the editor.
            input = input.key_interceptor(KeyHandler::new(move |key: KeyEvent| {
                if combo.disabled || !key.mods.is_empty() {
                    return false;
                }
                let step = match key.code {
                    KeyCode::Up | KeyCode::Down => 1,
                    KeyCode::Home | KeyCode::End if open => usize::MAX,
                    KeyCode::PageUp | KeyCode::PageDown if open => {
                        rows.get().saturating_sub(1).max(1)
                    }
                    _ => return false,
                };
                if caller_on_key
                    .as_ref()
                    .is_some_and(|handler| handler.handle(key))
                    || enabled.is_empty()
                {
                    return true;
                }
                let forward = matches!(key.code, KeyCode::Down | KeyCode::PageDown | KeyCode::End);
                let current =
                    effective_highlight.and_then(|index| enabled.iter().position(|&i| i == index));
                let next_pos = match (current, forward) {
                    (None, _) if key.code == KeyCode::Home => 0,
                    (None, _) if key.code == KeyCode::End => enabled.len() - 1,
                    (None, true) => 0,
                    (None, false) => enabled.len() - 1,
                    (Some(pos), true) => pos.saturating_add(step).min(enabled.len() - 1),
                    (Some(pos), false) => pos.saturating_sub(step),
                };
                if current != Some(next_pos) {
                    on_highlight.emit(enabled[next_pos]);
                }
                if !open && let Some(cb) = on_open_change.as_ref() {
                    cb.emit(true);
                }
                true
            }));
        }

        {
            let items = items.clone();
            let query = combo.query.clone();
            let policy = combo.custom_value_policy;
            let on_open_change = combo.on_open_change.clone();
            let on_commit = combo.on_commit.clone();
            let caller_on_key = combo.on_key;
            input = input.on_key(KeyHandler::new(move |key: KeyEvent| {
                if combo.disabled {
                    return false;
                }
                if caller_on_key
                    .as_ref()
                    .is_some_and(|handler| handler.handle(key))
                {
                    return true;
                }
                match key.code {
                    KeyCode::Tab | KeyCode::BackTab if open => {
                        if let Some(cb) = on_open_change.as_ref() {
                            cb.emit(false);
                        }
                        false // Let normal focus traversal continue.
                    }
                    KeyCode::Esc if open => {
                        if let Some(cb) = on_open_change.as_ref() {
                            cb.emit(false);
                            true
                        } else {
                            false
                        }
                    }
                    KeyCode::Enter => {
                        let mut handled = false;
                        if let Some(cb) = on_commit.as_ref() {
                            let custom = !query.is_empty()
                                && match policy {
                                    ComboBoxCustomValue::Never => false,
                                    ComboBoxCustomValue::WhenNoSelection => {
                                        effective_highlight.is_none()
                                    }
                                    ComboBoxCustomValue::PreferQuery => true,
                                };
                            if custom {
                                cb.emit(ComboBoxCommitEvent {
                                    index: None,
                                    id: None,
                                    value: query.clone(),
                                    from_custom_value: true,
                                });
                                handled = true;
                            } else if let Some(index) = effective_highlight {
                                cb.emit(commit_option(&items[index], index));
                                handled = true;
                            }
                        }

                        if open && let Some(cb) = on_open_change.as_ref() {
                            cb.emit(false);
                            handled = true;
                        }

                        handled
                    }
                    _ => false,
                }
            }));
        }

        let mut list = combo
            .list_config
            .into_dropdown(height, combo.list_border_color)
            .items(
                filtered_indices
                    .iter()
                    .map(|&index| items[index].list_item().identified_by(index)),
            )
            .selected(list_selected)
            .width(combo.list_width.unwrap_or(combo.width))
            .disabled(combo.disabled)
            .focusable(false);
        list.viewport_rows = Some(viewport_rows);

        let fit_trigger_width = combo.match_input_width && combo.list_width.is_none();

        if let Some(empty_text) = combo.empty_text {
            list = list.empty_text(empty_text);
        }

        let sources = filtered_indices.clone();
        list = list.on_select(Callback::new(move |event: ListEvent| {
            if let Some(&index) = sources.get(event.index) {
                on_highlight.emit(index);
            }
        }));

        if combo.on_commit.is_some() || combo.on_open_change.is_some() {
            let filtered_indices = filtered_indices.clone();
            let on_commit = combo.on_commit.clone();
            let on_open_change = combo.on_open_change.clone();

            list = list.on_activate(Callback::new(move |event: ListEvent| {
                if let Some(source_index) = filtered_indices.get(event.index).copied()
                    && let Some(cb) = on_commit.as_ref()
                {
                    cb.emit(commit_option(&items[source_index], source_index));
                }
                if let Some(cb) = on_open_change.as_ref() {
                    cb.emit(false);
                }
            }));
        }

        let on_close = combo
            .on_open_change
            .unwrap_or_else(|| Callback::new(|_| {}));

        let mut popup = Popover::new()
            .animation(combo.animation.clone())
            .trigger(input)
            .capture_focus(false)
            .content(list)
            .trigger_semantics(TriggerSemantics::Picker)
            .open(open)
            .placement(combo.placement)
            .offset(combo.offset)
            .clamp(combo.clamp)
            .auto_flip(combo.auto_flip)
            .fit_trigger_width(fit_trigger_width)
            .min_trigger_width(false)
            .on_close(Callback::new(move |_| on_close.emit(false)));
        let selected = committed.is_some();
        popup.committed = committed;
        let mut element = Element::from(popup)
            .semantic_role(crate::automation::SemanticRole::ComboBox)
            .semantic_expanded(open)
            .semantic_selected(selected);
        if let Some(name) = combo.placeholder {
            element = element.semantic_default_name(name);
        }
        element
    }
}

fn commit_option(option: &Choice, index: usize) -> ComboBoxCommitEvent {
    ComboBoxCommitEvent {
        index: Some(index),
        id: option.id.clone(),
        value: option.label.clone(),
        from_custom_value: false,
    }
}

fn filtered_item_indices(items: &[Choice], query: &str) -> Vec<usize> {
    use crate::utils::matcher::{CaseMatching, MatchMode, Matcher, Normalization};
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    // Preserve literal substring matching, including runs of spaces.
    let mut matcher = Matcher::new(
        &query.replace(' ', "\\ "),
        MatchMode::Substring,
        CaseMatching::Ignore,
        Normalization::Smart,
    );
    let mut hits = Vec::new();
    items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| matcher.indices(&item.label, &mut hits).map(|_| index))
        .collect()
}

fn normalized_highlighted(
    highlighted: Option<usize>,
    selected: Option<usize>,
    filtered_indices: &[usize],
) -> Option<usize> {
    if filtered_indices.is_empty() {
        return None;
    }

    highlighted
        .filter(|index| filtered_indices.contains(index))
        .or_else(|| selected.filter(|index| filtered_indices.contains(index)))
        .or_else(|| filtered_indices.first().copied())
}

#[cfg(test)]
mod tests {
    use super::{filtered_item_indices, normalized_highlighted};

    #[test]
    fn filter_returns_all_for_empty_query() {
        let items = ["Alpha", "Beta", "Gamma"].map(super::Choice::plain);
        let filtered = filtered_item_indices(&items, "");
        assert_eq!(filtered, vec![0, 1, 2]);
    }

    #[test]
    fn filter_is_case_insensitive() {
        let items = ["Alpha", "Beta", "Gamma"].map(super::Choice::plain);
        let filtered = filtered_item_indices(&items, "AL");
        assert_eq!(filtered, vec![0]);
    }

    #[test]
    fn normalized_highlighted_prefers_explicit_highlight() {
        let filtered = vec![2, 4, 6];
        let resolved = normalized_highlighted(Some(4), Some(2), filtered.as_slice());
        assert_eq!(resolved, Some(4));
    }

    #[test]
    fn normalized_highlighted_falls_back_to_selected_then_first() {
        let filtered = vec![1, 3, 5];
        let resolved = normalized_highlighted(Some(2), Some(3), filtered.as_slice());
        assert_eq!(resolved, Some(3));

        let resolved = normalized_highlighted(Some(2), Some(4), filtered.as_slice());
        assert_eq!(resolved, Some(1));
    }
}
