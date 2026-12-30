#![allow(private_interfaces)]

use std::cmp::Reverse;
use std::rc::Rc;
use std::sync::Arc;

use unicode_width::UnicodeWidthStr;

use crate::callback::{Callback, KeyHandler};
use crate::core::component::{Component, Context, KeyUpdate, TaskPolicy, Update};
use crate::core::element::{Element, IntoElement};
use crate::core::event::KeyCode;
use crate::style::Length;
use crate::text::input::TextInput;
use crate::utils::matcher::{MatchMode, Matcher};
use crate::widgets::{Divider, HStack, Input, InputEvent, List, ListEvent, ListItem, VStack};

use super::identity::ItemSources;
use super::matching::{Search, SearchResult, Snapshot, all_item_results};
use super::render::{
    ListItemsOutput, RenderStyles, ScoreRender, SearchListItemsCtx, build_list_items,
};
use super::{SearchEvent, SearchItem, SearchMatchMode, SearchPaletteProps};

/// Tracks whether the search query is owned by the palette's internal `TextInput`
/// (uncontrolled) or driven by an external `query` prop (controlled).
///
/// The two variants are mutually exclusive - only one carries live state at a
/// time, so no dead heap (undo history etc.) accumulates in controlled mode.
pub(crate) enum QuerySource {
    /// Default mode: the widget renders its own `Input` and owns the query.
    Uncontrolled(Box<TextInput>),
    /// Controlled mode: query is set by the caller via `SearchPalette::query()`.
    /// No `TextInput` or undo history is allocated.
    Controlled(Arc<str>),
}

impl QuerySource {
    fn query_str(&self) -> &str {
        match self {
            QuerySource::Uncontrolled(input) => input.text(),
            QuerySource::Controlled(q) => q.as_ref(),
        }
    }
}

const NO_SELECTION: usize = usize::MAX;

