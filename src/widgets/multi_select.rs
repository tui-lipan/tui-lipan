//! Multi-select widget.

use std::collections::BTreeSet;
use std::rc::Rc;
use std::sync::Arc;

use crate::widgets::choice::{IdControl, IdIndex};
use crate::widgets::list::ListItemSemantic;
use crate::{Choice, ChoiceEvent, ItemId};

use crate::callback::{Callback, KeyHandler};
use crate::core::element::Element;
use crate::core::event::{KeyCode, KeyEvent};
use crate::style::{BorderStyle, Length, Padding, ScrollbarConfig, Span, Style, StyleSlot};
use crate::widgets::{List, ListConfig, ListEvent, ListItem, ListItemLine};

/// A selectable source item for [`MultiSelect`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MultiSelectItem {
    /// Primary label.
    pub label: Arc<str>,
    /// Optional description.
    pub description: Option<Arc<str>>,
}

impl MultiSelectItem {
    /// Create a new item with label only.
    pub fn new(label: impl Into<Arc<str>>) -> Self {
        Self {
            label: label.into(),
            description: None,
        }
    }

    /// Set optional description.
    pub fn description(mut self, description: impl Into<Arc<str>>) -> Self {
        self.description = Some(description.into());
        self
    }
}

impl From<&'static str> for MultiSelectItem {
    fn from(value: &'static str) -> Self {
        Self::new(value)
    }
}

impl From<String> for MultiSelectItem {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<Arc<str>> for MultiSelectItem {
    fn from(value: Arc<str>) -> Self {
        Self::new(value)
    }
}

/// Placement for multi-select item descriptions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MultiSelectDescriptionPlacement {
    /// Render inline: `label - description`.
    #[default]
    Inline,
    /// Render in right-aligned slot on the primary line.
    Right,
    /// Render above the label.
    Above,
    /// Render below the label.
    Below,
}

/// Overflow policy for multi-select item descriptions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MultiSelectDescriptionOverflow {
    /// Keep descriptions on one visual line and truncate with ellipsis.
    #[default]
    Truncate,
    /// Wrap descriptions onto additional lines for above/below placement.
    Wrap,
}

/// Toggle event emitted by [`MultiSelect`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct MultiSelectToggleEvent {
    /// Source index that changed.
    pub index: usize,
    /// Whether the index became selected.
    pub selected: bool,
}

/// Selection change event emitted by [`MultiSelect`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MultiSelectChangeEvent {
    /// Checked IDs, including any controlled IDs currently outside the source.
    pub selected_ids: BTreeSet<ItemId>,
    /// Sorted set of selected source indices.
    pub selected_indices: Vec<usize>,
}

/// Commit event emitted by [`MultiSelect`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct MultiSelectCommitEvent {
    /// Checked IDs, including any controlled IDs currently outside the source.
    pub selected_ids: BTreeSet<ItemId>,
    /// Sorted set of selected source indices.
    pub selected_indices: Vec<usize>,
}

/// A controlled list widget for selecting multiple rows.
///
/// Checked rows are represented via [`ListItem::active`] internally, so the
/// symbol rendering priority from [`List`] applies:
/// `active_symbol` > `selection_symbol` > `unselected_symbol` > auto-spaces.
#[derive(Clone)]
pub struct MultiSelect {
    items: Arc<[MultiSelectItem]>,
    metadata: Rc<[(Option<ItemId>, bool)]>,
    checks: IdControl<BTreeSet<ItemId>>,
    cursor: IdControl,
    on_highlight_id: Option<Callback<ChoiceEvent>>,
    on_toggle_id: Option<Callback<(ChoiceEvent, bool)>>,
    highlighted: Option<usize>,
    selected_indices: Vec<usize>,
    max_selected: Option<usize>,
    title: Option<Arc<str>>,
    title_style: Style,
    width: Length,
    height: Length,
    list_config: ListConfig,
    /// Symbol shown on checked rows (maps to `List::active_symbol`).
    active_symbol: Option<Arc<str>>,
    active_symbol_style: Option<Style>,
    active_style: StyleSlot,
    /// Symbol shown on unchecked rows (maps to `List::unselected_symbol`).
    unselected_symbol: Option<Arc<str>>,
    description_style: Style,
    description_placement: MultiSelectDescriptionPlacement,
    description_overflow: MultiSelectDescriptionOverflow,
    description_selection: bool,
    disabled: bool,
    disabled_style: Style,
    empty_text: Option<Arc<str>>,
    focusable: bool,
    tab_stop: bool,
    on_focus: Option<Callback<()>>,
    on_blur: Option<Callback<()>>,
    on_key: Option<KeyHandler>,
    on_highlight: Option<Callback<usize>>,
    on_toggle: Option<Callback<MultiSelectToggleEvent>>,
    on_context_menu: Option<Callback<(ListEvent, crate::core::event::MouseEvent)>>,
    on_change: Option<Callback<MultiSelectChangeEvent>>,
    on_commit: Option<Callback<MultiSelectCommitEvent>>,
}

