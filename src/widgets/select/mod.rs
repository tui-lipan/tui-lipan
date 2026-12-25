//! Select widget.

use crate::animation::VisibilityAnimation;
use std::rc::Rc;
use std::sync::Arc;

use crate::ItemId;
use crate::callback::{Callback, KeyHandler};
use crate::core::element::Element;
use crate::core::event::{KeyCode, KeyEvent, MouseEvent};
use crate::style::{Align, BorderStyle, Length, Padding, Paint, ScrollbarConfig, Style, StyleSlot};
use crate::widgets::button::ButtonVariant;
use crate::widgets::choice::{Choice, IdControl, IdIndex};
use crate::widgets::popover::TriggerSemantics;
use crate::widgets::scroll::{
    ScrollAction, ScrollKeymap, has_command_modifier, scroll_action_from_key,
};
use crate::widgets::{
    Button, List, ListConfig, ListEvent, ListItem, Popover, PopoverPlacement, ZStack,
};

/// Selection event emitted by [`Select`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct SelectEvent {
    /// Application ID of the option, when supplied.
    pub id: Option<ItemId>,
    /// Selected option index.
    pub index: usize,
    /// Selected option label.
    pub label: Arc<str>,
}

/// A dropdown select widget (expands in-place).
#[derive(Clone)]
pub struct Select {
    pub(crate) options: Vec<Choice>,
    identity: IdControl,
    selected: Option<usize>,
    pub(crate) placeholder: Arc<str>,
    pub(crate) expanded: bool,
    pub(crate) animation: Option<VisibilityAnimation>,
    pub(crate) on_toggle: Option<Callback<bool>>,
    pub(crate) on_select: Option<Callback<SelectEvent>>,
    pub(crate) width: Length,
    pub(crate) disabled: bool,
    pub(crate) button_variant: ButtonVariant,
    pub(crate) button_padding: Option<Padding>,
    pub(crate) button_align: Option<Align>,
    pub(crate) button_style: Style,
    pub(crate) button_hover_style: StyleSlot,
    pub(crate) button_focus_style: StyleSlot,
    pub(crate) button_disabled_style: Style,
    pub(crate) button_border_style: BorderStyle,
    pub(crate) button_hover_border_style: Option<BorderStyle>,
    pub(crate) button_focus_border_style: Option<BorderStyle>,
    pub(crate) button_open_suffix: Option<Arc<str>>,
    pub(crate) button_closed_suffix: Option<Arc<str>>,
    pub(crate) button_suffix_style: Style,
    pub(crate) list_title: Option<Arc<str>>,
    pub(crate) list_title_style: Style,
    pub(crate) list_config: ListConfig,

    pub(crate) list_width: Option<Length>,
    pub(crate) list_height: Option<Length>,
    pub(crate) list_border_color: Option<Paint>,
    pub(crate) match_button_width: bool,
    pub(crate) list_empty_text: Option<Arc<str>>,
    pub(crate) list_disabled_style: Style,
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) on_focus: Option<Callback<()>>,
    pub(crate) on_blur: Option<Callback<()>>,
    pub(crate) on_key: Option<KeyHandler>,
}

impl Default for Select {
    fn default() -> Self {
        Self {
            options: Vec::new(),
            identity: Default::default(),
            selected: None,
            placeholder: "Select...".into(),
            expanded: false,
            animation: None,
            on_toggle: None,
            on_select: None,
            width: Length::Auto,
            disabled: false,
            button_variant: ButtonVariant::Outlined,
            button_padding: None,
            button_align: None,
            button_style: Style::default(),
            button_hover_style: StyleSlot::Inherit,
            button_focus_style: StyleSlot::Inherit,
            button_disabled_style: Style::default(),
            button_border_style: BorderStyle::Plain,
            button_hover_border_style: None,
            button_focus_border_style: None,
            button_open_suffix: None,
            button_closed_suffix: None,
            button_suffix_style: Style::default(),
            list_title: None,
            list_title_style: Style::default(),
            list_config: ListConfig::dropdown().selection_symbol(Some("> ")),
            list_border_color: None,
            list_width: None,
            list_height: None,
            match_button_width: false,
            list_empty_text: None,
            list_disabled_style: Style::default(),
            focusable: true,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            on_key: None,
        }
    }
}