pub(crate) struct SearchState {
    query_source: QuerySource,
    results: Vec<SearchResult>,
    results_query: Arc<str>,
    cache: SearchCache,
    sources: ItemSources,
    /// Index into `results`, or `NO_SELECTION` before explicit navigation.
    selected: usize,
    query_id: u64,
    /// Query whose eventual results must apply the initial selection seed.
    ///
    /// Explicit navigation clears this so a queued completion cannot roll the
    /// selection back after the user moves.
    pending_selection_reset: Option<u64>,
    pending_preserved_selection: Option<(Option<usize>, usize)>,
    last_notified_selection: Option<SelectionIdentity>,
    /// Last highlighted item identity delivered to `on_highlight`.
    /// `None` means nothing has been reported yet (or `reset_key` restarted the palette);
    /// `Some(None)` means `None` was reported; `Some(Some(id))` means source item `id` was reported.
    last_notified_highlight: Option<Option<u64>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SelectionIdentity {
    Key(Arc<str>),
    SourceIndex(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SelectionRefresh {
    PreserveCurrent {
        item_index: Option<usize>,
        result_index: usize,
    },
    ResetToInitial,
}

#[derive(Clone, Debug)]
pub(crate) enum SearchPaletteMsg {
    QueryChanged(InputEvent),
    ResultsReady {
        query_id: u64,
        results: Vec<SearchResult>,
    },
    /// Fired by the List widget with the pre-resolved result index.
    Selected(usize),
    /// Fired by the List widget with the pre-resolved result index.
    Activated(usize),
    NavigateUp,
    NavigateDown,
    NavigateFirst,
    NavigateLast,
    NavigatePageUp,
    NavigatePageDown,
    ActivateSelected,
}

/// Maps navigation key codes to the corresponding `SearchPaletteMsg`.
///
/// Shared by both the uncontrolled-mode internal `Input` interceptor and the
/// controlled-mode `on_key` handler, eliminating the duplicated match block.
fn nav_key_to_msg(key: crate::KeyEvent) -> Option<SearchPaletteMsg> {
    let code = if let Some(code) = key.left_alt_arrow() {
        code
    } else if key.mods.is_empty() {
        key.code
    } else {
        return None;
    };
    match code {
        KeyCode::Up => Some(SearchPaletteMsg::NavigateUp),
        KeyCode::Down => Some(SearchPaletteMsg::NavigateDown),
        KeyCode::Enter => Some(SearchPaletteMsg::ActivateSelected),
        KeyCode::PageUp => Some(SearchPaletteMsg::NavigatePageUp),
        KeyCode::PageDown => Some(SearchPaletteMsg::NavigatePageDown),
        KeyCode::Home => Some(SearchPaletteMsg::NavigateFirst),
        KeyCode::End => Some(SearchPaletteMsg::NavigateLast),
        _ => None,
    }
}

fn search_input_key_interceptor(
    link: crate::callback::Link<SearchPaletteMsg>,
    user_interceptor: Option<KeyHandler>,
    has_results: bool,
    has_selection: bool,
) -> KeyHandler {
    KeyHandler::new(move |key| {
        if let Some(msg) = nav_key_to_msg(key) {
            // Navigation takes precedence only when it can move to or activate a row.
            // Otherwise the caller can give Enter a meaning such as submitting the query.
            if has_results && (has_selection || !matches!(msg, SearchPaletteMsg::ActivateSelected))
            {
                link.send(msg);
                return true;
            }
        }

        if user_interceptor
            .as_ref()
            .is_some_and(|handler| handler.handle(key))
        {
            return true;
        }
        // Preserve the caller's chance to handle empty-result navigation, then keep an
        // unhandled physical navigation chord out of the input's character fallback.
        key.left_alt_arrow().is_some() && nav_key_to_msg(key).is_some()
    })
}

pub(crate) struct SearchPaletteComponent<T> {
    _marker: std::marker::PhantomData<T>,
}

impl<T> SearchPaletteComponent<T> {
    pub(crate) fn new() -> Self {
        Self {
            _marker: std::marker::PhantomData,
        }
    }
}

pub(super) fn element<T: Clone + PartialEq + 'static>(props: SearchPaletteProps<T>) -> Element {
    crate::child(|| SearchPaletteComponent::<T>::new(), props)
}

impl<T: Clone + PartialEq + 'static> Component for SearchPaletteComponent<T> {
    type Message = SearchPaletteMsg;
    type Properties = SearchPaletteProps<T>;
    type State = SearchState;

    fn create_state(&self, props: &Self::Properties) -> Self::State {
        let query_source = if let Some(q) = &props.query {
            QuerySource::Controlled(q.clone())
        } else {
            let mut input = TextInput::default();
            if !props.initial_query.is_empty() {
                input.set_text(props.initial_query.to_string());
                input.set_cursor(props.initial_query.len());
            }
            QuerySource::Uncontrolled(Box::new(input))
        };

        let mut cache = SearchCache::default();
        let results_query: Arc<str> = Arc::from(query_source.query_str());
        let results = cache.initial_results(props, &results_query, &[]);
        let selected = initial_selection(props, &results);

        Self::State {
            query_source,
            results,
            results_query,
            cache,
            sources: ItemSources::default(),
            selected,
            query_id: 0,
            pending_selection_reset: None,
            pending_preserved_selection: None,
            last_notified_selection: None,
            last_notified_highlight: None,
        }
    }

    fn init(&mut self, ctx: &mut Context<Self>) -> Update {
        sync_current_selection(&ctx.props, &mut ctx.state);

        // When all items fit within the cap, create_state already computed the
        // complete result set synchronously - nothing to do.
        if matches_synchronously(&ctx.props) {
            sync_highlight(&ctx.props, &mut ctx.state);
            return Update::none();
        }

        // Either (a) there's a non-empty query that needs real fuzzy matching,
        // or (b) the item count exceeds the cap and we need the full zero-query
        // result set. In both cases, spawn async search.
        let query = ctx.state.results_query.clone();
        let query_id = ctx.state.query_id + 1;
        ctx.state.query_id = query_id;
        ctx.state.pending_selection_reset = Some(query_id);
        if !awaiting_initial_async_results(&ctx.props, &ctx.state) {
            sync_highlight(&ctx.props, &mut ctx.state);
        }
        Update::command_only(spawn_search(
            ctx.link().clone(),
            query_id,
            query,
            &ctx.props,
            &mut ctx.state,
        ))
    }

    fn on_props_changed(
        &mut self,
        old_props: &Self::Properties,
        ctx: &mut Context<Self>,
    ) -> Update {
        let mut reset_selection = old_props.auto_select != ctx.props.auto_select;
        let mut should_refresh = reset_selection;

        if ctx.props.on_highlight.is_none() {
            ctx.state.last_notified_highlight = None;
        }

        if old_props.reset_key != ctx.props.reset_key {
            if let QuerySource::Uncontrolled(input) = &mut ctx.state.query_source {
                input.set_text(ctx.props.initial_query.to_string());
                input.set_cursor(ctx.props.initial_query.len());
            }
            ctx.state.last_notified_selection = None;
            ctx.state.last_notified_highlight = None;
            should_refresh = true;
            reset_selection = true;
        }

        match &ctx.props.query {
            Some(new_query) => {
                let query_changed = !matches!(
                    &ctx.state.query_source,
                    QuerySource::Controlled(current) if current == new_query
                );
                if query_changed {
                    ctx.state.query_source = QuerySource::Controlled(new_query.clone());
                    should_refresh = true;
                    reset_selection = true;
                }
            }
            None => {
                if let QuerySource::Controlled(current) = &ctx.state.query_source {
                    let mut input = TextInput::default();
                    input.set_text(current.to_string());
                    input.set_cursor(current.len());
                    ctx.state.query_source = QuerySource::Uncontrolled(Box::new(input));
                    should_refresh = true;
                    reset_selection = true;
                }
            }
        }

        let items_changed = old_props.items != ctx.props.items;
        if items_changed || old_props.match_mode != ctx.props.match_mode {
            ctx.state.cache = SearchCache::default();
            should_refresh = true;
        }
        if items_changed {
            ctx.state
                .sources
                .replace(&old_props.items, &ctx.props.items, ctx.props.item_key);
        }
        if old_props.case_matching != ctx.props.case_matching
            || old_props.normalization != ctx.props.normalization
            || (ctx.props.match_mode == SearchMatchMode::Fuzzy
                && old_props.typo_tolerance != ctx.props.typo_tolerance)
        {
            ctx.state.cache.complete_query = None;
            should_refresh = true;
        }
        if old_props.preserve_item_order != ctx.props.preserve_item_order {
            should_refresh = true;
        }

        if should_refresh {
            let seed_changed =
                old_props.initial_selected_item_index != ctx.props.initial_selected_item_index;
            let reseed = seed_changed
                && match ctx.props.item_key {
                    Some(key) => match (
                        old_props
                            .initial_selected_item_index
                            .and_then(|index| old_props.items.get(index)),
                        ctx.props
                            .initial_selected_item_index
                            .and_then(|index| ctx.props.items.get(index)),
                    ) {
                        (Some(old), Some(new)) => key(old) != key(new),
                        _ => true,
                    },
                    None => true,
                };
            if items_changed && ctx.props.item_key.is_none() {
                let previous = current_selected_item_index(&ctx.state)
                    .and_then(|index| old_props.items.get(index));
                let current = current_selected_item_index(&ctx.state)
                    .and_then(|index| ctx.props.items.get(index));
                let identity_changed =
                    previous.map(|item| &item.value) != current.map(|item| &item.value);
                if identity_changed {
                    ctx.state.last_notified_selection = None;
                }
            }
            let previous_item_index = current_selected_item_index(&ctx.state);
            let result_index = ctx.state.selected;
            let item_index = if items_changed {
                remap_replaced_items(&old_props.items, &ctx.props, &mut ctx.state)
            } else {
                previous_item_index
            };
            let selection =
                if reset_selection || (items_changed && previous_item_index.is_none()) || reseed {
                    SelectionRefresh::ResetToInitial
                } else {
                    SelectionRefresh::PreserveCurrent {
                        item_index,
                        result_index,
                    }
                };
            return refresh_results(ctx, selection);
        }

        let mut needs_render = false;

        if old_props.sync_selection != ctx.props.sync_selection {
            sync_current_selection(&ctx.props, &mut ctx.state);
            needs_render = true;
        }

        if !needs_render
            && (old_props.primary_truncate_description_first
                != ctx.props.primary_truncate_description_first
                || old_props.primary_description_gap != ctx.props.primary_description_gap
                || old_props.primary_min_label_width != ctx.props.primary_min_label_width)
        {
            needs_render = true;
        }

        // Controlled palettes often drive `initial_selected_item_index` from external
        // state (e.g. a TextArea key interceptor). Without this, the list highlight
        // never moves when only that prop changes.
        if !needs_render
            && old_props.initial_selected_item_index != ctx.props.initial_selected_item_index
        {
            if ctx.props.initial_selected_item_index != current_selected_item_index(&ctx.state) {
                ctx.state.pending_preserved_selection = None;
            }
            ctx.state.selected = initial_selection(&ctx.props, &ctx.state.results);
            if !awaiting_initial_async_results(&ctx.props, &ctx.state) {
                ctx.state.pending_selection_reset = None;
                sync_current_selection(&ctx.props, &mut ctx.state);
                sync_highlight(&ctx.props, &mut ctx.state);
            }
            needs_render = true;
        }

        if old_props.on_highlight.is_none()
            && ctx.props.on_highlight.is_some()
            && !awaiting_initial_async_results(&ctx.props, &ctx.state)
        {
            sync_highlight(&ctx.props, &mut ctx.state);
        }

        if needs_render {
            Update::render()
        } else {
            Update::none()
        }
    }

    fn view(&self, ctx: &Context<Self>) -> Element {
        let entries = if ctx.state.results_query.is_empty() || ctx.props.preserve_groups {
            ctx.props.entries.as_ref()
        } else {
            &[]
        };

        let ListItemsOutput {
            items: list_items,
            result_to_row,
            row_to_result,
        } = build_list_items(
            &ctx.props.items,
            entries,
            &ctx.state.results,
            SearchListItemsCtx {
                renderer: ctx.props.render_item.as_deref().map(|renderer| {
                    renderer as &dyn Fn(&SearchItem<T>, &super::SearchHighlight) -> Option<ListItem>
                }),
                status_renderer: ctx.props.item_status.as_deref().map(|renderer| {
                    renderer
                        as &dyn Fn(
                            &SearchItem<T>,
                            &super::SearchHighlight,
                        )
                            -> Option<crate::widgets::ListItemStatus>
                }),
                gutter_renderer: ctx.props.item_gutter.as_deref().map(|renderer| {
                    renderer
                        as &dyn Fn(
                            &SearchItem<T>,
                            &super::SearchHighlight,
                        )
                            -> Option<crate::widgets::ListItemGutter>
                }),
                styles: &RenderStyles {
                    item: ctx.props.item_style,
                    active_item: ctx.props.active_item_style,
                    description: ctx.props.description_style,
                    active_description: ctx.props.active_description_style,
                    focused_description: ctx.props.focus_description_style,
                    description_placement: ctx.props.description_placement,
                    description_separator: ctx.props.description_separator.clone(),
                    description_selection: ctx.props.description_selection,
                    description_overflow: ctx.props.description_overflow,
                    primary_truncate_description_first: ctx
                        .props
                        .primary_truncate_description_first,
                    primary_description_gap: ctx.props.primary_description_gap,
                    primary_min_label_width: ctx.props.primary_min_label_width,
                    line_width: effective_search_line_width(ctx),
                    highlight: ctx.props.match_style,
                    disabled: ctx.theme().muted.dim(),
                },
                score: ScoreRender {
                    show: ctx.props.show_scores,
                    gradient: ctx.props.score_gradient,
                    range: ctx.props.score_range,
                },
                selected_result_index: (ctx.state.selected != NO_SELECTION)
                    .then_some(ctx.state.selected),
                sources: &ctx.state.sources,
                header_style: ctx.props.header_style,
            },
        );

        // Translate the result-space `selected` index to a visual row index for
        // the List widget. If there are no results the list is empty so 0 is fine.
        let visual_selected = (ctx.state.selected != NO_SELECTION)
            .then(|| result_to_row.get(ctx.state.selected).copied().unwrap_or(0));

        // Capture the mapping so the callbacks can reverse-translate row → result.
        let row_to_result = Rc::new(row_to_result);
        let row_to_result_for_select = Rc::clone(&row_to_result);
        let row_to_result_for_activate = Rc::clone(&row_to_result);

        let list_height = match ctx.props.height {
            Length::Auto => Length::Auto,
            Length::Px(px) if ctx.props.query.is_some() && ctx.props.results_header.is_none() => {
                Length::Px(px)
            }
            _ => Length::Flex(1),
        };

        let mut list = List::new()
            .width(ctx.props.width)
            .height(list_height)
            .items(list_items)
            .selected(visual_selected)
            .border(ctx.props.list_config.border)
            .border_style(ctx.props.list_config.border_style)
            .padding(ctx.props.list_config.padding)
            .style(ctx.props.list_config.style)
            .selection_symbol(ctx.props.list_config.selection_symbol.clone())
            .selection_symbol_right(ctx.props.list_config.selection_symbol_right.clone())
            .selection_full_width(ctx.props.list_config.selection_full_width)
            .symbol_column(
                ctx.props
                    .list_symbol_column
                    .unwrap_or(ctx.props.list_config.symbol_column),
            )
            .gutter_gap(ctx.props.list_config.gutter_gap)
            .gutter_for_non_selectable(ctx.props.list_config.gutter_for_non_selectable)
            .active_style_slot(ctx.props.list_active_style)
            .item_horizontal_padding(ctx.props.list_config.item_horizontal_padding)
            .header_horizontal_padding(ctx.props.list_config.header_horizontal_padding)
            .focusable(ctx.props.list_focusable)
            .tab_stop(ctx.props.tab_stop)
            .navigation_wrap(ctx.props.navigation_wrap)
            .scrollbar(ctx.props.list_config.scrollbar)
            .scrollbar_config(ctx.props.list_config.scrollbar_config.clone());
        if let Some(cb) = ctx.props.on_focus.clone() {
            list = list.on_focus(cb);
        }
        if let Some(cb) = ctx.props.on_blur.clone() {
            list = list.on_blur(cb);
        }
        let mut list = list
            .selection_style_slot(ctx.props.list_config.selection_style)
            .unfocused_selection_style_slot(ctx.props.list_config.unfocused_selection_style)
            .hover_style_slot(ctx.props.list_hover_style)
            .item_hover_style_slot(
                ctx.props
                    .list_config
                    .item_hover_style
                    .unwrap_or(crate::style::StyleSlot::Inherit),
            )
            .activate_on_click(ctx.props.activate_on_click)
            .on_select({
                let link = ctx.link().clone();
                crate::callback::Callback::new(move |event: ListEvent| {
                    // Translate the visual row index to a result index.
                    // If the row is a header/spacer, ignore the event.
                    if let Some(Some(result_idx)) =
                        row_to_result_for_select.get(event.index).copied()
                    {
                        link.send(SearchPaletteMsg::Selected(result_idx));
                    }
                })
            })
            .on_activate({
                let link = ctx.link().clone();
                crate::callback::Callback::new(move |event: ListEvent| {
                    if let Some(Some(result_idx)) =
                        row_to_result_for_activate.get(event.index).copied()
                    {
                        link.send(SearchPaletteMsg::Activated(result_idx));
                    }
                })
            });

        if let Some(callback) = ctx.props.on_context_menu.clone() {
            let items = ctx.props.items.clone();
            let item_indices: Vec<_> = ctx
                .state
                .results
                .iter()
                .map(|result| result.item_index)
                .collect();
            list = list.on_context_menu(Callback::new(move |(row, mouse): (ListEvent, _)| {
                if let Some(Some(match_index)) = row_to_result.get(row.index).copied()
                    && let Some(&item_index) = item_indices.get(match_index)
                    && let Some(item) = items.get(item_index).filter(|item| !item.disabled)
                {
                    callback.emit((
                        SearchEvent {
                            match_index,
                            item_index,
                            item: item.clone(),
                        },
                        mouse,
                    ));
                }
            }));
        }

        if let Some(style) = ctx.props.list_config.selection_symbol_style {
            list = list.selection_symbol_style(style);
        }
        if let Some(style) = ctx.props.list_config.unfocused_selection_symbol_style {
            list = list.unfocused_selection_symbol_style(style);
        }
        if let Some(ref symbol) = ctx.props.list_unselected_symbol {
            list = list.unselected_symbol(Some(symbol.clone()));
        }
        if let Some(ref symbol) = ctx.props.list_active_symbol {
            list = list.active_symbol(Some(symbol.clone()));
        }
        if let Some(style) = ctx.props.list_active_symbol_style {
            list = list.active_symbol_style(style);
        }

        if let Some(text) = ctx.props.empty_text.clone() {
            list = list
                .empty_text(text)
                .empty_text_style(ctx.props.list_config.empty_text_style)
                .empty_text_padding(ctx.props.list_config.empty_text_padding);
        }

        let mut stack = VStack::new()
            .width(ctx.props.width)
            .height(ctx.props.height);

        // Uncontrolled mode: render the Input + divider above the results list.
        // In controlled mode the caller provides and renders the input elsewhere -
        // no Input widget is constructed, no TextInput state is allocated.
        if let QuerySource::Uncontrolled(text_input) = &ctx.state.query_source {
            let input_key_interceptor = search_input_key_interceptor(
                ctx.link().clone(),
                ctx.props.input_key_interceptor.clone(),
                !ctx.state.results.is_empty(),
                ctx.state.selected != NO_SELECTION,
            );

            let default_suffix = format!("{}/{}", ctx.state.results.len(), ctx.props.items.len());
            let prefix = ctx.props.input_prefix.as_deref().unwrap_or(" ");
            let suffix = ctx.props.input_suffix.as_deref().unwrap_or(&default_suffix);

            let mut input = Input::new(text_input.text().to_owned())
                .cursor(text_input.cursor())
                .anchor(text_input.anchor())
                .placeholder(ctx.props.placeholder.as_ref())
                .prefix(prefix)
                .prefix_style(ctx.props.input_prefix_style)
                .focus_prefix_style(ctx.props.input_focus_prefix_style)
                .suffix(suffix)
                .suffix_style(ctx.props.input_suffix_style)
                .focus_suffix_style(ctx.props.input_focus_suffix_style)
                .border(ctx.props.input_border)
                .border_style(ctx.props.input_border_style)
                .padding(ctx.props.input_padding)
                .style(ctx.props.input_style)
                .hover_style_slot(ctx.props.input_hover_style)
                .focus_style_slot(ctx.props.input_focus_style)
                .focus_content_style(ctx.props.input_focus_content_style)
                .placeholder_style(ctx.props.input_placeholder_style)
                .focus_placeholder_style(ctx.props.input_focus_placeholder_style)
                .key_interceptor(input_key_interceptor)
                .tab_stop(ctx.props.tab_stop)
                .on_change(ctx.link().callback(SearchPaletteMsg::QueryChanged));

            if let Some(key) = ctx.props.reset_key.clone() {
                input = input.history_scope(key);
            }
            if let Some(shape) = ctx.props.input_caret_shape {
                input = input.caret_shape(shape);
            }
            if let Some(blinking) = ctx.props.input_caret_blinking {
                input = input.caret_blinking(blinking);
            }

            if let Some(cb) = ctx.props.on_focus.clone() {
                input = input.on_focus(cb);
            }
            if let Some(cb) = ctx.props.on_blur.clone() {
                input = input.on_blur(cb);
            }

            if let Some(color) = ctx.props.input_caret_color {
                input = input.caret_color(color);
            }

            // `.key()` yields an Element, so it has to come after every Input setter.
            let input: Element = match ctx.props.input_key.clone() {
                Some(key) => input.key(key),
                None => input.into(),
            };
            stack = match &ctx.props.input_accessory {
                Some(accessory) => stack.child(
                    HStack::new()
                        .height(Length::Auto)
                        .child(input)
                        .child(accessory.as_ref().clone()),
                ),
                None => stack.child(input),
            };
            if ctx.props.input_divider {
                let divider = Divider::horizontal()
                    .style(ctx.props.input_divider_style)
                    .join_frame(ctx.props.input_divider_join_frame);
                stack = stack.child(divider);
            }
        }

        if let Some(header) = &ctx.props.results_header {
            stack = stack.child(header.as_ref().clone());
        }
        let list = Element::from(list).semantic_default_name("Results");
        let mut element: Element = stack.child(list).into();
        if let Some(max_width) = ctx.props.max_width {
            element = element.max_width(max_width);
        }
        if let Some(max_height) = ctx.props.max_height {
            element = element.max_height(max_height);
        }
        element
    }

    fn on_key(&mut self, key: crate::core::event::KeyEvent, ctx: &mut Context<Self>) -> KeyUpdate {
        // In uncontrolled mode the Input widget intercepts navigation keys
        // before text editing. In controlled mode there is no Input widget, so
        // we handle navigation here (fires when the results List or the palette
        // container has keyboard focus).
        if matches!(ctx.state.query_source, QuerySource::Uncontrolled(_)) {
            return KeyUpdate::unhandled(Update::none());
        }
        let Some(msg) = nav_key_to_msg(key) else {
            return KeyUpdate::unhandled(Update::none());
        };
        if matches!(msg, SearchPaletteMsg::ActivateSelected) && ctx.state.selected == NO_SELECTION {
            return KeyUpdate::unhandled(Update::none());
        }
        ctx.link().send(msg);
        KeyUpdate::handled(Update::none())
    }

    fn update(&mut self, msg: Self::Message, ctx: &mut Context<Self>) -> Update {
        match msg {
            SearchPaletteMsg::QueryChanged(event) => {
                // Only reachable in uncontrolled mode: the Input widget that
                // emits this message is never rendered when query_source is Controlled.
                let QuerySource::Uncontrolled(ref mut text_input) = ctx.state.query_source else {
                    return Update::none();
                };

                let query_changed = text_input.text() != event.value.as_ref();
                if query_changed {
                    text_input.set_text(event.value.as_ref().to_owned());
                }
                text_input.set_cursor(event.cursor);
                text_input.set_anchor(event.anchor);
                if !query_changed {
                    return Update::render();
                }

                if let Some(cb) = &ctx.props.on_query_change {
                    cb.emit(event.value.clone());
                }

                refresh_results(ctx, SelectionRefresh::ResetToInitial)
            }
            SearchPaletteMsg::ResultsReady {
                query_id,
                mut results,
            } => {
                if query_id != ctx.state.query_id {
                    return Update::none();
                }
                let selected_item_index = current_selected_item_index(&ctx.state);
                sort_results_for_display(&ctx.props, &mut results);
                ctx.state.results = results;
                ctx.state.results_query = Arc::from(ctx.state.query_source.query_str());
                ctx.state
                    .cache
                    .record(ctx.props.match_mode, &ctx.state.results_query);
                if ctx.state.pending_selection_reset == Some(query_id) {
                    ctx.state.selected = initial_selection(&ctx.props, &ctx.state.results);
                } else {
                    let (item_index, result_index) = ctx
                        .state
                        .pending_preserved_selection
                        .take()
                        .unwrap_or((selected_item_index, ctx.state.selected));
                    ctx.state.selected =
                        resolve_preserved_selection(item_index, result_index, &ctx.state.results);
                }
                ctx.state.pending_selection_reset = None;
                ctx.state.pending_preserved_selection = None;
                sync_current_selection(&ctx.props, &mut ctx.state);
                sync_highlight(&ctx.props, &mut ctx.state);
                Update::render()
            }
            SearchPaletteMsg::Selected(result_idx) => {
                ctx.state.selected = result_idx;
                ctx.state.pending_selection_reset = None;
                ctx.state.pending_preserved_selection = None;
                emit_search_event(&ctx.props, &ctx.state.results, result_idx, true);
                remember_current_selection(&ctx.props, &mut ctx.state);
                sync_highlight(&ctx.props, &mut ctx.state);
                Update::render()
            }
            SearchPaletteMsg::Activated(result_idx) => {
                emit_search_event(&ctx.props, &ctx.state.results, result_idx, false);
                Update::none()
            }
            SearchPaletteMsg::NavigateUp => {
                let selected_item_index = current_selected_item_index(&ctx.state);
                navigate_up(&ctx.props, &mut ctx.state);
                clear_pending_reset_after_navigation(&mut ctx.state, selected_item_index);
                Update::render()
            }
            SearchPaletteMsg::NavigateDown => {
                let selected_item_index = current_selected_item_index(&ctx.state);
                navigate_down(&ctx.props, &mut ctx.state);
                clear_pending_reset_after_navigation(&mut ctx.state, selected_item_index);
                Update::render()
            }
            SearchPaletteMsg::NavigateFirst => {
                if !ctx.state.results.is_empty() {
                    let selected_item_index = current_selected_item_index(&ctx.state);
                    ctx.state.selected = 0;
                    emit_search_event(&ctx.props, &ctx.state.results, 0, true);
                    remember_current_selection(&ctx.props, &mut ctx.state);
                    sync_highlight(&ctx.props, &mut ctx.state);
                    clear_pending_reset_after_navigation(&mut ctx.state, selected_item_index);
                }
                Update::render()
            }
            SearchPaletteMsg::NavigateLast => {
                let len = ctx.state.results.len();
                if len > 0 {
                    let selected_item_index = current_selected_item_index(&ctx.state);
                    ctx.state.selected = len - 1;
                    emit_search_event(&ctx.props, &ctx.state.results, len - 1, true);
                    remember_current_selection(&ctx.props, &mut ctx.state);
                    sync_highlight(&ctx.props, &mut ctx.state);
                    clear_pending_reset_after_navigation(&mut ctx.state, selected_item_index);
                }
                Update::render()
            }
            SearchPaletteMsg::NavigatePageUp => {
                let len = ctx.state.results.len();
                if len > 0 {
                    let selected_item_index = current_selected_item_index(&ctx.state);
                    ctx.state.selected = if ctx.state.selected == NO_SELECTION {
                        len - 1
                    } else {
                        ctx.state.selected.saturating_sub(10)
                    };
                    emit_search_event(&ctx.props, &ctx.state.results, ctx.state.selected, true);
                    remember_current_selection(&ctx.props, &mut ctx.state);
                    sync_highlight(&ctx.props, &mut ctx.state);
                    clear_pending_reset_after_navigation(&mut ctx.state, selected_item_index);
                }
                Update::render()
            }
            SearchPaletteMsg::NavigatePageDown => {
                let len = ctx.state.results.len();
                if len > 0 {
                    let selected_item_index = current_selected_item_index(&ctx.state);
                    ctx.state.selected = if ctx.state.selected == NO_SELECTION {
                        0
                    } else {
                        ctx.state.selected.saturating_add(10).min(len - 1)
                    };
                    emit_search_event(&ctx.props, &ctx.state.results, ctx.state.selected, true);
                    remember_current_selection(&ctx.props, &mut ctx.state);
                    sync_highlight(&ctx.props, &mut ctx.state);
                    clear_pending_reset_after_navigation(&mut ctx.state, selected_item_index);
                }
                Update::render()
            }
            SearchPaletteMsg::ActivateSelected => {
                emit_search_event(&ctx.props, &ctx.state.results, ctx.state.selected, false);
                Update::none()
            }
        }
    }
}

/// Remap pending matches to the new source indices before they can be rendered or activated.
fn remap_replaced_items<T: PartialEq>(
    previous_items: &[SearchItem<T>],
    props: &SearchPaletteProps<T>,
    state: &mut SearchState,
) -> Option<usize> {
    let indices = props.item_key.map(|key| {
        let mut indices = std::collections::HashMap::new();
        for (index, item) in props.items.iter().enumerate() {
            indices.entry(key(item)).or_insert(index);
        }
        indices
    });
    let find_item = |previous_index: usize| {
        let previous = previous_items.get(previous_index)?;
        if let Some(key) = props.item_key {
            return indices.as_ref()?.get(&key(previous)).copied();
        }
        if props
            .items
            .get(previous_index)
            .is_some_and(|item| item.value == previous.value)
        {
            return Some(previous_index);
        }
        props
            .items
            .iter()
            .position(|item| item.value == previous.value)
    };

    let selected_item = current_selected_item_index(state).and_then(find_item);
    if !matches_synchronously(props) {
        state.results.retain_mut(|result| {
            let Some(item_index) = find_item(result.item_index) else {
                return false;
            };
            result.item_index = item_index;
            true
        });
    }
    selected_item
}

fn initial_selection<T>(props: &SearchPaletteProps<T>, results: &[SearchResult]) -> usize {
    if !props.auto_select && props.initial_selected_item_index.is_none() {
        return NO_SELECTION;
    }
    resolve_initial_result_index(props.initial_selected_item_index, results)
}

fn resolve_initial_result_index(
    initial_item_index: Option<usize>,
    results: &[SearchResult],
) -> usize {
    resolve_source_result_index(initial_item_index, results)
}

fn resolve_source_result_index(item_index: Option<usize>, results: &[SearchResult]) -> usize {
    if results.is_empty() {
        return 0;
    }
    if let Some(idx) = item_index
        && let Some(r) = results.iter().position(|res| res.item_index == idx)
    {
        return r;
    }
    0
}

#[derive(Default)]
struct SearchCache {
    snapshot: Option<Arc<Snapshot>>,
    // Only a completed fuzzy query can restrict a later scan. An empty
    // initial page or an in-flight query may have no rows yet.
    complete_query: Option<Arc<str>>,
}

impl SearchCache {
    fn record(&mut self, mode: SearchMatchMode, query: &Arc<str>) {
        self.complete_query =
            (mode == SearchMatchMode::Fuzzy && !query.trim().is_empty()).then(|| query.clone());
    }