impl Default for MultiSelect {
    fn default() -> Self {
        Self {
            items: Arc::from([]),
            metadata: Rc::from([]),
            checks: Default::default(),
            cursor: Default::default(),
            on_highlight_id: None,
            on_toggle_id: None,
            highlighted: Some(0),
            selected_indices: Vec::new(),
            max_selected: None,
            title: None,
            title_style: Style::default(),
            width: Length::Flex(1),
            height: Length::Flex(1),
            list_config: ListConfig {
                border: false,
                border_style: BorderStyle::Plain,
                padding: Padding::default(),
                style: Style::default(),
                selection_style: StyleSlot::Inherit,
                unfocused_selection_style: StyleSlot::Inherit,
                selection_full_width: false,
                selection_symbol: Some("[ ] ".into()),
                selection_symbol_right: None,
                selection_symbol_style: None,
                unfocused_selection_symbol_style: None,
                symbol_column: true,
                gutter_gap: 0,
                gutter_for_non_selectable: false,
                item_horizontal_padding: Padding::default(),
                header_horizontal_padding: Padding::default(),
                empty_text_style: Style::default(),
                empty_text_padding: Padding::default(),
                item_hover_style: None,
                scrollbar: false,
                scrollbar_config: ScrollbarConfig::default(),
            },
            active_symbol: Some("[x] ".into()),
            active_symbol_style: None,
            active_style: StyleSlot::Inherit,
            unselected_symbol: Some("[ ] ".into()),
            description_style: Style::default(),
            description_placement: MultiSelectDescriptionPlacement::Inline,
            description_overflow: MultiSelectDescriptionOverflow::Truncate,
            description_selection: true,
            disabled: false,
            disabled_style: Style::default(),
            empty_text: None,
            focusable: true,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            on_key: None,
            on_highlight: None,
            on_toggle: None,
            on_context_menu: None,
            on_change: None,
            on_commit: None,
        }
    }
}

impl MultiSelect {
    /// Create a new multi-select list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set source items.
    pub fn items(mut self, items: impl IntoIterator<Item = impl Into<MultiSelectItem>>) -> Self {
        self.metadata = Rc::from([]);
        self.items = items.into_iter().map(Into::into).collect::<Vec<_>>().into();
        self
    }

    /// Set source items from a shared slice.
    pub fn items_arc(mut self, items: Arc<[MultiSelectItem]>) -> Self {
        self.metadata = Rc::from([]);
        self.items = items;
        self
    }

    /// Replace the source with choices carrying identity and availability.
    pub fn choices(mut self, choices: impl IntoIterator<Item = Choice>) -> Self {
        let (items, metadata): (Vec<_>, Vec<_>) = choices
            .into_iter()
            .map(|choice| {
                (
                    MultiSelectItem {
                        label: choice.label,
                        description: choice.description,
                    },
                    (choice.id, choice.disabled),
                )
            })
            .unzip();
        self.items = items.into();
        self.metadata = metadata.into();
        self
    }

    /// Control the checked set by ID, including an empty set.
    pub fn selected_ids(mut self, ids: impl IntoIterator<Item = ItemId>) -> Self {
        self.checks.by_id = Some(ids.into_iter().collect());
        self
    }