impl Select {
    /// Animate popup content using shared visibility timing and effects.
    /// Root-portal scope only; the trigger remains active while content closes.
    pub fn animation(mut self, animation: impl Into<Option<VisibilityAnimation>>) -> Self {
        self.animation = animation.into();
        self
    }

    /// Create a new select.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set options.
    pub fn options(mut self, options: impl IntoIterator<Item = impl Into<Arc<str>>>) -> Self {
        self.options = options.into_iter().map(Choice::plain).collect();
        self
    }

    /// Replace the source with options carrying identity, detail and availability.
    pub fn choices(mut self, choices: impl IntoIterator<Item = Choice>) -> Self {
        self.options = choices.into_iter().collect();
        self
    }

    /// Control the committed option by ID. Even `None` overrides an index.
    pub fn selected_id(mut self, id: impl Into<Option<ItemId>>) -> Self {
        self.identity.by_id = Some(id.into());
        self
    }

    /// Set selected index.
    ///
    /// Pass `None` for no current selection (shows `placeholder`). Bare integers
    /// still work via `From<T> for Option<T>` (`select.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.identity.index_set = true;
        self.selected = selected.into();
        self
    }

    /// Set the text shown while nothing is chosen. It also names the control for assistive tools,
    /// unless a field label or [`Element::semantic_name`] does.
    pub fn placeholder(mut self, placeholder: impl Into<Arc<str>>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Set expanded state.
    pub fn expanded(mut self, expanded: bool) -> Self {
        self.expanded = expanded;
        self
    }

    /// Set toggle callback.
    pub fn on_toggle(mut self, cb: Callback<bool>) -> Self {
        self.on_toggle = Some(cb);
        self
    }

    /// Set selection callback fired when the user picks an option.
    pub fn on_select(mut self, cb: Callback<SelectEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Set width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Set disabled state.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Control whether the trigger button is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the trigger button participates in tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the trigger button gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the trigger button loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    /// Set focused key handler. Returning `true` consumes the key before built-in navigation.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
        self
    }

    /// Set button variant.
    pub fn button_variant(mut self, variant: ButtonVariant) -> Self {
        self.button_variant = variant;
        self
    }

    /// Set the trigger button's padding, replacing the button's default.
    pub fn button_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.button_padding = Some(padding.into());
        self
    }

    /// Set the trigger label's horizontal alignment within a wider trigger (the button's default:
    /// centered).
    pub fn button_align(mut self, align: Align) -> Self {
        self.button_align = Some(align);
        self
    }

    /// Set button style.
    pub fn button_style(mut self, style: Style) -> Self {
        self.button_style = style;
        self
    }

    /// Set button hover style.
    pub fn button_hover_style(mut self, style: Style) -> Self {
        self.button_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed button hover style.
    pub fn extend_button_hover_style(mut self, style: Style) -> Self {
        self.button_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed button hover style.
    pub fn inherit_button_hover_style(mut self) -> Self {
        self.button_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set button hover style slot directly for composite forwarding.
    pub fn button_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.button_hover_style = slot;
        self
    }

    /// Set button focus style.
    pub fn button_focus_style(mut self, style: Style) -> Self {
        self.button_focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed button focus style.
    pub fn extend_button_focus_style(mut self, style: Style) -> Self {
        self.button_focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed button focus style.
    pub fn inherit_button_focus_style(mut self) -> Self {
        self.button_focus_style = StyleSlot::Inherit;
        self
    }

    /// Set button focus style slot directly for composite forwarding.
    pub fn button_focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.button_focus_style = slot;
        self
    }

    /// Set button disabled style.
    pub fn button_disabled_style(mut self, style: Style) -> Self {
        self.button_disabled_style = style;
        self
    }

    /// Set button border style (used for outlined variant).
    pub fn button_border_style(mut self, style: BorderStyle) -> Self {
        self.button_border_style = style;
        self
    }

    /// Set button border style while hovered.
    pub fn button_hover_border_style(mut self, style: BorderStyle) -> Self {
        self.button_hover_border_style = Some(style);
        self
    }

    /// Set button border style while focused.
    pub fn button_focus_border_style(mut self, style: BorderStyle) -> Self {
        self.button_focus_border_style = Some(style);
        self
    }

    /// Set suffix shown when dropdown is open.
    pub fn button_open_suffix(mut self, suffix: impl Into<Arc<str>>) -> Self {
        self.button_open_suffix = Some(suffix.into());
        self
    }

    /// Set suffix shown when dropdown is closed.
    pub fn button_closed_suffix(mut self, suffix: impl Into<Arc<str>>) -> Self {
        self.button_closed_suffix = Some(suffix.into());
        self
    }

    /// Set suffix style.
    pub fn button_suffix_style(mut self, style: Style) -> Self {
        self.button_suffix_style = style;
        self
    }

    /// Set dropdown title.
    pub fn list_title(mut self, title: impl Into<Arc<str>>) -> Self {
        self.list_title = Some(title.into());
        self
    }

    /// Set dropdown title style.
    pub fn list_title_style(mut self, style: Style) -> Self {
        self.list_title_style = style;
        self
    }

    /// Set list config.
    pub fn list_config(mut self, config: ListConfig) -> Self {
        self.list_config = config;
        self
    }

    /// Set list border.
    pub fn list_border(mut self, border: bool) -> Self {
        self.list_config.border = border;
        self
    }

    /// Set list border style.
    pub fn list_border_style(mut self, style: BorderStyle) -> Self {
        self.list_config.border_style = style;
        self
    }

    /// Override the theme's border color without changing the option text.
    pub fn list_border_color(mut self, color: impl Into<Paint>) -> Self {
        self.list_border_color = Some(color.into());
        self
    }

    /// Set list padding.
    pub fn list_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.list_config.padding = padding.into();
        self
    }

    /// Set list style.
    pub fn list_style(mut self, style: Style) -> Self {
        self.list_config.style = style;
        self
    }

    /// Set list highlight style.
    pub fn list_selection_style(mut self, style: Style) -> Self {
        self.list_config.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed dropdown highlight style.
    pub fn extend_list_selection_style(mut self, style: Style) -> Self {
        self.list_config.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed dropdown highlight style.
    pub fn inherit_list_selection_style(mut self) -> Self {
        self.list_config.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set list highlight style slot directly for composite forwarding.
    pub fn list_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.selection_style = slot;
        self
    }

    /// Set dropdown highlight style while the list is not focused.
    pub fn list_unfocused_selection_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed dropdown highlight style while the list is not focused.
    pub fn extend_list_unfocused_selection_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed dropdown highlight style while the list is not focused.
    pub fn inherit_list_unfocused_selection_style(mut self) -> Self {
        self.list_config.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set list unfocused highlight style slot directly for composite forwarding.
    pub fn list_unfocused_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.unfocused_selection_style = slot;
        self
    }

    /// Set whether selection style spans full list row width.
    pub fn list_selection_full_width(mut self, full_width: bool) -> Self {
        self.list_config.selection_full_width = full_width;
        self
    }

    /// Set list highlight symbol.
    pub fn list_selection_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.list_config.selection_symbol = symbol.map(Into::into);
        self
    }

    /// Set the trailing list selection symbol (right "pill" cap). Pairs with
    /// [`Self::list_selection_symbol`] and shares the selection symbol style.
    pub fn list_selection_symbol_right(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.list_config.selection_symbol_right = symbol.map(Into::into);
        self
    }

    /// Set list highlight symbol style.
    pub fn list_selection_symbol_style(mut self, style: Style) -> Self {
        self.list_config.selection_symbol_style = Some(style);
        self
    }

    /// Set list highlight symbol style while the list is not focused.
    pub fn list_unfocused_selection_symbol_style(mut self, style: Style) -> Self {
        self.list_config.unfocused_selection_symbol_style = Some(style);
        self
    }

    /// Set list hover style.
    pub fn list_hover_style(mut self, style: Style) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Replace(style));
        self
    }

    /// Extend the themed list hover style.
    pub fn extend_list_hover_style(mut self, style: Style) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Extend(style));
        self
    }

    /// Inherit the themed list hover style.
    pub fn inherit_list_hover_style(mut self) -> Self {
        self.list_config.item_hover_style = Some(StyleSlot::Inherit);
        self
    }

    /// Set list hover style slot directly for composite forwarding.
    pub fn list_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.list_config.item_hover_style = Some(slot);
        self
    }

    /// Set list width.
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

    /// Force dropdown width to exactly match trigger button width.
    pub fn match_button_width(mut self, match_button_width: bool) -> Self {
        self.match_button_width = match_button_width;
        self
    }

    /// Enable list scrollbar.
    pub fn list_scrollbar(mut self, scrollbar: bool) -> Self {
        self.list_config.scrollbar = scrollbar;
        self
    }

    /// Set list scrollbar configuration.
    pub fn list_scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.list_config.scrollbar_config = config;
        self
    }

    /// Set dropdown empty text.
    pub fn list_empty_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.list_empty_text = Some(text.into());
        self
    }

    /// Set dropdown empty text style.
    pub fn list_empty_text_style(mut self, style: Style) -> Self {
        self.list_config.empty_text_style = style;
        self
    }

    /// Set dropdown disabled style.
    pub fn list_disabled_style(mut self, style: Style) -> Self {
        self.list_disabled_style = style;
        self
    }
}