    fn snapshot<T>(&mut self, props: &SearchPaletteProps<T>) -> Arc<Snapshot> {
        self.snapshot
            .get_or_insert_with(|| Arc::new(Snapshot::new(&props.items)))
            .clone()
    }

    fn plan<T>(
        &self,
        props: &SearchPaletteProps<T>,
        query: &Arc<str>,
        previous: &[SearchResult],
    ) -> Search {
        if props.match_mode == SearchMatchMode::Hybrid {
            return Search::Hybrid {
                query: query.clone(),
                case: props.case_matching,
            };
        }
        let compile = |text: &str| {
            Matcher::new(
                text.trim(),
                MatchMode::Fuzzy,
                props.case_matching,
                props.normalization,
            )
            .typo_tolerance(props.typo_tolerance)
        };
        let matcher = compile(query);
        let candidates = self
            .complete_query
            .as_ref()
            .filter(|old| previous.len() < props.items.len() && matcher.can_refine(&compile(old)))
            .map(|_| previous.iter().map(|r| r.item_index).collect());
        Search::Fuzzy {
            matcher,
            candidates,
        }
    }

    fn initial_results<T>(
        &mut self,
        props: &SearchPaletteProps<T>,
        query: &Arc<str>,
        previous: &[SearchResult],
    ) -> Vec<SearchResult> {
        if props.match_mode == SearchMatchMode::External {
            return all_item_results(props.items.len());
        }
        let mut results = if query.trim().is_empty() {
            all_item_results(props.items.len().min(sync_match_limit(props)))
        } else if matches_synchronously(props) {
            let search = self.plan(props, query, previous);
            if props.match_mode == SearchMatchMode::Fuzzy
                && props.items.len() > super::DEFAULT_SYNC_MATCH_LIMIT
            {
                self.snapshot(props).search(search)
            } else {
                search.run(&props.items, None)
            }
        } else {
            return Vec::new();
        };
        self.record(props.match_mode, query);
        sort_results_for_display(props, &mut results);
        results
    }
}

fn refresh_results<T: Clone + PartialEq + 'static>(
    ctx: &mut Context<SearchPaletteComponent<T>>,
    selection: SelectionRefresh,
) -> Update {
    let query: Arc<str> = Arc::from(ctx.state.query_source.query_str());
    let query_id = ctx.state.query_id + 1;
    ctx.state.query_id = query_id;
    ctx.state.pending_selection_reset = None;
    ctx.state.pending_preserved_selection = None;

    if matches_synchronously(&ctx.props)
        || (query.is_empty() && !matches!(selection, SelectionRefresh::PreserveCurrent { .. }))
    {
        ctx.state.results = ctx
            .state
            .cache
            .initial_results(&ctx.props, &query, &ctx.state.results);
        ctx.state.results_query = query.clone();
    }
    ctx.state.selected = resolve_refreshed_selection(selection, &ctx.props, &ctx.state.results);
    if matches_synchronously(&ctx.props) {
        sync_current_selection(&ctx.props, &mut ctx.state);
        sync_highlight(&ctx.props, &mut ctx.state);
        return Update::render();
    }

    ctx.state.pending_selection_reset =
        (selection == SelectionRefresh::ResetToInitial).then_some(query_id);
    if let SelectionRefresh::PreserveCurrent {
        item_index,
        result_index,
    } = selection
    {
        ctx.state.pending_preserved_selection = Some((item_index, result_index));
        sync_current_selection(&ctx.props, &mut ctx.state);
    }
    if !ctx.state.results.is_empty() {
        sync_highlight(&ctx.props, &mut ctx.state);
    }
    Update::render_with_command(spawn_search(
        ctx.link().clone(),
        query_id,
        query,
        &ctx.props,
        &mut ctx.state,
    ))
}

fn resolve_refreshed_selection<T>(
    selection: SelectionRefresh,
    props: &SearchPaletteProps<T>,
    results: &[SearchResult],
) -> usize {
    match selection {
        SelectionRefresh::PreserveCurrent {
            item_index,
            result_index,
        } => resolve_preserved_selection(item_index, result_index, results),
        SelectionRefresh::ResetToInitial => initial_selection(props, results),
    }
}

fn resolve_preserved_selection(
    item_index: Option<usize>,
    previous_position: usize,
    results: &[SearchResult],
) -> usize {
    if previous_position == NO_SELECTION {
        return NO_SELECTION;
    }
    item_index
        .and_then(|index| results.iter().position(|result| result.item_index == index))
        .unwrap_or_else(|| previous_position.min(results.len().saturating_sub(1)))
}

fn effective_search_line_width<T: Clone + PartialEq + 'static>(
    ctx: &Context<SearchPaletteComponent<T>>,
) -> Option<u16> {
    let mut width = ctx.viewport().w;
    if width == 0 {
        return None;
    }

    if ctx.props.list_config.border {
        width = width.saturating_sub(2);
    }
    width = width.saturating_sub(ctx.props.list_config.padding.horizontal());

    if ctx.props.list_config.scrollbar
        && matches!(
            ctx.props.list_config.scrollbar_config.variant,
            crate::style::ScrollbarVariant::Standalone
        )
    {
        width = width.saturating_sub(1);
    }

    let symbol_width = ctx
        .props
        .list_config
        .selection_symbol
        .as_deref()
        .map(UnicodeWidthStr::width)
        .unwrap_or(0)
        .max(
            ctx.props
                .list_active_symbol
                .as_deref()
                .map(UnicodeWidthStr::width)
                .unwrap_or(0),
        )
        .max(
            ctx.props
                .list_unselected_symbol
                .as_deref()
                .map(UnicodeWidthStr::width)
                .unwrap_or(0),
        ) as u16;

    width = width.saturating_sub(symbol_width);
    width = width.saturating_sub(ctx.props.list_config.item_horizontal_padding.horizontal());

    if width == 0 { None } else { Some(width) }
}

fn matches_synchronously<T>(props: &SearchPaletteProps<T>) -> bool {
    props.match_mode == SearchMatchMode::External || props.items.len() <= sync_match_limit(props)
}

fn sync_match_limit<T>(props: &SearchPaletteProps<T>) -> usize {
    props.sync_match_limit.max(1)
}

fn sort_results_for_display<T>(props: &SearchPaletteProps<T>, results: &mut [SearchResult]) {
    if props.match_mode == SearchMatchMode::External {
        return;
    }
    if props.preserve_item_order || (props.preserve_groups && !props.entries.is_empty()) {
        results.sort_unstable_by_key(|result| result.item_index);
    }
    prioritize_results(props, results);
}

/// Stable-sort matched rows so higher [`SearchItem::priority`] values lead,
/// leaving equal priorities in the order the rules above produced.
///
/// Skipped while `preserve_groups` keeps rows under their headers: there the
/// result order is the visual order that navigation walks, so reordering it
/// would move the selection off the row the user sees.
fn prioritize_results<T>(props: &SearchPaletteProps<T>, results: &mut [SearchResult]) {
    if props.preserve_groups && !props.entries.is_empty() {
        return;
    }
    // A refined query may have only a handful of matches in a large palette.
    let priority = |result: &SearchResult| {
        props
            .items
            .get(result.item_index)
            .map_or(0, |item| item.priority)
    };
    if results.iter().any(|result| priority(result) != 0) {
        results.sort_by_key(|result| Reverse(priority(result)));
    }
}

fn current_selected_item_index(state: &SearchState) -> Option<usize> {
    state
        .results
        .get(state.selected)
        .map(|result| result.item_index)
}

fn clear_pending_reset_after_navigation(
    state: &mut SearchState,
    previous_item_index: Option<usize>,
) {
    if current_selected_item_index(state) != previous_item_index {
        state.pending_selection_reset = None;
        state.pending_preserved_selection = None;
    }
}

fn current_selection_identity<T>(
    props: &SearchPaletteProps<T>,
    state: &SearchState,
) -> Option<SelectionIdentity> {
    let index = current_selected_item_index(state)?;
    let item = props.items.get(index)?;
    Some(match props.item_key {
        Some(key) => SelectionIdentity::Key(key(item)),
        None => SelectionIdentity::SourceIndex(index),
    })
}