    /// Control the independent cursor by ID, including an empty cursor.
    pub fn highlighted_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.cursor.by_id = Some(id.into());
        self
    }

    /// Report the highlighted ID and source index.
    pub fn on_highlight_id(mut self, cb: Callback<ChoiceEvent>) -> Self {
        self.on_highlight_id = Some(cb);
        self
    }

    /// Report the toggled option and proposed checked state.
    pub fn on_toggle_id(mut self, cb: Callback<(ChoiceEvent, bool)>) -> Self {
        self.on_toggle_id = Some(cb);
        self
    }

    /// Set description style.
    pub fn description_style(mut self, style: Style) -> Self {
        self.description_style = style;
        self
    }

    /// Set description placement.
    pub fn description_placement(mut self, placement: MultiSelectDescriptionPlacement) -> Self {
        self.description_placement = placement;
        self
    }

    /// Control whether descriptions wrap or truncate.
    ///
    /// Wrapping applies to [`MultiSelectDescriptionPlacement::Above`] and
    /// [`MultiSelectDescriptionPlacement::Below`].
    /// [`MultiSelectDescriptionPlacement::Inline`] and
    /// [`MultiSelectDescriptionPlacement::Right`] always truncate to keep a
    /// single primary row.
    pub fn description_overflow(mut self, overflow: MultiSelectDescriptionOverflow) -> Self {
        self.description_overflow = overflow;
        self
    }

    /// Control whether selection highlight applies to description text.
    ///
    /// For [`MultiSelectDescriptionPlacement::Inline`], description shares the
    /// primary line, so this setting has no effect.
    pub fn description_selection(mut self, highlight: bool) -> Self {
        self.description_selection = highlight;
        self
    }

    /// Set highlighted source index.
    ///
    /// Pass `None` for no highlighted row. Bare integers still work via
    /// `From<T> for Option<T>` (`multi.highlighted(0)`).
    pub fn highlighted(mut self, highlighted: impl Into<Option<usize>>) -> Self {
        self.cursor.index_set = true;
        self.highlighted = highlighted.into();
        self
    }

    /// Set selected source indices.
    pub fn selected_indices(mut self, selected_indices: impl IntoIterator<Item = usize>) -> Self {
        self.checks.index_set = true;
        self.selected_indices = selected_indices.into_iter().collect();
        self
    }

    /// Cap how many items can be selected.
    pub fn max_selected(mut self, max_selected: usize) -> Self {
        self.max_selected = Some(max_selected);
        self
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set list title (visible when border is enabled).
    pub fn title(mut self, title: impl Into<Arc<str>>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set list title style.
    pub fn title_style(mut self, style: Style) -> Self {
        self.title_style = style;
        self
    }

    /// Set height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Set list config.
    pub fn list_config(mut self, config: ListConfig) -> Self {
        self.list_config = config;
        self
    }

    /// Set border visibility.
    pub fn border(mut self, border: bool) -> Self {
        self.list_config.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, style: BorderStyle) -> Self {
        self.list_config.border_style = style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.list_config.padding = padding.into();
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.list_config.style = style;
        self
    }

    /// Set highlighted-item style.
    pub fn selection_style(mut self, style: Style) -> Self {
        self.list_config.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed highlighted-item style.
    pub fn extend_selection_style(mut self, style: Style) -> Self {
        self.list_config.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed highlighted-item style.
    pub fn inherit_selection_style(mut self) -> Self {
        self.list_config.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set highlighted-item style slot directly for composite forwarding.
    pub fn selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.selection_style = slot;
        self
    }

    /// Set highlighted-item style while the list is not focused.
    pub fn unfocused_selection_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed highlighted-item style while the list is not focused.
    pub fn extend_unfocused_selection_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed highlighted-item style while the list is not focused.
    pub fn inherit_unfocused_selection_style(mut self) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set unfocused highlighted-item style slot directly for composite forwarding.
    pub fn unfocused_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.unfocused_selection_style = slot;
        self
    }

    /// Set whether highlighted row style should span full row width.
    pub fn selection_full_width(mut self, selection_full_width: bool) -> Self {
        self.list_config.selection_full_width = selection_full_width;
        self
    }

    /// Set hovered-item style.
    pub fn item_hover_style(mut self, style: Style) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Replace(style));
        self
    }

    /// Extend the themed hovered-item style.
    pub fn extend_item_hover_style(mut self, style: Style) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Extend(style));
        self
    }

    /// Inherit the themed hovered-item style.
    pub fn inherit_item_hover_style(mut self) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Inherit);
        self
    }

    /// Set hovered-item style slot directly for composite forwarding.
    pub fn item_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.item_hover_style = Some(slot);
        self
    }

    /// Set the symbol shown on the highlighted (focused) but unchecked row
    /// (default: `"[ ] "`).
    ///
    /// Defaults to the same bracket as `unselected_symbol` so the visual
    /// appearance is consistent across all unchecked rows. When the focused
    /// row is also checked, `active_symbol` takes priority and this is not shown.
    pub fn selection_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.list_config.selection_symbol = symbol.map(Into::into);
        self
    }

    /// Set the trailing selection symbol (right "pill" cap). Pairs with
    /// [`Self::selection_symbol`] and shares [`Self::selection_symbol_style`].
    pub fn selection_symbol_right(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.list_config.selection_symbol_right = symbol.map(Into::into);
        self
    }

    /// Set style for the highlight symbol.
    pub fn selection_symbol_style(mut self, style: Style) -> Self {
        self.list_config.selection_symbol_style = Some(style);
        self
    }

    /// Set style for the highlight symbol while the list is not focused.
    pub fn unfocused_selection_symbol_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_symbol_style = Some(style);
        self
    }

    /// Set the symbol shown on checked rows (default: `"[x] "`).
    ///
    /// Maps to [`List::active_symbol`] and takes priority over `selection_symbol`
    /// even when the row is also the focused cursor row.
    pub fn active_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.active_symbol = symbol.map(Into::into);
        self
    }

    /// Set style for the checked-row symbol.
    pub fn active_symbol_style(mut self, style: Style) -> Self {
        self.active_symbol_style = Some(style);
        self
    }

    /// Set style applied to checked rows.
    pub fn active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed checked-row style.
    pub fn extend_active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed checked-row style.
    pub fn inherit_active_style(mut self) -> Self {
        self.active_style = StyleSlot::Inherit;
        self
    }

    /// Set checked-row style slot directly for composite forwarding.
    pub fn active_style_slot(mut self, slot: StyleSlot) -> Self {
        self.active_style = slot;
        self
    }

    /// Set the symbol shown on unchecked rows (default: `"[ ] "`).
    ///
    /// Maps to [`List::unselected_symbol`]. Set to `None` to remove the
    /// prefix column entirely (items will be left-aligned without indentation).
    pub fn unselected_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.unselected_symbol = symbol.map(Into::into);
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Set disabled style.
    pub fn disabled_style(mut self, style: Style) -> Self {
        self.disabled_style = style;
        self
    }

    /// Control whether the list is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the list participates in tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the list gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the list loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    /// Set focused key handler. Returning `true` consumes the key before built-in toggle.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }

    /// Enable scrollbar.
    pub fn scrollbar(mut self, scrollbar: bool) -> Self {
        self.list_config.scrollbar = scrollbar;
        self
    }

    /// Set scrollbar configuration.
    pub fn scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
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

    /// Callback fired when the highlighted row changes.
    pub fn on_highlight(mut self, cb: Callback<usize>) -> Self {
        self.on_highlight = Some(cb);
        self
    }

    /// Handle a right-button press without changing selection or focus.
    /// The handler owns the full gesture. Mouse coordinates anchor an application-owned popup.
    pub fn on_context_menu(
        mut self,
        cb: Callback<(ListEvent, crate::core::event::MouseEvent)>,
    ) -> Self {
        self.on_context_menu = Some(cb);
        self
    }

    /// Callback fired when the current row toggles selected/unselected.
    pub fn on_toggle(mut self, cb: Callback<MultiSelectToggleEvent>) -> Self {
        self.on_toggle = Some(cb);
        self
    }

    /// Callback fired with the full selected set after toggles.
    pub fn on_change(mut self, cb: Callback<MultiSelectChangeEvent>) -> Self {
        self.on_change = Some(cb);
        self
    }

    /// Callback fired on Enter with the selected set.
    pub fn on_commit(mut self, cb: Callback<MultiSelectCommitEvent>) -> Self {
        self.on_commit = Some(cb);
        self
    }
}