impl From<Select> for Element {
    fn from(mut select: Select) -> Self {
        let ids = IdIndex::choices(
            "Select",
            &mut select.options,
            select.identity.by_id.is_some(),
        );
        select.selected = select.identity.resolve(&ids, select.selected);
        let committed = select
            .selected
            .and_then(|index| select.options.get(index))
            .map(|option| (option.label.clone(), option.disabled));
        let label = committed
            .as_ref()
            .map_or_else(|| select.placeholder.clone(), |(label, _)| label.clone());
        let semantic_selected = committed.is_some();
        let semantic_expanded = select.expanded && !select.disabled;

        let mut button = Button::new(label)
            .variant(select.button_variant)
            .width(select.width)
            .style(if matches!(committed, Some((_, true))) {
                select.button_style.dim()
            } else {
                select.button_style
            })
            .hover_style_slot(select.button_hover_style)
            .focus_style_slot(select.button_focus_style)
            .disabled_style(select.button_disabled_style)
            .disabled(select.disabled)
            .focusable(select.focusable)
            .tab_stop(select.tab_stop);

        if let Some(padding) = select.button_padding {
            button = button.padding(padding);
        }
        if let Some(align) = select.button_align {
            button = button.align(align);
        }
        if let Some(cb) = select.on_focus.clone() {
            button = button.on_focus(cb);
        }
        if let Some(cb) = select.on_blur.clone() {
            button = button.on_blur(cb);
        }

        if matches!(select.button_variant, ButtonVariant::Outlined) {
            button = button.border_style(select.button_border_style);
        }
        if let Some(style) = select.button_hover_border_style {
            button = button.hover_border_style(Some(style));
        }
        if let Some(style) = select.button_focus_border_style {
            button = button.focus_border_style(Some(style));
        }

        let suffix = if select.expanded {
            select.button_open_suffix.clone()
        } else {
            select.button_closed_suffix.clone()
        };
        if let Some(suffix) = suffix {
            button = button
                .shortcut(suffix)
                .shortcut_style(select.button_suffix_style);
        }

        if let Some(cb) = select.on_toggle.clone()
            && !select.disabled
        {
            let expanded = select.expanded;
            button = button.on_click(Callback::new(move |_: MouseEvent| cb.emit(!expanded)));
        }

        let options: Arc<[Choice]> = select.options.into();
        let items: Rc<[ListItem]> = options.iter().map(Choice::list_item).collect();

        let height = select
            .list_config
            .dropdown_height(options.len(), select.list_height);
        if !select.disabled {
            if select.expanded {
                let on_toggle = select.on_toggle.clone();
                let caller_on_key = select.on_key.clone();
                button = button.on_key(KeyHandler::new(move |key: KeyEvent| {
                    if caller_on_key
                        .as_ref()
                        .is_some_and(|handler| handler.handle(key))
                    {
                        return true;
                    }

                    if key.code == KeyCode::Esc
                        && let Some(toggle) = &on_toggle
                    {
                        toggle.emit(false);
                        return true;
                    }

                    false
                }));
            } else {
                let options = options.clone();
                let selected = select.selected;
                let items = items.clone();
                let on_select = select.on_select.clone();
                let caller_on_key = select.on_key.clone();
                let page_size = select.list_config.dropdown_page_size(height, options.len());
                button = button.on_key(KeyHandler::new(move |key: KeyEvent| {
                    if caller_on_key
                        .as_ref()
                        .is_some_and(|handler| handler.handle(key))
                    {
                        return true;
                    }

                    let next = if let Some(action) = closed_trigger_action(&key, page_size) {
                        next_closed_selection(selected, &items, action)
                    } else if let Some(index) = typeahead(&items, selected, key) {
                        Some(index)
                    } else {
                        return false;
                    };

                    if let Some(next) = next
                        && let Some(cb) = &on_select
                        && let Some(option) = options.get(next)
                    {
                        cb.emit(SelectEvent {
                            index: next,
                            label: option.label.clone(),
                            id: option.id.clone(),
                        });
                    }

                    true
                }));
            }
        } else if let Some(handler) = select.on_key {
            button = button.on_key(handler);
        }

        let mut list = select
            .list_config
            .into_dropdown(height, select.list_border_color)
            .items_rc(items)
            .selected(select.selected)
            .title_style(select.list_title_style)
            .width(select.list_width.unwrap_or(select.width))
            .disabled_style(select.list_disabled_style)
            .disabled(select.disabled);

        list.exact_selection = true;
        if let Some(title) = select.list_title {
            list = list.title(title);
        }
        if let Some(empty_text) = select.list_empty_text {
            list = list.empty_text(empty_text);
        }

        if select.on_select.is_some() || select.on_toggle.is_some() {
            let on_select = select.on_select.clone();
            let on_toggle = select.on_toggle.clone();
            list = list.on_activate(Callback::new(move |ev: ListEvent| {
                if let Some(cb) = &on_select
                    && let Some(option) = options.get(ev.index).filter(|item| !item.disabled)
                {
                    cb.emit(SelectEvent {
                        index: ev.index,
                        label: option.label.clone(),
                        id: option.id.clone(),
                    });
                }
                if let Some(toggle) = &on_toggle {
                    toggle.emit(false);
                }
            }));
        }

        let overlay = ZStack::new().child(crate::child(
            || SelectList,
            SelectListProps {
                list: Rc::new(list),
                selected: select.selected,
                identity: select.identity.by_id,
                expanded: select.expanded,
            },
        ));
        let mut popover = Popover::new()
            .animation(select.animation.clone())
            .trigger(button)
            .content(overlay)
            .trigger_semantics(TriggerSemantics::Picker)
            .open(select.expanded && !select.disabled)
            .fit_trigger_width(select.match_button_width && select.list_width.is_none())
            .placement(PopoverPlacement::BelowStart);

        if let Some(cb) = select.on_toggle.clone() {
            popover = popover.on_close(Callback::new(move |_| cb.emit(false)));
        }

        popover.committed = committed;
        Element::from(popover)
            .semantic_role(crate::automation::SemanticRole::ComboBox)
            .semantic_default_name(select.placeholder)
            .semantic_selected(semantic_selected)
            .semantic_expanded(semantic_expanded)
    }
}