fn awaiting_initial_async_results<T>(props: &SearchPaletteProps<T>, state: &SearchState) -> bool {
    state.pending_selection_reset.is_some()
        && state.results.is_empty()
        && (props.auto_select || props.initial_selected_item_index.is_some())
}

fn current_highlight_identity<T>(
    props: &SearchPaletteProps<T>,
    state: &SearchState,
) -> Option<u64> {
    let index = current_selected_item_index(state)?;
    props.items.get(index)?;
    Some(state.sources.get(index))
}

fn sync_highlight<T: Clone>(props: &SearchPaletteProps<T>, state: &mut SearchState) {
    let Some(cb) = &props.on_highlight else {
        state.last_notified_highlight = None;
        return;
    };

    let current = current_highlight_identity(props, state);
    if state.last_notified_highlight == Some(current) {
        return;
    }

    let event = current.and_then(|_| {
        let result = state.results.get(state.selected)?;
        let item = props.items.get(result.item_index)?;
        Some(SearchEvent {
            match_index: state.selected,
            item_index: result.item_index,
            item: item.clone(),
        })
    });
    state.last_notified_highlight = Some(current);
    cb.emit(event);
}

fn remember_current_selection<T>(props: &SearchPaletteProps<T>, state: &mut SearchState) {
    state.last_notified_selection = current_selection_identity(props, state);
}

fn sync_current_selection<T: Clone>(props: &SearchPaletteProps<T>, state: &mut SearchState) {
    let current = current_selection_identity(props, state);

    if !props.sync_selection {
        state.last_notified_selection = current;
        return;
    }

    if current.is_none() {
        state.last_notified_selection = None;
        return;
    }

    if state.last_notified_selection == current {
        return;
    }

    emit_search_event(props, &state.results, state.selected, true);
    state.last_notified_selection = current;
}

fn emit_search_event<T: Clone>(
    props: &SearchPaletteProps<T>,
    results: &[SearchResult],
    match_index: usize,
    is_select: bool,
) {
    let Some(result) = results.get(match_index) else {
        return;
    };
    let Some(item) = props.items.get(result.item_index) else {
        return;
    };

    if !is_select && item.disabled {
        return;
    }

    let event = SearchEvent {
        match_index,
        item_index: result.item_index,
        item: item.clone(),
    };

    if is_select {
        if let Some(cb) = &props.on_select {
            cb.emit(event);
        }
    } else if let Some(cb) = &props.on_activate {
        cb.emit(event);
    }
}

fn navigate_up<T: Clone>(props: &SearchPaletteProps<T>, state: &mut SearchState) {
    let Some(next) = (if state.selected == NO_SELECTION {
        (!state.results.is_empty()).then_some(state.results.len().saturating_sub(1))
    } else {
        List::step_index(
            state.selected,
            state.results.len(),
            -1,
            props.navigation_wrap,
        )
    }) else {
        return;
    };
    if next != state.selected {
        state.selected = next;
        emit_search_event(props, &state.results, state.selected, true);
        remember_current_selection(props, state);
        sync_highlight(props, state);
    }
}

fn navigate_down<T: Clone>(props: &SearchPaletteProps<T>, state: &mut SearchState) {
    let Some(next) = (if state.selected == NO_SELECTION {
        (!state.results.is_empty()).then_some(0)
    } else {
        List::step_index(
            state.selected,
            state.results.len(),
            1,
            props.navigation_wrap,
        )
    }) else {
        return;
    };
    if next != state.selected {
        state.selected = next;
        emit_search_event(props, &state.results, state.selected, true);
        remember_current_selection(props, state);
        sync_highlight(props, state);
    }
}