impl From<MultiSelect> for Element {
    fn from(multi: MultiSelect) -> Self {
        let ids = IdIndex::new(
            "MultiSelect",
            multi.metadata.iter().map(|(id, _)| id.as_ref()),
        );
        multi.checks.check("MultiSelect");
        let controlled = multi.checks.by_id.is_some() || multi.cursor.by_id.is_some();
        let indices = match &multi.checks.by_id {
            Some(checked) => checked.iter().filter_map(|id| ids.get(id)).collect(),
            None => multi.selected_indices,
        };
        let selected_indices = normalize_selected_indices(indices, multi.items.len());
        let selected_ids = multi.checks.by_id.unwrap_or_else(|| {
            selected_indices
                .iter()
                .filter_map(|&index| multi.metadata.get(index)?.0.clone())
                .collect()
        });
        let highlighted = multi.cursor.resolve(
            &ids,
            normalized_highlighted(multi.highlighted, multi.items.len()),
        );

        let list_items = multi
            .items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let is_checked = selected_indices.binary_search(&index).is_ok();
                let mut row = multi_select_list_item(
                    item,
                    is_checked,
                    multi.description_style,
                    multi.description_placement,
                    multi.description_overflow,
                    multi.description_selection,
                );
                if let Some((id, disabled)) = multi.metadata.get(index) {
                    row.id = id.clone();
                    row.disabled = *disabled;
                }
                row.disabled |= controlled && row.id.as_ref().and_then(|id| ids.get(id)).is_none();
                row
            })
            .collect::<Vec<_>>();
        let highlighted = if multi.cursor.by_id.is_some() {
            highlighted.filter(|&index| List::is_selectable_index(&list_items, index))
        } else {
            highlighted.and_then(|index| List::nearest_selectable_index(&list_items, index))
        };

        let mut list = List::new()
            .items(list_items)
            .selected(highlighted)
            .activate_on_click(false)
            .border(multi.list_config.border)
            .border_style(multi.list_config.border_style)
            .padding(multi.list_config.padding)
            .style(multi.list_config.style)
            .selection_full_width(multi.list_config.selection_full_width)
            .selection_symbol(multi.list_config.selection_symbol)
            .selection_symbol_right(multi.list_config.selection_symbol_right)
            .symbol_column(multi.list_config.symbol_column)
            .gutter_gap(multi.list_config.gutter_gap)
            .gutter_for_non_selectable(multi.list_config.gutter_for_non_selectable)
            .active_symbol(multi.active_symbol)
            .active_style_slot(multi.active_style)
            .unselected_symbol(multi.unselected_symbol)
            .scrollbar(multi.list_config.scrollbar)
            .scrollbar_config(multi.list_config.scrollbar_config)
            .title_style(multi.title_style)
            .width(multi.width)
            .height(multi.height)
            .disabled(multi.disabled)
            .disabled_style(multi.disabled_style)
            .focusable(multi.focusable)
            .tab_stop(multi.tab_stop)
            .item_horizontal_padding(multi.list_config.item_horizontal_padding)
            .header_horizontal_padding(multi.list_config.header_horizontal_padding)
            .empty_text_style(multi.list_config.empty_text_style)
            .empty_text_padding(multi.list_config.empty_text_padding);
        list = list
            .selection_style_slot(multi.list_config.selection_style)
            .unfocused_selection_style_slot(multi.list_config.unfocused_selection_style)
            .item_hover_style_slot(
                multi
                    .list_config
                    .item_hover_style
                    .unwrap_or(multi.list_config.selection_style),
            );

        if let Some(cb) = multi.on_context_menu.clone() {
            list = list.on_context_menu(cb);
        }
        if let Some(cb) = multi.on_focus.clone() {
            list = list.on_focus(cb);
        }
        if let Some(cb) = multi.on_blur.clone() {
            list = list.on_blur(cb);
        }

        if let Some(style) = multi.list_config.selection_symbol_style {
            list = list.selection_symbol_style(style);
        }
        if let Some(style) = multi.list_config.unfocused_selection_symbol_style {
            list = list.unfocused_selection_symbol_style(style);
        }
        if let Some(style) = multi.active_symbol_style {
            list = list.active_symbol_style(style);
        }
        if let Some(title) = multi.title {
            list = list.title(title);
        }
        if let Some(empty_text) = multi.empty_text {
            list = list.empty_text(empty_text);
        }

        if let Some(cb) = multi.on_highlight.clone() {
            list = list.on_select(Callback::new(move |event: ListEvent| cb.emit(event.index)));
        }

        if let Some(cb) = multi.on_highlight_id {
            list = list.on_select_id(cb);
        }

        // Space and pointer activation propose the same change. The full ID set
        // survives a filter, including for limit checks and Enter commits.
        let can_toggle =
            multi.on_toggle.is_some() || multi.on_toggle_id.is_some() || multi.on_change.is_some();
        let toggle = if !multi.disabled && can_toggle {
            let rows = list.items.clone();
            let indices = selected_indices.clone();
            let checked = selected_ids.clone();
            let hidden = checked.len().saturating_sub(indices.len());
            let limit = multi.max_selected.map(|limit| limit.saturating_sub(hidden));
            let toggle = Callback::new(move |index: usize| {
                let Some(row) = rows.get(index).filter(|row| row.is_selectable()) else {
                    return;
                };
                let Some((next, selected)) = toggle_selection(&indices, index, limit) else {
                    return;
                };
                if let Some(cb) = &multi.on_toggle {
                    cb.emit(MultiSelectToggleEvent { index, selected });
                }
                if let Some(cb) = &multi.on_toggle_id {
                    cb.emit((
                        ChoiceEvent {
                            index,
                            id: row.id.clone(),
                        },
                        selected,
                    ));
                }
                if let Some(cb) = &multi.on_change {
                    let mut next_ids = checked.clone();
                    if let Some(id) = &row.id {
                        if selected {
                            next_ids.insert(id.clone());
                        } else {
                            next_ids.remove(id);
                        }
                    }
                    cb.emit(MultiSelectChangeEvent {
                        selected_indices: next,
                        selected_ids: next_ids,
                    });
                }
            });
            let click = toggle.clone();
            list = list.on_item_click(Callback::new(move |event: ListEvent| {
                click.emit(event.index)
            }));
            Some(toggle)
        } else {
            None
        };

        if !multi.disabled && (multi.on_commit.is_some() || can_toggle) {
            list = list.on_key(KeyHandler::new(move |key: KeyEvent| {
                if multi
                    .on_key
                    .as_ref()
                    .is_some_and(|handler| handler.handle(key))
                {
                    return true;
                }
                if key.is(KeyCode::Enter)
                    && let Some(cb) = &multi.on_commit
                {
                    cb.emit(MultiSelectCommitEvent {
                        selected_indices: selected_indices.clone(),
                        selected_ids: selected_ids.clone(),
                    });
                    return true;
                }
                if key.code == KeyCode::Char(' ')
                    && let (Some(toggle), Some(index)) = (&toggle, highlighted)
                {
                    toggle.emit(index);
                    return true;
                }
                false
            }));
        } else if let Some(handler) = multi.on_key {
            list = list.on_key(handler);
        }

        list.into()
    }
}