// Track popup keyboard highlight internally across renders so moving with
// arrows does not fire `Select::on_select` until the user commits a pick.
#[derive(Clone)]
struct SelectListProps {
    list: Rc<List>,
    identity: Option<Option<ItemId>>,
    selected: Option<usize>,
    expanded: bool,
}

impl PartialEq for SelectListProps {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.list, &other.list)
            && self.identity == other.identity
            && self.selected == other.selected
            && self.expanded == other.expanded
    }
}

struct SelectList;

enum Highlight {
    Initial,
    Index(usize),
    Id(ItemId),
}

impl crate::Component for SelectList {
    type Properties = SelectListProps;
    type State = Highlight;
    type Message = usize;

    fn create_state(&self, _: &Self::Properties) -> Self::State {
        Highlight::Initial
    }

    fn on_props_changed(
        &mut self,
        old: &Self::Properties,
        ctx: &mut crate::Context<Self>,
    ) -> crate::Update {
        if (!old.expanded && ctx.props.expanded)
            || old.identity != ctx.props.identity
            || (ctx.props.identity.is_none() && old.selected != ctx.props.selected)
        {
            ctx.state = Highlight::Initial;
        }
        crate::Update::render()
    }

    fn update(&mut self, index: usize, ctx: &mut crate::Context<Self>) -> crate::Update {
        ctx.state = match &ctx.props.identity {
            Some(_) => ctx
                .props
                .list
                .items
                .get(index)
                .and_then(|item| item.id.clone())
                .map_or(Highlight::Initial, Highlight::Id),
            None => Highlight::Index(index),
        };
        crate::Update::render()
    }