fn spawn_search<T>(
    link: crate::callback::Link<SearchPaletteMsg>,
    query_id: u64,
    query: Arc<str>,
    props: &SearchPaletteProps<T>,
    state: &mut SearchState,
) -> crate::core::component::Command {
    let item_count = props.items.len();
    let task = (!query.trim().is_empty()).then(|| {
        let search = state.cache.plan(props, &query, &state.results);
        let snapshot = state.cache.snapshot(props);
        (snapshot, search)
    });
    link.command_keyed("search", TaskPolicy::LatestOnly, move |link| {
        if link.is_cancelled() {
            return;
        }
        let results = match task {
            Some((snapshot, search)) => snapshot.search(search),
            None => all_item_results(item_count),
        };
        let _ = link.send_if_not_cancelled(SearchPaletteMsg::ResultsReady { query_id, results });
    })
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use std::sync::Arc;

    use super::super::matching::{all_item_results, build_search_entries, match_items};
    use super::{
        QuerySource, SearchPaletteMsg, SearchState, navigate_down, navigate_up,
        resolve_initial_result_index, search_input_key_interceptor, sync_current_selection,
    };
    use crate::callback::{Callback, Dispatcher, KeyHandler, Link, ScopeId};
    use crate::core::component::{Component, Context, Update, UpdateLevel};
    use crate::core::element::Element;
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};
    use crate::core::node::NodeKind;
    use crate::runtime::RuntimeCore;
    use crate::style::{CaretShape, Length, Rect, Theme};
    use crate::widgets::{
        ListConfig, SearchEntry, SearchEvent, SearchItem, SearchMatchMode, SearchPalette,
        ThemeProvider,
    };

    fn initial_results<T>(
        props: &super::SearchPaletteProps<T>,
        query: &str,
    ) -> Vec<super::SearchResult> {
        super::SearchCache::default().initial_results(props, &Arc::from(query), &[])
    }

    struct MutatingItemsRoot {
        query: &'static str,
        selected: Option<usize>,
        limit: usize,
        activated: Rc<RefCell<Vec<Arc<str>>>>,
        selections: Rc<RefCell<Vec<Arc<str>>>>,
    }

    struct LoadingItemsRoot(Rc<Cell<usize>>);

    impl Component for LoadingItemsRoot {
        type Message = ();
        type Properties = ();
        type State = bool;

        fn create_state(&self, _: &()) -> bool {
            false
        }
        fn update(&mut self, _: (), ctx: &mut Context<Self>) -> Update {
            ctx.state = true;
            Update::render()
        }
        fn view(&self, ctx: &Context<Self>) -> Element {
            let selected = self.0.clone();
            SearchPalette::new()
                .items(
                    (0..if ctx.state { 4 } else { 0 })
                        .map(|index| SearchItem::new(format!("item-{index}"), index)),
                )
                .item_key(|item| item.label.clone())
                .initial_selected_item_index(Some(2))
                .sync_selection(true)
                .on_select(Callback::new(move |event: SearchEvent<usize>| {
                    selected.set(event.item.value)
                }))
                .into()
        }
    }

    #[test]
    fn loading_an_empty_palette_honors_the_initial_selection() {
        let selected = Rc::new(Cell::new(99));
        let mut backend = crate::TestBackend::new(LoadingItemsRoot(selected.clone()));
        backend.render();
        assert_eq!(selected.get(), 99);
        backend.dispatch(()).unwrap();
        backend.render();
        assert_eq!(selected.get(), 2);
    }

    impl Component for MutatingItemsRoot {
        type Message = Vec<&'static str>;
        type Properties = ();
        type State = (Vec<&'static str>, bool);

        fn create_state(&self, _: &()) -> Self::State {
            (
                vec!["hidden", "keep/a", "hidden-other", "keep/b", "keep/c"],
                false,
            )
        }

        fn update(&mut self, rows: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = (rows, true);
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let activated = self.activated.clone();
            let selections = self.selections.clone();
            SearchPalette::new()
                .items(ctx.state.0.iter().enumerate().map(|(index, label)| {
                    SearchItem::new(*label, index).priority(i32::from(ctx.state.1))
                }))
                .item_key(|item| item.label.clone())
                .query(self.query)
                .match_mode(SearchMatchMode::Hybrid)
                .sync_match_limit(self.limit)
                .auto_select(self.selected.is_some())
                .initial_selected_item_index(self.selected)
                .sync_selection(true)
                .on_select(Callback::new(move |event: SearchEvent<usize>| {
                    selections.borrow_mut().push(event.item.label)
                }))
                .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                    activated.borrow_mut().push(event.item.label)
                }))
                .height(Length::Px(8))
                .into()
        }
    }

    #[test]
    fn item_mutations_preserve_identity_or_nearest_visible_position_sync_and_async() {
        for limit in [100, 1] {
            for (query, selected, remove, expected) in [
                ("", 3, Some(3), Some("keep/c")),
                ("", 4, Some(4), Some("keep/b")),
                ("keep", 3, Some(3), Some("keep/c")),
                ("keep", 4, Some(4), Some("keep/b")),
                ("keep", 3, Some(1), Some("keep/b")),
                ("keep", 3, None, Some("keep/b")),
                ("keep", 3, Some(98), Some("keep/b")),
                ("keep", 3, Some(99), None),
            ] {
                let activated = Rc::new(RefCell::new(Vec::new()));
                let selections = Rc::new(RefCell::new(Vec::new()));
                let bounds = Rect {
                    x: 0,
                    y: 0,
                    w: 40,
                    h: 12,
                };
                let mut runtime = RuntimeCore::new_test(
                    MutatingItemsRoot {
                        query,
                        selected: Some(selected),
                        limit,
                        activated: activated.clone(),
                        selections: selections.clone(),
                    },
                    (),
                    Rect::default(),
                    Theme::default(),
                    crate::app::context::SurfaceMode::Fullscreen,
                    Rc::new(Cell::new(true)),
                );
                runtime.render_element(bounds, None, None, None);
                let mut rows = vec!["hidden", "keep/a", "hidden-other", "keep/b", "keep/c"];
                let results_for = |rows: &[&str]| {
                    let items: Vec<_> = rows
                        .iter()
                        .enumerate()
                        .map(|(index, label)| SearchItem::new(*label, index))
                        .collect();
                    initial_results(
                        &SearchPalette::new()
                            .items(items)
                            .sync_match_limit(100)
                            .match_mode(SearchMatchMode::Hybrid)
                            .props,
                        query,
                    )
                };
                if limit == 1 {
                    runtime
                        .update_from_boxed(
                            ScopeId(2),
                            Box::new(SearchPaletteMsg::ResultsReady {
                                query_id: 1,
                                results: results_for(&rows),
                            }),
                        )
                        .unwrap();
                }
                match remove {
                    Some(99) => rows.clear(),
                    Some(98) => {}
                    Some(index) => {
                        rows.remove(index);
                    }
                    None => rows.reverse(),
                }
                runtime
                    .update_from_boxed(ScopeId(1), Box::new(rows.clone()))
                    .unwrap();
                runtime.render_element(bounds, None, None, None);
                if limit == 1 && rows.len() > 1 {
                    runtime
                        .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                        .unwrap();
                    assert_eq!(
                        activated.borrow().last().map(|label| label.as_ref()),
                        expected,
                        "pending: {query}: {remove:?}"
                    );
                    runtime
                        .update_from_boxed(
                            ScopeId(2),
                            Box::new(SearchPaletteMsg::ResultsReady {
                                query_id: 2,
                                results: results_for(&rows),
                            }),
                        )
                        .unwrap();
                }
                runtime
                    .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                    .unwrap();
                if let Some(expected) = expected {
                    assert_eq!(
                        selections.borrow().last().map(|label| label.as_ref()),
                        Some(expected)
                    );
                }
                assert_eq!(
                    activated.borrow().last().map(|label| label.as_ref()),
                    expected,
                    "{limit}: {query}: {remove:?}"
                );
            }
        }
    }

    #[test]
    fn pending_async_item_replacement_remaps_results_without_a_selection() {
        let activated = Rc::new(RefCell::new(Vec::new()));
        let selections = Rc::new(RefCell::new(Vec::new()));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 12,
        };
        let mut runtime = RuntimeCore::new_test(
            MutatingItemsRoot {
                query: "keep",
                selected: None,
                limit: 1,
                activated: activated.clone(),
                selections: selections.clone(),
            },
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        runtime.render_element(bounds, None, None, None);
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 1,
                    results: all_item_results(5)
                        .into_iter()
                        .filter(|result| [1, 3, 4].contains(&result.item_index))
                        .collect(),
                }),
            )
            .unwrap();
        assert!(selections.borrow().is_empty());

        runtime
            .update_from_boxed(
                ScopeId(1),
                Box::new(vec!["keep/b", "unrelated", "keep/c", "also unrelated"]),
            )
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        // Keep the replacement search pending while navigating and activating a retained match.
        assert!(selections.borrow().is_empty());
        runtime
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
            .unwrap();
        runtime
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
            .unwrap();
        assert_eq!(activated.borrow().as_slice(), &[Arc::<str>::from("keep/b")]);
    }

    struct RefreshRoot {
        items: Vec<SearchItem<usize>>,
        seed: Option<usize>,
        keyed: bool,
        limit: usize,
        selections: Rc<RefCell<Vec<Arc<str>>>>,
        activated: Rc<RefCell<Vec<Arc<str>>>>,
    }

    impl Component for RefreshRoot {
        type Message = (Vec<SearchItem<usize>>, Option<usize>);
        type Properties = ();
        type State = Self::Message;

        fn create_state(&self, _: &()) -> Self::State {
            (self.items.clone(), self.seed)
        }

        fn update(&mut self, message: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = message;
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let selections = self.selections.clone();
            let activated = self.activated.clone();
            let palette = SearchPalette::new()
                .items(ctx.state.0.clone())
                .initial_selected_item_index(ctx.state.1)
                .sync_match_limit(self.limit)
                .sync_selection(true)
                .on_select(Callback::new(move |event: SearchEvent<usize>| {
                    selections.borrow_mut().push(event.item.label)
                }))
                .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                    activated.borrow_mut().push(event.item.label)
                }));
            if self.keyed {
                palette.item_key(|item| item.label.clone()).into()
            } else {
                palette.into()
            }
        }
    }

    fn refresh_runtime(root: RefreshRoot) -> RuntimeCore<RefreshRoot> {
        let mut runtime = RuntimeCore::new_test(
            root,
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        render_refresh_runtime(&mut runtime);
        runtime
    }

    fn render_refresh_runtime(runtime: &mut RuntimeCore<RefreshRoot>) {
        runtime.render_element(
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 12,
            },
            None,
            None,
            None,
        );
    }

    #[test]
    fn pending_empty_query_refresh_activates_the_remapped_row_beyond_the_sync_limit() {
        for removed in [149, 150] {
            let selections = Rc::new(RefCell::new(Vec::new()));
            let activated = Rc::new(RefCell::new(Vec::new()));
            let mut items: Vec<_> = (0..500)
                .map(|index| SearchItem::new(format!("item-{index}"), index))
                .collect();
            let mut runtime = refresh_runtime(RefreshRoot {
                items: items.clone(),
                seed: None,
                keyed: true,
                limit: 100,
                selections: selections.clone(),
                activated: activated.clone(),
            });
            runtime
                .update_from_boxed(
                    ScopeId(2),
                    Box::new(SearchPaletteMsg::ResultsReady {
                        query_id: 1,
                        results: all_item_results(items.len()),
                    }),
                )
                .unwrap();
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::Selected(150)))
                .unwrap();
            items.remove(removed);
            for (index, item) in items.iter_mut().enumerate() {
                item.value = index;
            }
            runtime
                .update_from_boxed(ScopeId(1), Box::new((items.clone(), None::<usize>)))
                .unwrap();
            render_refresh_runtime(&mut runtime);
            let expected = if removed == 150 {
                "item-151"
            } else {
                "item-150"
            };
            assert_eq!(selections.borrow().last().unwrap().as_ref(), expected);
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                .unwrap();
            assert_eq!(activated.borrow().last().unwrap().as_ref(), expected);
            runtime
                .update_from_boxed(
                    ScopeId(2),
                    Box::new(SearchPaletteMsg::ResultsReady {
                        query_id: 2,
                        results: all_item_results(items.len()),
                    }),
                )
                .unwrap();
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                .unwrap();
            assert_eq!(activated.borrow().last().unwrap().as_ref(), expected);
        }
    }

    #[test]
    fn duplicate_values_keep_the_selected_source_index_on_metadata_refresh() {
        for mutation in 0..3 {
            let selections = Rc::new(RefCell::new(Vec::new()));
            let activated = Rc::new(RefCell::new(Vec::new()));
            let mut items = vec![SearchItem::new("A", 0_usize), SearchItem::new("B", 0_usize)];
            let mut runtime = refresh_runtime(RefreshRoot {
                items: items.clone(),
                seed: Some(1),
                keyed: false,
                limit: 100,
                selections: selections.clone(),
                activated: activated.clone(),
            });
            match mutation {
                0 => items[0].label = "A updated".into(),
                1 => items[0].description = Some("updated".into()),
                _ => items[0].priority = 2,
            }
            runtime
                .update_from_boxed(ScopeId(1), Box::new((items, Some(1_usize))))
                .unwrap();
            render_refresh_runtime(&mut runtime);
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                .unwrap();
            assert_eq!(activated.borrow().last().unwrap().as_ref(), "B");
            assert_eq!(selections.borrow().len(), 1);
        }
    }

    #[test]
    fn removed_user_selection_notifies_the_new_identity_with_an_unchanged_seed() {
        for seed in [None, Some(0)] {
            let selections = Rc::new(RefCell::new(Vec::new()));
            let activated = Rc::new(RefCell::new(Vec::new()));
            let mut runtime = refresh_runtime(RefreshRoot {
                items: vec![
                    SearchItem::new("A", 0_usize),
                    SearchItem::new("B", 1_usize),
                    SearchItem::new("C", 2_usize),
                ],
                seed,
                keyed: true,
                limit: 100,
                selections: selections.clone(),
                activated,
            });
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
                .unwrap();
            assert_eq!(selections.borrow().last().unwrap().as_ref(), "B");
            runtime
                .update_from_boxed(
                    ScopeId(1),
                    Box::new((
                        vec![SearchItem::new("A", 0_usize), SearchItem::new("C", 1_usize)],
                        seed,
                    )),
                )
                .unwrap();
            render_refresh_runtime(&mut runtime);
            assert_eq!(selections.borrow().last().unwrap().as_ref(), "C");
            assert_eq!(selections.borrow().len(), 3);
        }
    }

    #[test]
    fn keyed_reordering_keeps_selection_without_a_duplicate_notification() {
        for limit in [100, 1] {
            let selections = Rc::new(RefCell::new(Vec::new()));
            let activated = Rc::new(RefCell::new(Vec::new()));
            let items = vec![
                SearchItem::new("A", 0_usize),
                SearchItem::new("B", 1),
                SearchItem::new("C", 2),
            ];
            let mut runtime = refresh_runtime(RefreshRoot {
                items: items.clone(),
                seed: None,
                keyed: true,
                limit,
                selections: selections.clone(),
                activated: activated.clone(),
            });
            if limit == 1 {
                runtime
                    .update_from_boxed(
                        ScopeId(2),
                        Box::new(SearchPaletteMsg::ResultsReady {
                            query_id: 1,
                            results: all_item_results(items.len()),
                        }),
                    )
                    .unwrap();
            }
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
                .unwrap();
            assert_eq!(selections.borrow().last().unwrap().as_ref(), "B");
            let notifications = selections.borrow().len();
            // Values also shift to match the new source indices, as in index-backed pickers.
            runtime
                .update_from_boxed(
                    ScopeId(1),
                    Box::new((
                        vec![
                            SearchItem::new("B", 0_usize),
                            SearchItem::new("A", 1),
                            SearchItem::new("C", 2),
                        ],
                        None::<usize>,
                    )),
                )
                .unwrap();
            render_refresh_runtime(&mut runtime);
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                .unwrap();
            assert_eq!(activated.borrow().last().unwrap().as_ref(), "B");
            assert_eq!(
                selections.borrow().len(),
                notifications,
                "pending refresh must not repeat B"
            );
            if limit == 1 {
                runtime
                    .update_from_boxed(
                        ScopeId(2),
                        Box::new(SearchPaletteMsg::ResultsReady {
                            query_id: 2,
                            results: all_item_results(items.len()),
                        }),
                    )
                    .unwrap();
            }
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                .unwrap();
            assert_eq!(activated.borrow().last().unwrap().as_ref(), "B");
            assert_eq!(
                selections.borrow().len(),
                notifications,
                "completed refresh must not repeat B"
            );
        }
    }

    #[test]
    fn structural_refresh_honors_explicit_reseeds_but_preserves_same_key_index_churn() {
        for (old_seed, new_seed, expected) in [
            (None, Some(2_usize), "B"),
            (Some(1), Some(3), "D"),
            (Some(1), Some(2), "C"),
        ] {
            let selections = Rc::new(RefCell::new(Vec::new()));
            let activated = Rc::new(RefCell::new(Vec::new()));
            let mut runtime = refresh_runtime(RefreshRoot {
                items: vec![
                    SearchItem::new("A", 0_usize),
                    SearchItem::new("B", 1_usize),
                    SearchItem::new("C", 2_usize),
                ],
                seed: old_seed,
                keyed: true,
                limit: 100,
                selections: selections.clone(),
                activated: activated.clone(),
            });
            // Navigation supersedes the original seed; a shifted seed for B must not undo it.
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateLast))
                .unwrap();
            runtime
                .update_from_boxed(
                    ScopeId(1),
                    Box::new((
                        vec![
                            SearchItem::new("X", 0_usize),
                            SearchItem::new("A", 1_usize),
                            SearchItem::new("B", 2_usize),
                            SearchItem::new("D", 3_usize),
                            SearchItem::new("C", 4_usize),
                        ],
                        new_seed,
                    )),
                )
                .unwrap();
            render_refresh_runtime(&mut runtime);
            runtime
                .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
                .unwrap();
            assert_eq!(activated.borrow().last().unwrap().as_ref(), expected);
            assert_eq!(selections.borrow().last().unwrap().as_ref(), expected);
        }
    }

    struct PaletteRoot {
        view_count: Rc<Cell<usize>>,
    }

    struct AccessoryPaletteRoot {
        submitted: Rc<Cell<usize>>,
        selected: Rc<Cell<Option<usize>>>,
        activated: Rc<Cell<Option<usize>>>,
    }

    impl Component for AccessoryPaletteRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _: &()) {}

        fn update(&mut self, _: (), _: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _: &Context<Self>) -> Element {
            let submitted = self.submitted.clone();
            let selected = self.selected.clone();
            let activated = self.activated.clone();
            SearchPalette::new()
                .items([
                    SearchItem::new("apple", 1_usize),
                    SearchItem::new("apricot", 2),
                ])
                .auto_select(false)
                .placeholder("Find fruit")
                .input_accessory(crate::widgets::Text::new("Submit"))
                .input_key_interceptor(KeyHandler::new(move |key| {
                    if key.code != KeyCode::Enter {
                        return false;
                    }
                    submitted.set(submitted.get() + 1);
                    true
                }))
                .on_select(Callback::new(move |event: SearchEvent<usize>| {
                    selected.set(Some(event.item.value));
                }))
                .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                    activated.set(Some(event.item.value));
                }))
                .into()
        }
    }

    #[test]
    fn input_accessory_shares_the_input_row_and_enter_can_submit_before_selection() {
        let submitted = Rc::new(Cell::new(0));
        let selected = Rc::new(Cell::new(None));
        let activated = Rc::new(Cell::new(None));
        let mut backend = crate::TestBackend::new(AccessoryPaletteRoot {
            submitted: submitted.clone(),
            selected: selected.clone(),
            activated: activated.clone(),
        });
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 6,
        });
        backend.render();
        backend.focus_next();
        let frame = backend.capture_frame().plain_text();
        assert!(
            frame
                .lines()
                .any(|line| line.contains("Find fruit") && line.contains("Submit"))
        );

        press(&mut backend, KeyCode::Enter, KeyMods::default());
        assert_eq!(submitted.get(), 1);
        assert_eq!(activated.get(), None);

        press(&mut backend, KeyCode::Down, KeyMods::default());
        assert_eq!(selected.get(), Some(1));
        press(&mut backend, KeyCode::Enter, KeyMods::default());
        assert_eq!(activated.get(), Some(1));
        assert_eq!(submitted.get(), 1);

        press(&mut backend, KeyCode::Char('a'), KeyMods::default());
        press(&mut backend, KeyCode::Enter, KeyMods::default());
        assert_eq!(submitted.get(), 2);

        press(&mut backend, KeyCode::Down, KeyMods::default());
        activated.set(None);
        press(&mut backend, KeyCode::Left, KeyMods::default());
        press(&mut backend, KeyCode::Enter, KeyMods::default());
        assert_eq!(
            activated.get(),
            Some(1),
            "moving the cursor keeps the row selected"
        );
        assert_eq!(submitted.get(), 2);
    }

    struct HeaderPaletteRoot {
        controlled: bool,
    }

    impl Component for HeaderPaletteRoot {
        type Message = ();
        type Properties = ();
        type State = bool;

        fn create_state(&self, _props: &()) -> bool {
            false
        }

        fn update(&mut self, _msg: (), ctx: &mut Context<Self>) -> Update {
            ctx.state = !ctx.state;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let mut palette = SearchPalette::new()
                .items((0..20).map(|i| SearchItem::new(format!("result-{i}"), i)))
                .height(Length::Px(6))
                .placeholder("Find a result")
                .results_header(
                    crate::widgets::Text::new(if ctx.state {
                        "Updated categories"
                    } else {
                        "Categories"
                    })
                    .height(Length::Px(1)),
                );
            if self.controlled {
                palette = palette.query("");
            }
            palette.into()
        }
    }

    /// One palette across pages, with a scrolling tab strip above its results. `(page, query)`.
    struct PagedPaletteRoot;

    const PAGE_LABELS: [&str; 8] = [
        "alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel",
    ];

    impl Component for PagedPaletteRoot {
        type Message = usize;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            6
        }

        fn update(&mut self, page: usize, ctx: &mut Context<Self>) -> Update {
            ctx.state = page;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let page = ctx.state;
            SearchPalette::new()
                .items((0..10).map(|i| SearchItem::new(format!("page{i}"), i)))
                .height(Length::Px(8))
                .initial_query(format!("page{page}"))
                .initial_selected_item_index(Some(page))
                .reset_key(page.to_string())
                .results_header(
                    crate::widgets::DraggableTabBar::new()
                        .tabs(
                            PAGE_LABELS
                                .iter()
                                .map(|label| crate::widgets::DraggableTab::new(*label)),
                        )
                        .selected(page)
                        .show_close_buttons(false)
                        .border(false)
                        .divider(' ')
                        .height(Length::Px(1)),
                )
                .into()
        }
    }

    #[test]
    fn a_new_reset_key_reseeds_the_query_and_keeps_the_header_mounted() {
        let mut backend = crate::TestBackend::new(PagedPaletteRoot);
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 8,
        });
        backend.render();
        let strip = |frame: &str| {
            frame
                .lines()
                .find(|line| line.contains("golf") || line.contains("foxtrot"))
                .map(str::to_string)
                .unwrap_or_else(|| panic!("no tab strip in:\n{frame}"))
        };
        let first = backend.capture_frame().plain_text();
        assert!(first.contains("page6"), "seeded on mount:\n{first}");
        assert!(first.contains("golf"), "opens on its active tab:\n{first}");

        backend.dispatch(5).unwrap();
        backend.render();
        let second = backend.capture_frame().plain_text();
        assert!(second.contains("page5"), "reseeded query:\n{second}");
        assert!(!second.contains("page6"), "old query left:\n{second}");
        // A remounted bar would rebuild its position from the start and move the neighbor it was
        // told to show out to the far edge; a mounted one finds it on screen and stays put.
        assert_eq!(strip(&first), strip(&second), "the tab strip moved");
    }

    /// Keep the query empty on every page, so nothing but the new key tells the Input it moved.
    struct EmptyPagesRoot;

    impl Component for EmptyPagesRoot {
        type Message = usize;
        type Properties = ();
        type State = usize;

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            0
        }

        fn update(&mut self, page: usize, ctx: &mut Context<Self>) -> Update {
            ctx.state = page;
            Update::full()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            SearchPalette::new()
                .items((0..3).map(|i| SearchItem::new(format!("result-{i}"), i)))
                .height(Length::Px(6))
                .reset_key(ctx.state.to_string())
                .into()
        }
    }

    fn press<C: Component<Properties = ()>>(
        backend: &mut crate::TestBackend<C>,
        code: KeyCode,
        mods: KeyMods,
    ) {
        backend.send_key(KeyEvent::new(code, mods)).unwrap();
        backend.render();
    }

    #[test]
    fn a_new_reset_key_starts_the_search_fields_undo_history_over() {
        let mut backend = crate::TestBackend::new(EmptyPagesRoot);
        backend.set_viewport(Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 6,
        });
        backend.render();
        backend.focus_next();
        let undo = KeyMods {
            ctrl: true,
            ..KeyMods::NONE
        };

        // Undo works on the page the text was typed on, so what it restores below is a real leak.
        press(&mut backend, KeyCode::Char('f'), KeyMods::NONE);
        press(&mut backend, KeyCode::Backspace, KeyMods::NONE);
        press(&mut backend, KeyCode::Char('z'), undo);
        assert!(
            backend.capture_frame().plain_text().contains('f'),
            "undo restores text on its own page"
        );
        press(&mut backend, KeyCode::Backspace, KeyMods::NONE);

        backend.dispatch(1).unwrap();
        backend.render();
        let focused = backend.focused();
        press(&mut backend, KeyCode::Char('z'), undo);

        let frame = backend.capture_frame().plain_text();
        let query = frame.lines().next().unwrap_or_default();
        assert!(!query.contains('f'), "undo reached the last page:\n{frame}");
        assert!(focused.is_some(), "the search field keeps focus");
        assert_eq!(backend.focused(), focused);
    }

    struct MutableRendererRoot {
        palette: SearchPalette<usize>,
        updated: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Component for MutableRendererRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &()) {}

        fn update(&mut self, _msg: (), _ctx: &mut Context<Self>) -> Update {
            self.updated
                .store(true, std::sync::atomic::Ordering::Relaxed);
            Update::full()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            // Keep every prop, including callback and optional header identity, unchanged.
            self.palette.clone().into()
        }
    }

    #[test]
    fn parent_updates_refresh_mutable_render_callbacks_with_equal_palette_props() {
        use crate::widgets::{ListItem, ListItemGutter, ListItemStatus, Text};
        use std::sync::atomic::{AtomicBool, Ordering};

        for with_header in [false, true] {
            for renderer in 0..3 {
                let updated = Arc::new(AtomicBool::new(false));
                let state = updated.clone();
                let mut palette = SearchPalette::new()
                    .items([SearchItem::new("result", 0)])
                    .height(Length::Px(6));
                palette = match renderer {
                    0 => palette.render_item(Arc::new(move |_, _| {
                        Some(ListItem::new(if state.load(Ordering::Relaxed) {
                            "ROWNEW"
                        } else {
                            "ROWOLD"
                        }))
                    })),
                    1 => palette.item_status(Arc::new(move |_, _| {
                        Some(ListItemStatus::text(if state.load(Ordering::Relaxed) {
                            "STATUSNEW"
                        } else {
                            "STATUSOLD"
                        }))
                    })),
                    _ => palette.item_gutter(Arc::new(move |_, _| {
                        Some(ListItemGutter::text(if state.load(Ordering::Relaxed) {
                            "GUTTERNEW"
                        } else {
                            "GUTTEROLD"
                        }))
                    })),
                };
                if with_header {
                    palette = palette.results_header(Text::new("Categories").height(Length::Px(1)));
                }
                let mut backend = crate::TestBackend::new(MutableRendererRoot { palette, updated });
                backend.set_viewport(Rect {
                    x: 0,
                    y: 0,
                    w: 40,
                    h: 8,
                });
                backend.render();
                assert!(backend.capture_frame().plain_text().contains("OLD"));
                backend.dispatch(()).unwrap();
                backend.render();
                let frame = backend.capture_frame().plain_text();
                assert!(
                    frame.contains("NEW"),
                    "renderer {renderer}, header {with_header}:\n{frame}"
                );
                assert!(!frame.contains("OLD"), "stale callback output:\n{frame}");
            }
        }
    }

    #[test]
    fn results_header_follows_search_and_updates_in_both_query_modes() {
        for controlled in [false, true] {
            let mut backend = crate::TestBackend::new(HeaderPaletteRoot { controlled });
            backend.set_viewport(Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 6,
            });
            backend.render();
            let frame = backend.capture_frame().plain_text();
            let header_row = frame
                .lines()
                .position(|line| line.contains("Categories"))
                .unwrap();
            let result_row = frame
                .lines()
                .position(|line| line.contains("result-0"))
                .unwrap();
            assert!(header_row < result_row, "header above results:\n{frame}");
            if !controlled {
                let input_row = frame
                    .lines()
                    .position(|line| line.contains("Find a result"))
                    .unwrap();
                assert!(input_row < header_row, "search above header:\n{frame}");
            }
            let last_result = if controlled { "result-4" } else { "result-2" };
            assert!(
                frame.contains(last_result),
                "results fill the remaining height:\n{frame}"
            );
            assert!(
                !frame.contains("result-5"),
                "results stay inside the palette height:\n{frame}"
            );
            backend.dispatch(()).unwrap();
            backend.render();
            assert!(
                backend
                    .capture_frame()
                    .plain_text()
                    .contains("Updated categories")
            );
        }
    }

    impl Component for PaletteRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            self.view_count.set(self.view_count.get() + 1);
            SearchPalette::<usize>::new()
                .items((0..8).map(|i| SearchItem::new(format!("item-{i}"), i)))
                .sync_match_limit(8)
                .height(Length::Px(4))
                .into()
        }
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyMods::default())
    }

    #[test]
    fn navigation_requires_physical_left_alt_and_no_other_modifiers() {
        use crate::{KeyMods, ModifierSide, ModifierSides};
        let alt_on = |side| ModifierSides {
            alt: side,
            ..ModifierSides::UNKNOWN
        };
        for side in [
            ModifierSide::Unknown,
            ModifierSide::Right,
            ModifierSide::Both,
        ] {
            let event = KeyEvent::new(KeyCode::Char('j'), KeyMods::ALT).with_sides(alt_on(side));
            assert!(super::nav_key_to_msg(event).is_none());
        }
        let event =
            KeyEvent::new(KeyCode::Char('j'), KeyMods::ALT).with_sides(alt_on(ModifierSide::Left));
        std::assert_matches!(
            super::nav_key_to_msg(event),
            Some(SearchPaletteMsg::NavigateDown)
        );
        std::assert_matches!(
            super::nav_key_to_msg(KeyEvent {
                code: KeyCode::Char('k'),
                ..event
            }),
            Some(SearchPaletteMsg::NavigateUp)
        );
        assert!(
            super::nav_key_to_msg(KeyEvent {
                mods: KeyMods {
                    ctrl: true,
                    ..event.mods
                },
                ..event
            })
            .is_none()
        );
        assert!(super::nav_key_to_msg(key(KeyCode::Char('j'))).is_none());
    }

    #[test]
    fn initial_results_match_synchronously_within_limit() {
        let palette = SearchPalette::<usize>::new()
            .items((0..3).map(|i| SearchItem::new(format!("item-{i}"), i)))
            .sync_match_limit(3);

        let results = initial_results(&palette.props, "item-2");

        assert_eq!(results.len(), 1);
        assert_eq!(results[0].item_index, 2);
    }

    #[test]
    fn initial_results_defer_non_empty_query_above_limit() {
        let palette = SearchPalette::<usize>::new()
            .items((0..3).map(|i| SearchItem::new(format!("item-{i}"), i)))
            .sync_match_limit(2);

        let results = initial_results(&palette.props, "item-2");

        assert!(results.is_empty());
    }

    #[test]
    fn navigation_update_is_scoped_layout_not_full_root_render() {
        let view_count = Rc::new(Cell::new(0));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let mut runtime = RuntimeCore::new_test(
            PaletteRoot {
                view_count: Rc::clone(&view_count),
            },
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );

        runtime.init();
        runtime.render_element(bounds, None, None, None);
        assert_eq!(view_count.get(), 1);

        let palette_scope = ScopeId(2);
        let level = runtime
            .update_from_boxed(palette_scope, Box::new(SearchPaletteMsg::NavigateDown))
            .expect("palette navigation should update");

        assert_eq!(level, UpdateLevel::Render);
        assert!(runtime.refresh_cached_scopes(&[palette_scope], bounds, None));
        assert!(runtime.reconcile_cached_element(bounds, None, None, None));
        assert_eq!(view_count.get(), 1);
    }

    #[test]
    fn zero_sync_limit_clamps_to_one() {
        let palette = SearchPalette::<usize>::new()
            .items((0..2).map(|i| SearchItem::new(format!("item-{i}"), i)))
            .sync_match_limit(0);

        let results = initial_results(&palette.props, "");

        assert_eq!(results.len(), 1);
    }

    #[test]
    fn list_symbol_column_convenience_overrides_list_config_default() {
        let palette = SearchPalette::<usize>::new().list_symbol_column(false);

        assert_eq!(palette.props.list_symbol_column, Some(false));
    }

    #[test]
    fn input_caret_shape_defaults_to_theme_inheritance() {
        let palette = SearchPalette::<usize>::new();
        assert_eq!(palette.props.input_caret_shape, None);

        let palette = SearchPalette::<usize>::new().input_caret_shape(CaretShape::Bar);
        assert_eq!(palette.props.input_caret_shape, Some(CaretShape::Bar));
    }

    struct ThemedPaletteRoot;

    impl Component for ThemedPaletteRoot {
        type Message = ();
        type Properties = ();
        type State = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {}

        fn update(&mut self, _msg: Self::Message, _ctx: &mut Context<Self>) -> Update {
            Update::none()
        }

        fn view(&self, _ctx: &Context<Self>) -> Element {
            ThemeProvider::new(Theme::default().caret_shape(CaretShape::Underline))
                .child(
                    SearchPalette::<usize>::new()
                        .items([SearchItem::new("item", 1)])
                        .height(Length::Px(4)),
                )
                .into()
        }
    }

    #[test]
    fn realized_input_inherits_theme_caret_shape_without_palette_override() {
        let mut runtime = RuntimeCore::new_test(
            ThemedPaletteRoot,
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );

        runtime.init();
        runtime.render_element(
            Rect {
                x: 0,
                y: 0,
                w: 40,
                h: 10,
            },
            None,
            None,
            None,
        );

        let input = runtime
            .tree
            .iter()
            .find_map(|node| match &node.kind {
                NodeKind::Input(input) => Some((input, node.active_theme().caret.shape)),
                _ => None,
            })
            .expect("search palette should realize its query input");

        assert_eq!(input.0.caret_shape, None);
        assert_eq!(input.1, CaretShape::Underline);
    }

    /// Three rows that all match "target" with different scores, so priority has
    /// something to reorder and ties have an order worth preserving.
    fn priority_items(priorities: [i32; 3]) -> Vec<SearchItem<usize>> {
        ["target alpha", "bravo target", "target charlie"]
            .into_iter()
            .zip(priorities)
            .enumerate()
            .map(|(index, (label, priority))| SearchItem::new(label, index).priority(priority))
            .collect()
    }

    fn result_order(palette: &SearchPalette<usize>, query: &str) -> Vec<usize> {
        initial_results(&palette.props, query)
            .iter()
            .map(|result| result.item_index)
            .collect()
    }

    #[test]
    fn priority_leads_results_and_leaves_ties_in_score_order() {
        let baseline = result_order(
            &SearchPalette::<usize>::new().items(priority_items([0, 0, 0])),
            "target",
        );
        let prioritized = result_order(
            &SearchPalette::<usize>::new().items(priority_items([0, 5, 0])),
            "target",
        );

        // The prioritized row does not lead on score alone, so the move is the flag's doing.
        assert_ne!(baseline.first(), Some(&1));
        assert_eq!(prioritized.first(), Some(&1));

        let ties: Vec<usize> = prioritized[1..].to_vec();
        let scored: Vec<usize> = baseline.into_iter().filter(|index| *index != 1).collect();
        assert_eq!(ties, scored);
    }

    #[test]
    fn priority_leads_the_unfiltered_list() {
        let palette = SearchPalette::<usize>::new().items(priority_items([0, 5, 0]));

        assert_eq!(result_order(&palette, ""), vec![1, 0, 2]);
    }

    /// Under `preserve_groups` the result order is the visual order navigation
    /// walks, so priority must not reshuffle it.
    #[test]
    fn priority_leaves_grouped_results_in_visual_order() {
        let palette = SearchPalette::<usize>::new()
            .entries([
                SearchEntry::header("Models"),
                SearchEntry::item("target alpha", 0),
                SearchEntry::item("bravo target", 1).priority(5),
                SearchEntry::item("target charlie", 2),
            ])
            .preserve_groups(true);

        assert_eq!(result_order(&palette, "target"), vec![0, 1, 2]);
    }

    #[test]
    fn priority_leads_within_preserved_item_order() {
        let palette = SearchPalette::<usize>::new()
            .items(priority_items([0, 5, 0]))
            .preserve_item_order(true);

        assert_eq!(result_order(&palette, "target"), vec![1, 0, 2]);
    }

    #[test]
    fn list_config_keeps_new_leading_column_fields() {
        let config = ListConfig::new()
            .symbol_column(false)
            .gutter_gap(2)
            .gutter_for_non_selectable(true);
        let palette = SearchPalette::<usize>::new().list_config(config);

        assert!(!palette.props.list_config.symbol_column);
        assert_eq!(palette.props.list_config.gutter_gap, 2);
        assert!(palette.props.list_config.gutter_for_non_selectable);
    }

    #[test]
    fn empty_text_padding_updates_list_config() {
        let palette = SearchPalette::<usize>::new().empty_text_padding((0, 0, 0, 1));
        assert_eq!(
            palette.props.list_config.empty_text_padding,
            crate::style::Padding::from((0, 0, 0, 1))
        );
    }

    #[test]
    fn sync_selection_emits_current_item_only_once() {
        let selected = Rc::new(RefCell::new(Vec::new()));
        let selected_for_cb = Rc::clone(&selected);

        let palette = SearchPalette::<usize>::new()
            .items((0..3).map(|i| SearchItem::new(format!("item-{i}"), i)))
            .sync_selection(true)
            .on_select(Callback::new(move |event: SearchEvent<usize>| {
                selected_for_cb
                    .borrow_mut()
                    .push((event.match_index, event.item_index));
            }));

        let mut state = SearchState {
            query_source: QuerySource::Controlled(Arc::from("")),
            results: initial_results(&palette.props, ""),
            results_query: Arc::from(""),
            cache: super::SearchCache::default(),
            sources: super::ItemSources::default(),
            selected: 0,
            query_id: 0,
            pending_selection_reset: None,
            pending_preserved_selection: None,
            last_notified_selection: None,
            last_notified_highlight: None,
        };

        sync_current_selection(&palette.props, &mut state);
        sync_current_selection(&palette.props, &mut state);

        assert_eq!(&*selected.borrow(), &[(0, 0)]);
    }

    #[test]
    fn navigation_wrap_can_be_disabled() {
        let selected = Rc::new(RefCell::new(Vec::new()));
        let selected_for_cb = Rc::clone(&selected);

        let palette = SearchPalette::<usize>::new()
            .items((0..3).map(|i| SearchItem::new(format!("item-{i}"), i)))
            .initial_selected_item_index(Some(2))
            .navigation_wrap(false)
            .on_select(Callback::new(move |event: SearchEvent<usize>| {
                selected_for_cb
                    .borrow_mut()
                    .push((event.match_index, event.item_index));
            }));

        let mut state = SearchState {
            query_source: QuerySource::Controlled(Arc::from("")),
            results: initial_results(&palette.props, ""),
            results_query: Arc::from(""),
            cache: super::SearchCache::default(),
            sources: super::ItemSources::default(),
            selected: resolve_initial_result_index(
                palette.props.initial_selected_item_index,
                &initial_results(&palette.props, ""),
            ),
            query_id: 0,
            pending_selection_reset: None,
            pending_preserved_selection: None,
            last_notified_selection: None,
            last_notified_highlight: None,
        };

        navigate_down(&palette.props, &mut state);
        assert_eq!(state.selected, 2);
        assert!(selected.borrow().is_empty());

        navigate_up(&palette.props, &mut state);
        assert_eq!(state.selected, 1);
        assert_eq!(&*selected.borrow(), &[(1, 1)]);
    }

    #[test]
    fn internal_input_interceptor_prioritizes_palette_navigation() {
        let messages = Rc::new(RefCell::new(Vec::new()));
        let messages_for_dispatch = Rc::clone(&messages);
        let dispatcher = Dispatcher::new(move |_scope, msg| {
            messages_for_dispatch
                .borrow_mut()
                .push(*msg.downcast::<SearchPaletteMsg>().expect("search message"));
        });
        let link = Link::new(
            ScopeId(1),
            crate::core::component::RuntimeId::next(),
            dispatcher,
        );

        let user_seen = Rc::new(RefCell::new(false));
        let user_seen_for_handler = Rc::clone(&user_seen);
        let user_interceptor = KeyHandler::new(move |_key| {
            *user_seen_for_handler.borrow_mut() = true;
            true
        });

        let handler = search_input_key_interceptor(link, Some(user_interceptor), true, true);

        assert!(handler.handle(key(KeyCode::Down)));
        std::assert_matches!(
            messages.borrow().first(),
            Some(SearchPaletteMsg::NavigateDown)
        );
        assert!(!*user_seen.borrow());

        assert!(handler.handle(key(KeyCode::Char(' '))));
        assert_eq!(messages.borrow().len(), 1);
        assert!(*user_seen.borrow());
    }

    /// Navigation only outranks the caller's interceptor where the palette can act on it. An empty
    /// result list has nothing to move to or open, so consuming Enter there would swallow the key
    /// and leave the caller no way to give it a meaning.
    #[test]
    fn internal_input_interceptor_yields_navigation_keys_with_no_results() {
        let messages = Rc::new(RefCell::new(Vec::new()));
        let messages_for_dispatch = Rc::clone(&messages);
        let dispatcher = Dispatcher::new(move |_scope, msg| {
            messages_for_dispatch
                .borrow_mut()
                .push(*msg.downcast::<SearchPaletteMsg>().expect("search message"));
        });
        let link = Link::new(
            ScopeId(1),
            crate::core::component::RuntimeId::next(),
            dispatcher,
        );

        let seen = Rc::new(RefCell::new(Vec::new()));
        let seen_for_handler = Rc::clone(&seen);
        let user_interceptor = KeyHandler::new(move |key| {
            seen_for_handler.borrow_mut().push(key.code);
            key.code == KeyCode::Enter
        });

        let handler = search_input_key_interceptor(link, Some(user_interceptor), false, false);

        assert!(
            handler.handle(key(KeyCode::Enter)),
            "the caller claims Enter once the palette declines it"
        );
        assert!(
            messages.borrow().is_empty(),
            "no activation is sent for a row that does not exist"
        );

        // Declined by the caller too: unhandled, rather than silently eaten by the palette.
        assert!(!handler.handle(key(KeyCode::Down)));
        assert_eq!(&*seen.borrow(), &[KeyCode::Enter, KeyCode::Down]);
    }

    #[test]
    fn empty_results_consume_left_alt_row_navigation_after_callers_interceptor() {
        let dispatcher = Dispatcher::new(|_, _| panic!("empty palette must not navigate"));
        let link = Link::new(
            ScopeId(1),
            crate::core::component::RuntimeId::next(),
            dispatcher,
        );
        let seen = Rc::new(RefCell::new(Vec::new()));
        let seen_for_handler = Rc::clone(&seen);
        let handler = search_input_key_interceptor(
            link.clone(),
            Some(KeyHandler::new(move |key| {
                seen_for_handler.borrow_mut().push(key.code);
                false
            })),
            false,
            false,
        );
        let without_caller = search_input_key_interceptor(link, None, false, false);
        for ch in ['j', 'k'] {
            let event =
                KeyEvent::new(KeyCode::Char(ch), KeyMods::ALT).with_sides(crate::ModifierSides {
                    alt: crate::ModifierSide::Left,
                    ..crate::ModifierSides::UNKNOWN
                });
            assert!(handler.handle(event), "left Alt+{ch} must not insert text");
            assert!(without_caller.handle(event));
        }
        assert_eq!(&*seen.borrow(), &[KeyCode::Char('j'), KeyCode::Char('k')]);
        assert!(!handler.handle(key(KeyCode::Char('j'))));
    }

    struct SelectionSeedChangeRoot {
        selections: Rc<RefCell<Vec<usize>>>,
    }

    struct SelectionSeedChangeState {
        prepend: bool,
    }

    impl Component for SelectionSeedChangeRoot {
        type Message = ();
        type State = SelectionSeedChangeState;
        type Properties = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            SelectionSeedChangeState { prepend: false }
        }

        fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state.prepend = true;
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let prepend = ctx.state.prepend;
            let mut items: Vec<SearchItem<usize>> = Vec::new();
            if prepend {
                for i in 0..4 {
                    items.push(SearchItem::new(format!("new-{i}"), 200 + i));
                }
            }
            // Stable "current" row: item index 0 before the prepend, item index 4 after.
            items.push(SearchItem::new("target", 100));
            for i in 0..8 {
                items.push(SearchItem::new(format!("item-{i}"), i));
            }
            let target_index = if prepend { 4 } else { 0 };
            let selections = Rc::clone(&self.selections);
            SearchPalette::<usize>::new()
                .items(items)
                .sync_match_limit(100)
                .sync_selection(true)
                .initial_selected_item_index(Some(target_index))
                .height(Length::Px(6))
                .on_select(Callback::new(move |ev: SearchEvent<usize>| {
                    selections.borrow_mut().push(ev.item_index);
                }))
                .into()
        }
    }

    // Regression: when `initial_selected_item_index` moves in the same
    // render that also changes the items (e.g. a session list gaining rows from a
    // background fetch), the internal selection must follow the changed seed
    // instead of staying pinned to the old numeric row. Otherwise the palette
    // highlight and the caller's selection diverge into two highlighted rows.
    #[test]
    fn changed_selection_seed_is_honored_when_items_also_change() {
        let selections = Rc::new(RefCell::new(Vec::new()));
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let mut runtime = RuntimeCore::new_test(
            SelectionSeedChangeRoot {
                selections: Rc::clone(&selections),
            },
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );

        runtime.init();
        runtime.render_element(bounds, None, None, None);
        // Initial selection seed points at the target row (item index 0).
        assert_eq!(selections.borrow().last().copied(), Some(0));

        // Prepend four rows and move the seed to the target's new slot.
        let level = runtime
            .update_from_boxed(ScopeId(1), Box::new(()))
            .expect("root update should succeed");
        assert_eq!(level, UpdateLevel::Render);
        runtime.render_element(bounds, None, None, None);

        // The palette's internal selection must follow the changed seed (4),
        // not stay on the old numeric row (0) just because the items changed too.
        assert_eq!(selections.borrow().last().copied(), Some(4));
    }

    const RANK_SHIFT_SEED_INDEX: usize = 100;
    const RANK_SHIFT_NAVIGATED_INDEX: usize = 101;

    fn rank_shift_items(grown: bool) -> Vec<SearchItem<usize>> {
        let mut items = (0..RANK_SHIFT_SEED_INDEX)
            .map(|i| SearchItem::new(format!("noise-{i}"), i))
            .collect::<Vec<_>>();
        items.push(SearchItem::new("target alpha", RANK_SHIFT_SEED_INDEX));
        items.push(SearchItem::new("target bravo", RANK_SHIFT_NAVIGATED_INDEX));
        if grown {
            items.push(SearchItem::new("target", RANK_SHIFT_NAVIGATED_INDEX + 1));
        }
        items
    }

    struct RankShiftRoot {
        sync_match_limit: usize,
        preserve_item_order: bool,
        selections: Rc<RefCell<Vec<(usize, usize)>>>,
        activations: Rc<RefCell<Vec<(usize, usize)>>>,
    }

    impl Component for RankShiftRoot {
        type Message = ();
        type State = bool;
        type Properties = ();

        fn create_state(&self, _props: &Self::Properties) -> Self::State {
            false
        }

        fn update(&mut self, _msg: Self::Message, ctx: &mut Context<Self>) -> Update {
            ctx.state = true;
            Update::render()
        }

        fn view(&self, ctx: &Context<Self>) -> Element {
            let selections = Rc::clone(&self.selections);
            let activations = Rc::clone(&self.activations);
            SearchPalette::<usize>::new()
                .items(rank_shift_items(ctx.state))
                .query("target")
                .match_mode(SearchMatchMode::Hybrid)
                .sync_match_limit(self.sync_match_limit)
                .preserve_item_order(self.preserve_item_order)
                .sync_selection(true)
                .initial_selected_item_index(Some(RANK_SHIFT_SEED_INDEX))
                .height(Length::Px(6))
                .on_select(Callback::new(move |event: SearchEvent<usize>| {
                    selections
                        .borrow_mut()
                        .push((event.match_index, event.item_index));
                }))
                .on_activate(Callback::new(move |event: SearchEvent<usize>| {
                    activations
                        .borrow_mut()
                        .push((event.match_index, event.item_index));
                }))
                .into()
        }
    }

    fn rank_shift_runtime(
        sync_match_limit: usize,
        preserve_item_order: bool,
        selections: Rc<RefCell<Vec<(usize, usize)>>>,
        activations: Rc<RefCell<Vec<(usize, usize)>>>,
    ) -> (RuntimeCore<RankShiftRoot>, Rect) {
        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let mut runtime = RuntimeCore::new_test(
            RankShiftRoot {
                sync_match_limit,
                preserve_item_order,
                selections,
                activations,
            },
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        runtime.init();
        runtime.render_element(bounds, None, None, None);
        (runtime, bounds)
    }

    fn ranked_results(items: Vec<SearchItem<usize>>) -> Vec<super::super::matching::SearchResult> {
        let palette = SearchPalette::<usize>::new()
            .items(items)
            .match_mode(SearchMatchMode::Hybrid);
        match_items(
            &build_search_entries(&palette.props.items),
            "target",
            palette.props.match_mode,
            palette.props.case_matching,
            palette.props.normalization,
        )
    }

    #[test]
    fn unchanged_selection_seed_does_not_override_navigation_on_sync_rerank() {
        let selections = Rc::new(RefCell::new(Vec::new()));
        let activations = Rc::new(RefCell::new(Vec::new()));
        let (mut runtime, bounds) =
            rank_shift_runtime(200, false, Rc::clone(&selections), Rc::clone(&activations));

        assert_eq!(
            selections.borrow().last().copied(),
            Some((0, RANK_SHIFT_SEED_INDEX))
        );

        runtime
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
            .expect("palette navigation should succeed");
        assert_eq!(
            selections.borrow().last().copied(),
            Some((1, RANK_SHIFT_NAVIGATED_INDEX))
        );

        runtime
            .update_from_boxed(ScopeId(1), Box::new(()))
            .expect("root update should succeed");
        runtime.render_element(bounds, None, None, None);

        assert_eq!(
            selections.borrow().as_slice(),
            [(0, RANK_SHIFT_SEED_INDEX), (1, RANK_SHIFT_NAVIGATED_INDEX),],
            "reranking the selected source item must not emit a duplicate selection"
        );
        runtime
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
            .expect("palette activation should succeed");
        assert_eq!(
            activations.borrow().last().copied(),
            Some((2, RANK_SHIFT_NAVIGATED_INDEX))
        );
    }

    #[test]
    fn async_results_preserve_navigation_that_happened_after_request() {
        let selections = Rc::new(RefCell::new(Vec::new()));
        let activations = Rc::new(RefCell::new(Vec::new()));
        let (mut runtime, bounds) =
            rank_shift_runtime(100, false, Rc::clone(&selections), Rc::clone(&activations));

        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 1,
                    results: ranked_results(rank_shift_items(false)),
                }),
            )
            .expect("initial async results should succeed");
        assert_eq!(
            selections.borrow().last().copied(),
            Some((0, RANK_SHIFT_SEED_INDEX))
        );

        // Growing the >100-item source starts query 2 while the prior results
        // remain visible.
        runtime
            .update_from_boxed(ScopeId(1), Box::new(()))
            .expect("root update should succeed");
        runtime.render_element(bounds, None, None, None);

        // Navigate after query 2 was queued. Its completion must preserve this
        // source item rather than reasserting the unchanged initial seed.
        runtime
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
            .expect("palette navigation should succeed");
        assert_eq!(
            selections.borrow().last().copied(),
            Some((1, RANK_SHIFT_NAVIGATED_INDEX))
        );

        let results = ranked_results(rank_shift_items(true));
        assert_eq!(
            results
                .iter()
                .map(|result| result.item_index)
                .collect::<Vec<_>>(),
            [
                RANK_SHIFT_NAVIGATED_INDEX + 1,
                RANK_SHIFT_SEED_INDEX,
                RANK_SHIFT_NAVIGATED_INDEX,
            ]
        );
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 2,
                    results,
                }),
            )
            .expect("refreshed async results should succeed");

        assert_eq!(
            selections.borrow().as_slice(),
            [(0, RANK_SHIFT_SEED_INDEX), (1, RANK_SHIFT_NAVIGATED_INDEX),],
            "async reranking must not duplicate or roll back the navigated selection"
        );
        runtime
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
            .expect("palette activation should succeed");
        assert_eq!(
            activations.borrow().last().copied(),
            Some((2, RANK_SHIFT_NAVIGATED_INDEX))
        );
    }

    #[test]
    fn preserve_item_order_keeps_sync_and_async_rows_aligned_with_selection() {
        let labels = |runtime: &RuntimeCore<RankShiftRoot>| {
            runtime
                .tree
                .iter()
                .find_map(|node| match &node.kind {
                    NodeKind::List(list) => Some(
                        list.items
                            .iter()
                            .map(|item| {
                                item.spans
                                    .iter()
                                    .map(|span| span.content.as_ref())
                                    .collect::<String>()
                            })
                            .collect::<Vec<_>>(),
                    ),
                    _ => None,
                })
                .expect("search palette list")
        };

        let sync_selections = Rc::new(RefCell::new(Vec::new()));
        let sync_activations = Rc::new(RefCell::new(Vec::new()));
        let (mut sync, _sync_bounds) = rank_shift_runtime(
            200,
            true,
            Rc::clone(&sync_selections),
            Rc::clone(&sync_activations),
        );
        assert_eq!(
            labels(&sync),
            vec!["target alpha", "target bravo"],
            "synchronous rows must retain source order"
        );
        sync.update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
            .expect("sync navigation");
        assert_eq!(sync_selections.borrow().last().copied(), Some((1, 101)));
        sync.update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
            .expect("sync activation");
        assert_eq!(sync_activations.borrow().last().copied(), Some((1, 101)));

        let async_selections = Rc::new(RefCell::new(Vec::new()));
        let async_activations = Rc::new(RefCell::new(Vec::new()));
        let (mut asynchronous, bounds) = rank_shift_runtime(
            100,
            true,
            Rc::clone(&async_selections),
            Rc::clone(&async_activations),
        );
        asynchronous
            .update_from_boxed(ScopeId(1), Box::new(()))
            .expect("grow async source");
        asynchronous.render_element(bounds, None, None, None);
        let results = ranked_results(rank_shift_items(true));
        asynchronous
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 2,
                    results,
                }),
            )
            .expect("async results");
        asynchronous.render_element(bounds, None, None, None);
        assert_eq!(
            labels(&asynchronous),
            vec!["target alpha", "target bravo", "target"],
            "asynchronous rows must retain source order"
        );
        asynchronous
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
            .expect("async navigation");
        assert_eq!(async_selections.borrow().last().copied(), Some((1, 101)));
        asynchronous
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::ActivateSelected))
            .expect("async activation");
        assert_eq!(async_activations.borrow().last().copied(), Some((1, 101)));
    }

    #[test]
    fn on_highlight_async_avoids_transient_none_and_reports_settled_results() {
        #[derive(Clone)]
        struct AsyncHighlightState {
            items: Vec<SearchItem<usize>>,
            query: Arc<str>,
            auto_select: bool,
            initial_selected: Option<usize>,
        }

        struct AsyncHighlightRoot {
            initial: AsyncHighlightState,
            highlights: Rc<RefCell<Vec<Option<Arc<str>>>>>,
        }

        impl Component for AsyncHighlightRoot {
            type Message = AsyncHighlightState;
            type State = AsyncHighlightState;
            type Properties = ();

            fn create_state(&self, _: &()) -> Self::State {
                self.initial.clone()
            }

            fn update(&mut self, next: Self::Message, ctx: &mut Context<Self>) -> Update {
                ctx.state = next;
                Update::render()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let highlights = Rc::clone(&self.highlights);
                SearchPalette::<usize>::new()
                    .items(ctx.state.items.clone())
                    .item_key(|item| item.label.clone())
                    .query(ctx.state.query.clone())
                    .match_mode(SearchMatchMode::Hybrid)
                    .sync_match_limit(2)
                    .auto_select(ctx.state.auto_select)
                    .initial_selected_item_index(ctx.state.initial_selected)
                    .height(Length::Px(6))
                    .on_highlight(Callback::new(move |event: Option<SearchEvent<usize>>| {
                        highlights.borrow_mut().push(event.map(|ev| ev.item.label));
                    }))
                    .into()
            }
        }

        let bounds = Rect {
            x: 0,
            y: 0,
            w: 40,
            h: 10,
        };
        let make_items = |labels: &[&str]| -> Vec<SearchItem<usize>> {
            labels
                .iter()
                .enumerate()
                .map(|(i, label)| SearchItem::new(*label, i))
                .collect()
        };
        let results_for = |items: &[SearchItem<usize>], query: &str| {
            match_items(
                &build_search_entries(items),
                query,
                SearchMatchMode::Hybrid,
                crate::utils::matcher::CaseMatching::Smart,
                crate::utils::matcher::Normalization::Smart,
            )
        };

        // 1. Mount with non-empty async query and auto_select(true), then restore a saved
        //    initial_selected_item_index before the first results arrive: no transient None,
        //    and ResultsReady resolves the restored non-first seed ("target bravo").
        let highlights = Rc::new(RefCell::new(Vec::new()));
        let mut state = AsyncHighlightState {
            items: make_items(&["noise", "target alpha", "target bravo", "other"]),
            query: Arc::from("target"),
            auto_select: true,
            initial_selected: None,
        };
        let mut runtime = RuntimeCore::new_test(
            AsyncHighlightRoot {
                initial: state.clone(),
                highlights: Rc::clone(&highlights),
            },
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        runtime.init();
        runtime.render_element(bounds, None, None, None);
        assert!(
            highlights.borrow().is_empty(),
            "pending initial async search must not emit transient None"
        );

        state.initial_selected = Some(2);
        runtime
            .update_from_boxed(ScopeId(1), Box::new(state.clone()))
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        assert!(
            highlights.borrow().is_empty(),
            "updating initial_selected_item_index while initial async search is pending must not emit transient None"
        );

        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 1,
                    results: results_for(&state.items, "target"),
                }),
            )
            .unwrap();
        assert_eq!(*highlights.borrow(), [Some(Arc::from("target bravo"))]);

        // Clear the seed and navigate back to the non-first row ("target bravo") so ResetToInitial
        // query changes move the painted highlight back to row 0 ("target alpha") while pending.
        state.initial_selected = None;
        runtime
            .update_from_boxed(ScopeId(1), Box::new(state.clone()))
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        runtime
            .update_from_boxed(ScopeId(2), Box::new(SearchPaletteMsg::NavigateDown))
            .unwrap();
        assert_eq!(
            *highlights.borrow(),
            [
                Some(Arc::from("target bravo")),
                Some(Arc::from("target alpha")),
                Some(Arc::from("target bravo")),
            ]
        );

        // 2. While "target bravo" (row 1) is highlighted, typing "bravo" resets painted selection
        //    to row 0 ("target alpha") while matching, then selects "target bravo" when ResultsReady
        //    arrives. Both changes must be reported so on_highlight always matches the painted row.
        state.query = Arc::from("bravo");
        runtime
            .update_from_boxed(ScopeId(1), Box::new(state.clone()))
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        assert_eq!(
            highlights.borrow().last().cloned(),
            Some(Some(Arc::from("target alpha"))),
            "pending async ResetToInitial must report the painted highlighted row"
        );
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 2,
                    results: results_for(&state.items, "bravo"),
                }),
            )
            .unwrap();
        assert_eq!(
            highlights.borrow().last().cloned(),
            Some(Some(Arc::from("target bravo")))
        );

        // 3. Query change to non-matching query keeps old results visible without transient None
        //    while pending, then emits None when ResultsReady arrives.
        let count_before_zzz = highlights.borrow().len();
        state.query = Arc::from("zzz");
        runtime
            .update_from_boxed(ScopeId(1), Box::new(state.clone()))
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        assert_eq!(
            highlights.borrow().len(),
            count_before_zzz,
            "pending async query must not emit transient None while old results stay visible"
        );
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 3,
                    results: Vec::new(),
                }),
            )
            .unwrap();
        assert_eq!(highlights.borrow().last().cloned(), Some(None));

        // 4. Query returns to "target", then items grow and rerank "target alpha" below "target":
        //    preserved selection on "target alpha" must not re-fire.
        state.query = Arc::from("target");
        runtime
            .update_from_boxed(ScopeId(1), Box::new(state.clone()))
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 4,
                    results: results_for(&state.items, "target"),
                }),
            )
            .unwrap();
        assert_eq!(
            highlights.borrow().last().cloned(),
            Some(Some(Arc::from("target alpha")))
        );
        let count_before_rerank = highlights.borrow().len();

        state.items = make_items(&["noise", "target alpha", "target bravo", "target"]);
        runtime
            .update_from_boxed(ScopeId(1), Box::new(state.clone()))
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 5,
                    results: results_for(&state.items, "target"),
                }),
            )
            .unwrap();
        assert_eq!(
            highlights.borrow().len(),
            count_before_rerank,
            "async reranking of the same highlighted item must not re-fire"
        );

        // 5. Replacing with disjoint items empties remapped results temporarily while async search
        //    is pending: must not emit transient None, then emits the new match directly.
        state.items = make_items(&["x1", "x2", "target fresh", "x3"]);
        runtime
            .update_from_boxed(ScopeId(1), Box::new(state.clone()))
            .unwrap();
        runtime.render_element(bounds, None, None, None);
        assert_eq!(
            highlights.borrow().len(),
            count_before_rerank,
            "pending async item replacement must not emit transient None"
        );
        // Stale query_id is ignored.
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 5,
                    results: Vec::new(),
                }),
            )
            .unwrap();
        assert_eq!(highlights.borrow().len(), count_before_rerank);
        runtime
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 6,
                    results: results_for(&state.items, "target"),
                }),
            )
            .unwrap();
        assert_eq!(
            highlights.borrow().last().cloned(),
            Some(Some(Arc::from("target fresh")))
        );

        // 6. Mount with non-empty async query that yields zero matches reports a single None.
        let empty_async_highlights = Rc::new(RefCell::new(Vec::new()));
        let mut empty_async = RuntimeCore::new_test(
            AsyncHighlightRoot {
                initial: AsyncHighlightState {
                    items: make_items(&["alpha", "beta", "gamma"]),
                    query: Arc::from("zzz"),
                    auto_select: true,
                    initial_selected: None,
                },
                highlights: Rc::clone(&empty_async_highlights),
            },
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        empty_async.init();
        empty_async.render_element(bounds, None, None, None);
        assert!(empty_async_highlights.borrow().is_empty());
        empty_async
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 1,
                    results: Vec::new(),
                }),
            )
            .unwrap();
        assert_eq!(*empty_async_highlights.borrow(), [None]);

        // 7. Mount async with auto_select(false) reports initial None immediately and does not
        //    duplicate when ResultsReady arrives.
        let auto_off_highlights = Rc::new(RefCell::new(Vec::new()));
        let auto_off_items = make_items(&["alpha", "beta", "gamma"]);
        let mut auto_off = RuntimeCore::new_test(
            AsyncHighlightRoot {
                initial: AsyncHighlightState {
                    items: auto_off_items.clone(),
                    query: Arc::from("a"),
                    auto_select: false,
                    initial_selected: None,
                },
                highlights: Rc::clone(&auto_off_highlights),
            },
            (),
            Rect::default(),
            Theme::default(),
            crate::app::context::SurfaceMode::Fullscreen,
            Rc::new(Cell::new(true)),
        );
        auto_off.init();
        auto_off.render_element(bounds, None, None, None);
        assert_eq!(*auto_off_highlights.borrow(), [None]);
        auto_off
            .update_from_boxed(
                ScopeId(2),
                Box::new(SearchPaletteMsg::ResultsReady {
                    query_id: 1,
                    results: results_for(&auto_off_items, "a"),
                }),
            )
            .unwrap();
        assert_eq!(*auto_off_highlights.borrow(), [None]);
    }
}