fn multi_select_list_item(
    item: &MultiSelectItem,
    checked: bool,
    description_style: Style,
    description_placement: MultiSelectDescriptionPlacement,
    description_overflow: MultiSelectDescriptionOverflow,
    description_selection: bool,
) -> ListItem {
    let overflow = effective_description_overflow(description_placement, description_overflow);

    let list_item = if let Some(description) = &item.description {
        match description_placement {
            MultiSelectDescriptionPlacement::Inline => ListItem::from_spans([
                Span::new(item.label.clone()),
                Span::new(" - ").style(description_style),
                Span::new(description.clone()).style(description_style),
            ]),
            MultiSelectDescriptionPlacement::Right => ListItem::new(item.label.clone())
                .description_spans([
                    Span::new(" ").style(description_style),
                    Span::new(description.clone()).style(description_style),
                ])
                .primary_selection_description(true)
                .primary_hover_description(true)
                .primary_truncate_description_first(true),
            MultiSelectDescriptionPlacement::Above => {
                ListItem::from_spans([Span::new(description.clone()).style(description_style)])
                    .primary_selection_label(description_selection)
                    .primary_selection_description(description_selection)
                    .primary_hover_label(description_selection)
                    .primary_hover_description(description_selection)
                    .primary_wrap_label(matches!(overflow, MultiSelectDescriptionOverflow::Wrap))
                    .symbol_line(1)
                    .line(ListItemLine::new(item.label.clone()))
            }
            MultiSelectDescriptionPlacement::Below => ListItem::new(item.label.clone()).line(
                ListItemLine::new(description.clone())
                    .style(description_style)
                    .selection_label(description_selection)
                    .selection_description(description_selection)
                    .hover_label(description_selection)
                    .hover_description(description_selection)
                    .wrap_label(matches!(overflow, MultiSelectDescriptionOverflow::Wrap)),
            ),
        }
    } else {
        ListItem::new(item.label.clone())
    };

    use crate::automation::SemanticChecked;
    list_item.active(checked).with_semantic(ListItemSemantic {
        name: Some(item.label.clone()),
        description: item.description.clone(),
        checked: Some(if checked {
            SemanticChecked::True
        } else {
            SemanticChecked::False
        }),
        ..Default::default()
    })
}