    fn view(&self, ctx: &crate::Context<Self>) -> Element {
        let items = ctx.props.list.items.clone();
        let cursor = match &ctx.state {
            Highlight::Initial => ctx.props.selected,
            Highlight::Index(index) => Some(*index),
            Highlight::Id(id) => items
                .iter()
                .position(|item| item.id.as_ref() == Some(id) && item.is_selectable()),
        }
        .filter(|&i| i < items.len());
        ctx.props
            .list
            .as_ref()
            .clone()
            .selected(cursor)
            .on_select(ctx.link().callback(|ev: ListEvent| ev.index))
            .on_key(
                ctx.link()
                    .key_handler(move |key| typeahead(&items, cursor, key)),
            )
            .into()
    }
}

// Cycle by initial on rich options. Leave string-only selects and application
// shortcuts alone. Existing list navigation keys take precedence.
fn typeahead(
    items: &(impl super::list::ListRows + ?Sized),
    current: Option<usize>,
    key: KeyEvent,
) -> Option<usize> {
    let KeyCode::Char(initial) = key.code else {
        return None;
    };
    if has_command_modifier(&key) || !initial.is_alphanumeric() {
        return None;
    }
    let start = current.map_or(0, |index| index.saturating_add(1).min(items.len()));
    (start..items.len()).chain(0..start).find(|&index| {
        let Some(item) = items.get(index) else {
            return false;
        };
        item.id.is_some()
            && item.is_selectable()
            && current != Some(index)
            && item
                .spans
                .first()
                .and_then(|span| span.content.chars().next())
                .is_some_and(|c| c.to_lowercase().eq(initial.to_lowercase()))
    })
}

fn closed_trigger_action(key: &KeyEvent, page_size: usize) -> Option<ScrollAction> {
    if has_command_modifier(key) {
        return None;
    }
    match key.code {
        KeyCode::PageUp => Some(ScrollAction::LineUp(page_size)),
        KeyCode::PageDown => Some(ScrollAction::LineDown(page_size)),
        _ => match scroll_action_from_key(key, ScrollKeymap::default())? {
            action @ (ScrollAction::LineUp(_)
            | ScrollAction::LineDown(_)
            | ScrollAction::Home
            | ScrollAction::End) => Some(action),
            ScrollAction::LineLeft(_) | ScrollAction::LineRight(_) => None,
        },
    }
}

fn next_closed_selection(
    current: Option<usize>,
    items: &[ListItem],
    action: ScrollAction,
) -> Option<usize> {
    let len = items.len();
    if len == 0 {
        return None;
    }
    match current {
        Some(selected) => {
            let clamped = selected.min(len.saturating_sub(1));
            List::selection_for_action(clamped, items, action, false)
                .filter(|&next| next != clamped)
        }
        None => match action {
            ScrollAction::LineDown(_) | ScrollAction::Home => List::first_selectable_index(items),
            ScrollAction::LineUp(_) | ScrollAction::End => List::last_selectable_index(items),
            ScrollAction::LineLeft(_) | ScrollAction::LineRight(_) => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::KeyMods;
    use std::cell::Cell;

    #[test]
    fn typeahead_wraps_once_and_stops_at_the_first_match() {
        struct Counted(Vec<ListItem>, Cell<usize>);
        impl AsRef<[ListItem]> for Counted {
            fn as_ref(&self) -> &[ListItem] {
                self.1.set(self.1.get() + 1);
                &self.0
            }
        }
        let items = Counted(
            (0..256_u64)
                .map(|i| ListItem::new(if i == 0 { "Blue" } else { "Red" }).id(i))
                .collect(),
            Cell::new(0),
        );
        let find = |c| {
            items.1.set(0);
            typeahead(
                &items,
                Some(254),
                KeyEvent::new(KeyCode::Char(c), KeyMods::NONE),
            )
        };
        // Include the two length queries in the slice access budget.
        assert_eq!(find('b'), Some(0));
        assert!(items.1.get() <= 4);
        assert_eq!(find('z'), None);
        assert!(items.1.get() <= items.0.len() + 2);
    }
}