fn effective_description_overflow(
    placement: MultiSelectDescriptionPlacement,
    overflow: MultiSelectDescriptionOverflow,
) -> MultiSelectDescriptionOverflow {
    match placement {
        MultiSelectDescriptionPlacement::Above | MultiSelectDescriptionPlacement::Below => overflow,
        MultiSelectDescriptionPlacement::Inline | MultiSelectDescriptionPlacement::Right => {
            MultiSelectDescriptionOverflow::Truncate
        }
    }
}

fn normalized_highlighted(highlighted: Option<usize>, len: usize) -> Option<usize> {
    if len == 0 {
        None
    } else {
        highlighted.map(|index| index.min(len.saturating_sub(1)))
    }
}

fn normalize_selected_indices(mut selected_indices: Vec<usize>, len: usize) -> Vec<usize> {
    selected_indices.retain(|index| *index < len);
    selected_indices.sort_unstable();
    selected_indices.dedup();
    selected_indices
}

fn toggle_selection(
    selected_indices: &[usize],
    index: usize,
    max_selected: Option<usize>,
) -> Option<(Vec<usize>, bool)> {
    let mut next = selected_indices.to_vec();

    match next.binary_search(&index) {
        Ok(index) => {
            next.remove(index);
            Some((next, false))
        }
        Err(insert_index) => {
            if let Some(limit) = max_selected
                && next.len() >= limit
            {
                return None;
            }
            next.insert(insert_index, index);
            Some((next, true))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        MultiSelectDescriptionOverflow, MultiSelectDescriptionPlacement, MultiSelectItem,
        multi_select_list_item, normalize_selected_indices, toggle_selection,
    };
    use crate::style::Style;

    #[test]
    fn normalize_selected_indices_sorts_and_dedups() {
        let selected = normalize_selected_indices(vec![4, 2, 2, 9, 1], 5);
        assert_eq!(selected, vec![1, 2, 4]);
    }

    #[test]
    fn toggle_selection_adds_and_removes() {
        let (selected, added) = toggle_selection(&[1, 3], 2, None).expect("should toggle");
        assert!(added);
        assert_eq!(selected, vec![1, 2, 3]);

        let (selected, added) = toggle_selection(&[1, 2, 3], 2, None).expect("should toggle");
        assert!(!added);
        assert_eq!(selected, vec![1, 3]);
    }

    #[test]
    fn toggle_selection_respects_limit() {
        let toggled = toggle_selection(&[0, 1], 2, Some(2));
        assert!(toggled.is_none());
    }

    #[test]
    fn above_description_keeps_label_on_secondary_line() {
        let item = MultiSelectItem::new("Label").description("Desc");
        let rendered = multi_select_list_item(
            &item,
            false,
            Style::default(),
            MultiSelectDescriptionPlacement::Above,
            MultiSelectDescriptionOverflow::Truncate,
            false,
        );

        let primary: String = rendered
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();
        let secondary: String = rendered.extra_lines[0]
            .spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect();

        assert_eq!(primary, "Desc");
        assert_eq!(secondary, "Label");
    }

    #[test]
    fn right_description_always_highlights_and_hovers() {
        let item = MultiSelectItem::new("Label").description("Desc");
        let rendered = multi_select_list_item(
            &item,
            false,
            Style::default(),
            MultiSelectDescriptionPlacement::Right,
            MultiSelectDescriptionOverflow::Wrap,
            false,
        );

        assert!(rendered.primary_selection_description);
        assert!(rendered.primary_hover_description);
        assert!(!rendered.description_spans.is_empty());
        assert_eq!(rendered.description_spans[0].content.as_ref(), " ");
    }

    #[test]
    fn below_wrap_sets_wrap_label_flag() {
        let item = MultiSelectItem::new("Label").description("Desc");
        let rendered = multi_select_list_item(
            &item,
            false,
            Style::default(),
            MultiSelectDescriptionPlacement::Below,
            MultiSelectDescriptionOverflow::Wrap,
            true,
        );

        assert_eq!(rendered.extra_lines.len(), 1);
        assert!(rendered.extra_lines[0].wrap_label);
    }

    #[test]
    fn items_arc_preserves_shared_slice() {
        use super::MultiSelect;
        use std::sync::Arc;

        let items: Arc<[MultiSelectItem]> =
            Arc::from([MultiSelectItem::new("a"), MultiSelectItem::new("b")]);
        let multi = MultiSelect::new().items_arc(Arc::clone(&items));
        assert!(Arc::ptr_eq(&multi.items, &items));
    }
}
