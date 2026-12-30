pub(crate) mod component;
mod identity;
mod matching;
mod render;

use std::rc::Rc;
use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::element::{Element, Key};
use crate::style::{
    BorderStyle, CaretShape, Color, Length, Padding, ScrollbarConfig, Style, StyleSlot,
};
use crate::utils::gradient::{ColorGradient, GradientRange};
use crate::utils::matcher::{CaseMatching, Normalization};
use crate::widgets::{
    ListConfig, ListItem, ListItemGutter, ListItemStatus, ListSymbolPosition, Spinner,
};

pub(crate) const DEFAULT_SYNC_MATCH_LIMIT: usize = 100;

/// Structured description for a [`SearchItem`].
///
/// Supports a left segment (searchable, placed according to [`DescriptionPlacement`])
/// and a right segment (always right-aligned; searchable unless
/// [`ItemDescription::right_searchable`] turns it off). Both are styled with
/// `description_style`.
///
/// Plain strings convert to a left-only description via [`From`].
///
/// # Examples
///
/// ```
/// # use tui_lipan::{ItemDescription, Spinner};
/// // Left only (equivalent to a plain string):
/// let d = ItemDescription::new().left("Code editor");
///
/// // Right badge only:
/// let d = ItemDescription::new().right("Pro");
///
/// // Both:
/// let d = ItemDescription::new().left("Code editor").right("Free");
///
/// // A category footer that annotates the row but should not match queries:
/// let d = ItemDescription::new().right("Settings · Diffs").right_searchable(false);
///
/// // Animated, for a row whose work is still running:
/// let d = ItemDescription::new().left("indexing").spinner(Spinner::new());
/// ```
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ItemDescription {
    /// Left-aligned description text (searchable, respects [`DescriptionPlacement`]).
    pub left: Option<Arc<str>>,
    /// Right-aligned text, always shown on the right.
    pub right: Option<Arc<str>>,
    /// Whether queries match [`right`](Self::right) (default `true`).
    pub right_searchable: bool,
    /// Animated spinner rendered next to the description (see
    /// [`ItemDescription::spinner`]). Boxed to keep `SearchItem` small: a palette
    /// holds one per row, and almost none of them carry a spinner.
    pub spinner: Option<Box<Spinner>>,
    /// Which side of the description text the spinner sits on.
    pub spinner_position: ListSymbolPosition,
}

impl Default for ItemDescription {
    fn default() -> Self {
        Self {
            left: None,
            right: None,
            right_searchable: true,
            spinner: None,
            spinner_position: ListSymbolPosition::default(),
        }
    }
}

impl ItemDescription {
    /// Create an empty description.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set the left (main) description text.
    pub fn left(mut self, text: impl Into<Arc<str>>) -> Self {
        self.left = Some(text.into());
        self
    }

    /// Set the right-aligned text (e.g. `"Free"`, `"Pro"`).
    pub fn right(mut self, text: impl Into<Arc<str>>) -> Self {
        self.right = Some(text.into());
        self
    }

    /// Whether queries match the right-aligned text (default `true`).
    ///
    /// Turn this off when the right side only annotates the row, such as a
    /// category or shortcut footer, so typing that annotation does not list
    /// every row that carries it.
    pub fn right_searchable(mut self, searchable: bool) -> Self {
        self.right_searchable = searchable;
        self
    }

    /// Render an animated spinner next to the description.
    ///
    /// The spinner gets its own reserved cells, so it never shifts the fuzzy-match
    /// highlights inside the description text and never re-truncates it as it animates.
    /// Leaving [`Spinner::frame`] unset lets the runtime animate it.
    ///
    /// Where it lands depends on [`SearchPalette::description_placement`]:
    ///
    /// - [`DescriptionPlacement::Above`] / [`DescriptionPlacement::Below`]: directly
    ///   beside the description text on its own line.
    /// - [`DescriptionPlacement::Right`]: beside the right-aligned description column.
    /// - [`DescriptionPlacement::Inline`]: at the start or end of the whole row, since
    ///   label and description share one line there.
    pub fn spinner(mut self, spinner: Spinner) -> Self {
        self.spinner = Some(Box::new(spinner));
        self
    }

    /// Put the spinner after the description text instead of before it.
    pub fn spinner_position(mut self, position: ListSymbolPosition) -> Self {
        self.spinner_position = position;
        self
    }
}

impl From<&str> for ItemDescription {
    fn from(s: &str) -> Self {
        Self::new().left(s)
    }
}

impl From<String> for ItemDescription {
    fn from(s: String) -> Self {
        Self::new().left(s)
    }
}

impl From<Arc<str>> for ItemDescription {
    fn from(s: Arc<str>) -> Self {
        Self::new().left(s)
    }
}

/// A searchable item.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchItem<T> {
    /// Item label (text to search).
    pub label: Arc<str>,
    /// Optional structured description.
    pub description: Option<ItemDescription>,
    /// Hidden alternative names. If the label misses, the best matching
    /// alias supplies the primary score. Label hits outrank alias-only hits.
    pub aliases: Vec<Arc<str>>,
    /// Whether the row should render in the list active state.
    pub active: bool,
    /// Sort weight applied after matching. Higher values lead; ties keep the
    /// order matching produced (score order, or source order under
    /// [`SearchPalette::preserve_item_order`]). Defaults to `0`.
    pub priority: i32,
    /// Per-item label style, patched over the palette label style.
    /// Boxed so unstyled items do not carry two full styles.
    pub label_style: Option<Box<Style>>,
    /// Per-item right-hand text style, patched over the description style.
    pub right_style: Option<Box<Style>>,
    /// Per-item right-hand text style on the focused row, used instead of
    /// [`right_style`](Self::right_style) there.
    pub focused_right_style: Option<Box<Style>>,
    /// Muted and inspectable, but cannot be activated by keyboard or mouse.
    pub disabled: bool,
    /// User data.
    pub value: T,
}

type SearchItemKey<T> = fn(&SearchItem<T>) -> Arc<str>;

impl<T> SearchItem<T> {
    /// Create a new search item.
    pub fn new(label: impl Into<Arc<str>>, value: T) -> Self {
        Self {
            label: label.into(),
            description: None,
            aliases: Vec::new(),
            active: false,
            priority: 0,
            label_style: None,
            right_style: None,
            focused_right_style: None,
            disabled: false,
            value,
        }
    }

    /// Style the label while retaining layout, truncation, and match highlights.
    pub fn label_style(mut self, style: Style) -> Self {
        self.label_style = Some(Box::new(style));
        self
    }

    /// Style right-hand text while retaining layout and match highlights.
    pub fn right_style(mut self, style: Style) -> Self {
        self.right_style = Some(Box::new(style));
        self
    }

    /// Style right-hand text on the focused row instead of
    /// [`right_style`](Self::right_style), for example to give a colored status
    /// footer the same secondary color as the rest of the highlighted row.
    pub fn focused_right_style(mut self, style: Style) -> Self {
        self.focused_right_style = Some(Box::new(style));
        self
    }

    /// Mute this item and prevent activation. It remains selectable for inspection.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Set description. Accepts a plain string or an [`ItemDescription`].
    pub fn description(mut self, description: impl Into<ItemDescription>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// Replace the aliases list.
    pub fn aliases<I, S>(mut self, aliases: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<Arc<str>>,
    {
        self.aliases = aliases.into_iter().map(Into::into).collect();
        self
    }

    /// Append a single alias.
    pub fn alias(mut self, alias: impl Into<Arc<str>>) -> Self {
        self.aliases.push(alias.into());
        self
    }

    /// Mark this item as active.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Set the sort weight applied after matching.
    ///
    /// Higher values lead. Items sharing a priority keep the order matching
    /// produced, so a pinned subset (favorites, recents) can float to the top
    /// of otherwise score-ordered results without disturbing the rest.
    pub fn priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
}

/// Returns indices into `items` in [`SearchPalette`] fuzzy-match order (best match first).
///
/// The query is trimmed; an empty query yields `0..items.len()` in definition order.
/// Matching uses the same settings as the widget (smart case matching and normalization).
pub fn rank_search_palette_indices<T: Clone + PartialEq>(
    items: &[SearchItem<T>],
    query: &str,
) -> Vec<usize> {
    let query = query.trim();
    if query.is_empty() {
        return (0..items.len()).collect();
    }
    matching::fuzzy_scores(items, query)
        .into_iter()
        .map(|(index, _)| index)
        .collect()
}

/// Returns indices into `items` in [`SearchPalette`] fuzzy-match order after score adjustment.
///
/// The query is trimmed; an empty query yields `0..items.len()` in definition order and does not
/// call `score_fn`. For non-empty queries, matching uses the same settings as the widget
/// (smart case matching and normalization), then calls `score_fn` with the source item index, item,
/// and raw fuzzy score. Results are ordered by descending adjusted score, with the source item index
/// as the tie-breaker. `NaN` adjusted scores rank after finite scores, with the source item index
/// as the tie-breaker between `NaN` results.
///
/// Uses [`SearchMatchMode::Fuzzy`]; call [`rank_search_palette_indices_with_mode`] to pick a
/// different strategy such as [`SearchMatchMode::Hybrid`].
pub fn rank_search_palette_indices_with_score<T: Clone + PartialEq, F>(
    items: &[SearchItem<T>],
    query: &str,
    score_fn: F,
) -> Vec<usize>
where
    F: FnMut(usize, &SearchItem<T>, u32) -> f64,
{
    rank_search_palette_indices_with_mode(items, query, SearchMatchMode::Fuzzy, score_fn)
}

/// Returns indices into `items` in [`SearchPalette`] match order for a given
/// [`SearchMatchMode`], after score adjustment.
///
/// Identical to [`rank_search_palette_indices_with_score`] but lets the caller pick the matching
/// strategy (for example [`SearchMatchMode::Hybrid`] to rank exact/prefix/substring matches above
/// fuzzy ones and reject weak scattered fuzzy hits). The query is trimmed; an empty query yields
/// `0..items.len()` in definition order and does not call `score_fn`. The `score` passed to
/// `score_fn` is the mode's raw match score (the fuzzy score under `Fuzzy`, the composite
/// tiered score under `Hybrid`), so multiplicative adjustments such as frecency boosts compose the
/// same way in either mode. Results are ordered by descending adjusted score, with the source item
/// index as the tie-breaker; `NaN` adjusted scores rank after finite scores.
/// [`SearchMatchMode::External`] always returns source order and never calls `score_fn`.
pub fn rank_search_palette_indices_with_mode<T: Clone + PartialEq, F>(
    items: &[SearchItem<T>],
    query: &str,
    match_mode: SearchMatchMode,
    mut score_fn: F,
) -> Vec<usize>
where
    F: FnMut(usize, &SearchItem<T>, u32) -> f64,
{
    let query = query.trim();
    if query.is_empty() || match_mode == SearchMatchMode::External {
        return (0..items.len()).collect();
    }
    // Keep invoking stateful callbacks in raw ranking order.
    let scores = if match_mode == SearchMatchMode::Fuzzy {
        matching::fuzzy_scores(items, query)
    } else {
        matching::match_items(
            items,
            query,
            match_mode,
            CaseMatching::Smart,
            Normalization::Smart,
        )
        .into_iter()
        .map(|r| (r.item_index, r.score))
        .collect()
    };
    let mut results: Vec<_> = scores
        .into_iter()
        .map(|(i, score)| (i, score_fn(i, &items[i], score)))
        .collect();

    results.sort_by(|(a_index, a_score), (b_index, b_score)| {
        match (a_score.is_nan(), b_score.is_nan()) {
            (true, true) => a_index.cmp(b_index),
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            (false, false) => b_score
                .partial_cmp(a_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a_index.cmp(b_index)),
        }
    });

    results
        .into_iter()
        .map(|(item_index, _)| item_index)
        .collect()
}

/// A search event emitted when an item is highlighted, selected, or activated.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct SearchEvent<T> {
    /// Index in the matched list.
    pub match_index: usize,
    /// Index in the source item list.
    pub item_index: usize,
    /// The matched item.
    pub item: SearchItem<T>,
}

/// Match metadata passed to the custom renderer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchHighlight {
    /// Matching character indices in the label.
    pub label_hits: Vec<u32>,
    /// Matching character indices in [`ItemDescription::left`].
    pub description_hits: Vec<u32>,
    /// Matching character indices in [`ItemDescription::right`].
    pub description_right_hits: Vec<u32>,
    /// Score reported by the matcher.
    pub score: u32,
}

/// Custom item renderer. Return [`Some`] to replace the default render, [`None`] to fall through.
type SearchRenderer<T> = Arc<dyn Fn(&SearchItem<T>, &SearchHighlight) -> Option<ListItem>>;

/// Custom item gutter renderer. Return [`Some`] to attach a left gutter to the row.
type SearchGutterRenderer<T> =
    Arc<dyn Fn(&SearchItem<T>, &SearchHighlight) -> Option<ListItemGutter>>;

/// Custom item status renderer. Return [`Some`] to attach content in the list symbol column.
type SearchStatusRenderer<T> =
    Arc<dyn Fn(&SearchItem<T>, &SearchHighlight) -> Option<ListItemStatus>>;

/// Placement for item descriptions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DescriptionPlacement {
    /// Render as `label - description` on the primary line.
    #[default]
    Inline,
    /// Render in the right-aligned slot on the primary line.
    Right,
    /// Render as a line above the label.
    Above,
    /// Render as a line below the label.
    Below,
}

/// Overflow policy for description text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DescriptionOverflow {
    /// Keep descriptions on one visual line and truncate with ellipsis.
    #[default]
    Truncate,
    /// Wrap descriptions onto additional lines for above/below placement.
    /// Wrapping prefers word boundaries.
    Wrap,
}

/// Matching strategy used to rank [`SearchPalette`] results.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SearchMatchMode {
    /// Plain fuzzy matching (default). Label matches outrank
    /// synonym-only alias hits; description text adds to the score.
    #[default]
    Fuzzy,
    /// Evaluate exact, prefix, word-prefix, substring, and fuzzy matching
    /// together per field (label, aliases, description, right-hint) and rank
    /// by match quality in that priority order, so a real substring or
    /// prefix match always outranks a fuzzy one, and weak scattered fuzzy
    /// matches are rejected instead of polluting results.
    /// Contiguous queries may omit separators within a field, so
    /// `switchmodel` matches `Switch model`. Unless such a query covers the
    /// whole field, it ranks with substring matches, so `tabs` lists
    /// `Sidebar tabs` above `Tab strip`.
    ///
    /// Each whitespace-separated query term may match a different field, but
    /// characters within one term never combine across the label, an alias,
    /// the description, and the right-hand hint. Labels carry the highest
    /// weight and a match bonus so any label hit outranks a synonym-only
    /// alias hit; descriptions have a lower weight, and the right-hand hint
    /// only matches via exact or substring comparison (no fuzzy/prefix
    /// matching), which suits keybinding-style hints.
    Hybrid,
    /// Display every supplied item in source order without matching, scoring,
    /// priority sorting, or a synchronous match cap. The caller owns filtering.
    External,
}

/// An entry in the search palette item list.
///
/// Use [`SearchEntry::item`] for searchable rows, [`SearchEntry::header`] for
/// section labels, and [`SearchEntry::spacer`] for blank separator rows.
/// Headers and spacers are excluded from fuzzy matching but are shown in the
/// list when results are displayed.
#[derive(Clone, Debug, PartialEq)]
pub enum SearchEntry<T> {
    /// A searchable, selectable item.
    Item(SearchItem<T>),
    /// A non-selectable section header.
    Header(Arc<str>),
    /// A non-selectable blank spacer row.
    Spacer,
}

impl<T> SearchEntry<T> {
    /// Create a searchable item entry.
    pub fn item(label: impl Into<Arc<str>>, value: T) -> Self {
        Self::Item(SearchItem::new(label, value))
    }

    /// Create a section header entry.
    pub fn header(label: impl Into<Arc<str>>) -> Self {
        Self::Header(label.into())
    }

    /// Create a blank spacer entry.
    pub fn spacer() -> Self {
        Self::Spacer
    }

    /// Set description on an item entry. Accepts a plain string or [`ItemDescription`].
    /// No-op if called on a header or spacer.
    pub fn description(self, description: impl Into<ItemDescription>) -> Self {
        match self {
            Self::Item(item) => Self::Item(item.description(description)),
            other => other,
        }
    }

    /// Mute an item entry and block activation. No-op for headers and spacers.
    pub fn disabled(self, disabled: bool) -> Self {
        match self {
            Self::Item(item) => Self::Item(item.disabled(disabled)),
            other => other,
        }
    }

    /// Mark an item entry as active. No-op for header and spacer entries.
    pub fn active(self, active: bool) -> Self {
        match self {
            Self::Item(item) => Self::Item(item.active(active)),
            other => other,
        }
    }

    /// Set the sort weight on an item entry. No-op for header and spacer entries.
    pub fn priority(self, priority: i32) -> Self {
        match self {
            Self::Item(item) => Self::Item(item.priority(priority)),
            other => other,
        }
    }
}

#[derive(Clone)]
#[allow(missing_docs)]
pub(crate) struct SearchPaletteProps<T> {
    items: Arc<[SearchItem<T>]>,
    entries: Arc<[SearchEntry<T>]>,
    sync_match_limit: usize,
    sync_selection: bool,
    initial_query: Arc<str>,
    reset_key: Option<Arc<str>>,
    /// Index into [`SearchPaletteProps::items`]. Seeds keyboard selection and
    /// reseeds it when the prop changes; otherwise navigation remains
    /// authoritative across result refreshes.
    initial_selected_item_index: Option<usize>,
    item_key: Option<SearchItemKey<T>>,
    /// Controlled mode: when `Some`, the query is driven by the caller, not by
    /// an internal `TextInput`. The `Input` widget is not rendered.
    query: Option<Arc<str>>,
    placeholder: Arc<str>,
    results_header: Option<Rc<Element>>,
    input_accessory: Option<Rc<Element>>,
    auto_select: bool,
    activate_on_click: bool,
    // Layout
    width: Length,
    height: Length,
    max_width: Option<Length>,
    max_height: Option<Length>,
    // Input forwarding props
    input_prefix: Option<Arc<str>>,
    input_suffix: Option<Arc<str>>,
    input_border: bool,
    input_divider: bool,
    input_divider_style: Style,
    input_divider_join_frame: bool,
    input_caret_shape: Option<CaretShape>,
    input_caret_blinking: Option<bool>,
    input_caret_color: Option<Color>,
    input_border_style: BorderStyle,
    input_padding: Padding,
    input_style: Style,
    input_hover_style: StyleSlot,
    input_focus_style: StyleSlot,
    input_focus_content_style: Style,
    input_placeholder_style: Style,
    input_focus_placeholder_style: Style,
    input_prefix_style: Style,
    input_focus_prefix_style: Style,
    input_suffix_style: Style,
    input_focus_suffix_style: Style,
    // List forwarding props
    list_config: ListConfig,
    list_symbol_column: Option<bool>,
    list_hover_style: StyleSlot,
    list_active_style: StyleSlot,
    list_active_symbol: Option<Arc<str>>,
    list_active_symbol_style: Option<Style>,
    list_unselected_symbol: Option<Arc<str>>,
    list_focusable: bool,
    input_key: Option<Key>,
    tab_stop: bool,
    on_focus: Option<Callback<()>>,
    on_blur: Option<Callback<()>>,
    empty_text: Option<Arc<str>>,
    // Item rendering props
    item_style: Style,
    active_item_style: Option<Style>,
    header_style: Style,
    description_style: Style,
    active_description_style: Option<Style>,
    focus_description_style: Option<Style>,
    description_placement: DescriptionPlacement,
    description_separator: Option<Arc<str>>,
    description_selection: bool,
    description_overflow: DescriptionOverflow,
    /// Prefer truncating the primary description before the primary label.
    primary_truncate_description_first: bool,
    /// Blank columns kept between a primary label and its right-aligned description.
    primary_description_gap: u16,
    /// The share of a primary row a label keeps when its description wins the row.
    primary_min_label_width: Option<Length>,
    match_style: Style,
    show_scores: bool,
    score_gradient: Option<ColorGradient>,
    score_range: Option<GradientRange>,
    /// When `true`, entries (headers/spacers) remain visible during active
    /// search instead of being hidden. Matched items stay grouped under their
    /// original headers; empty groups are suppressed.  Navigation follows
    /// visual (definition) order rather than score order so that arrow keys
    /// move sequentially through the visible rows.
    preserve_groups: bool,
    /// When `true`, keep matched items in source order instead of sorting them by match score.
    /// Useful when the caller has already established a meaningful result order.
    preserve_item_order: bool,
    /// When `true`, Up/Down wrap at the first and last result. Forwarded to the inner
    /// [`List`](crate::widgets::List).
    navigation_wrap: bool,
    // Matching config
    match_mode: SearchMatchMode,
    typo_tolerance: bool,
    case_matching: CaseMatching,
    normalization: Normalization,
    // Input key interceptor
    input_key_interceptor: Option<KeyHandler>,
    // Callbacks
    on_query_change: Option<Callback<Arc<str>>>,
    on_highlight: Option<Callback<Option<SearchEvent<T>>>>,
    on_select: Option<Callback<SearchEvent<T>>>,
    on_activate: Option<Callback<SearchEvent<T>>>,
    on_context_menu: Option<Callback<(SearchEvent<T>, crate::MouseEvent)>>,
    render_item: Option<SearchRenderer<T>>,
    item_status: Option<SearchStatusRenderer<T>>,
    item_gutter: Option<SearchGutterRenderer<T>>,
}

impl<T: PartialEq> PartialEq for SearchPaletteProps<T> {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items
            && self.entries == other.entries
            && self.sync_match_limit == other.sync_match_limit
            && self.sync_selection == other.sync_selection
            && self.initial_query == other.initial_query
            && self.reset_key == other.reset_key
            && self.initial_selected_item_index == other.initial_selected_item_index
            && match (self.item_key, other.item_key) {
                (Some(left), Some(right)) => std::ptr::fn_addr_eq(left, right),
                (None, None) => true,
                _ => false,
            }
            && self.query == other.query
            && self.placeholder == other.placeholder
            && match (&self.results_header, &other.results_header) {
                (None, None) => true,
                (Some(left), Some(right)) => Rc::ptr_eq(left, right),
                _ => false,
            }
            && match (&self.input_accessory, &other.input_accessory) {
                (None, None) => true,
                (Some(left), Some(right)) => Rc::ptr_eq(left, right),
                _ => false,
            }
            && self.auto_select == other.auto_select
            && self.activate_on_click == other.activate_on_click
            && self.width == other.width
            && self.height == other.height
            && self.max_width == other.max_width
            && self.max_height == other.max_height
            && self.input_prefix == other.input_prefix
            && self.input_suffix == other.input_suffix
            && self.input_border == other.input_border
            && self.input_divider == other.input_divider
            && self.input_divider_style == other.input_divider_style
            && self.input_divider_join_frame == other.input_divider_join_frame
            && self.input_caret_shape == other.input_caret_shape
            && self.input_caret_blinking == other.input_caret_blinking
            && self.input_caret_color == other.input_caret_color
            && self.input_border_style == other.input_border_style
            && self.input_padding == other.input_padding
            && self.input_style == other.input_style
            && self.input_hover_style == other.input_hover_style
            && self.input_focus_style == other.input_focus_style
            && self.input_placeholder_style == other.input_placeholder_style
            && self.input_focus_placeholder_style == other.input_focus_placeholder_style
            && self.input_prefix_style == other.input_prefix_style
            && self.input_focus_prefix_style == other.input_focus_prefix_style
            && self.input_suffix_style == other.input_suffix_style
            && self.input_focus_suffix_style == other.input_focus_suffix_style
            && self.list_config == other.list_config
            && self.list_symbol_column == other.list_symbol_column
            && self.list_hover_style == other.list_hover_style
            && self.list_active_style == other.list_active_style
            && self.list_active_symbol == other.list_active_symbol
            && self.list_active_symbol_style == other.list_active_symbol_style
            && self.list_unselected_symbol == other.list_unselected_symbol
            && self.list_focusable == other.list_focusable
            && self.input_key == other.input_key
            && self.tab_stop == other.tab_stop
            && self.on_focus == other.on_focus
            && self.on_blur == other.on_blur
            && self.empty_text == other.empty_text
            && self.item_style == other.item_style
            && self.active_item_style == other.active_item_style
            && self.header_style == other.header_style
            && self.description_style == other.description_style
            && self.active_description_style == other.active_description_style
            && self.focus_description_style == other.focus_description_style
            && self.description_placement == other.description_placement
            && self.description_separator == other.description_separator
            && self.description_selection == other.description_selection
            && self.description_overflow == other.description_overflow
            && self.primary_truncate_description_first == other.primary_truncate_description_first
            && self.primary_description_gap == other.primary_description_gap
            && self.primary_min_label_width == other.primary_min_label_width
            && self.preserve_groups == other.preserve_groups
            && self.preserve_item_order == other.preserve_item_order
            && self.navigation_wrap == other.navigation_wrap
            && self.match_style == other.match_style
            && self.show_scores == other.show_scores
            && self.score_gradient == other.score_gradient
            && self.score_range == other.score_range
            && self.match_mode == other.match_mode
            && self.typo_tolerance == other.typo_tolerance
            && self.case_matching == other.case_matching
            && self.normalization == other.normalization
            && self.input_key_interceptor.is_some() == other.input_key_interceptor.is_some()
            && self.on_query_change == other.on_query_change
            && self.on_highlight == other.on_highlight
            && self.on_select == other.on_select
            && self.on_activate == other.on_activate
            && self.on_context_menu == other.on_context_menu
            && render_item_eq(&self.render_item, &other.render_item)
            && render_status_eq(&self.item_status, &other.item_status)
            && render_gutter_eq(&self.item_gutter, &other.item_gutter)
    }
}

fn render_item_eq<T>(left: &Option<SearchRenderer<T>>, right: &Option<SearchRenderer<T>>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}

fn render_gutter_eq<T>(
    left: &Option<SearchGutterRenderer<T>>,
    right: &Option<SearchGutterRenderer<T>>,
) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}

fn render_status_eq<T>(
    left: &Option<SearchStatusRenderer<T>>,
    right: &Option<SearchStatusRenderer<T>>,
) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        (None, None) => true,
        _ => false,
    }
}

/// A fuzzy search palette.
///
/// # Modes
///
/// `SearchPalette` supports two query ownership modes:
///
/// ## Uncontrolled (default)
///
/// The palette renders its own `Input` widget and owns the query state
/// (including undo/redo history). This is the fast path for the common
/// "modal search / command palette" use case.
///
/// ```no_run
/// # use tui_lipan::prelude::*;
/// # use std::sync::Arc;
/// SearchPalette::<Arc<str>>::new()
///     .initial_query("src/")
///     .on_activate(Callback::new(|ev: SearchEvent<Arc<str>>| {
///         // handle activation
///     }));
/// ```
///
/// ## Controlled
///
/// When [`query`](Self::query) is set the palette operates in controlled mode:
///
/// - **No `Input` widget is rendered** - the caller is responsible for
///   displaying and updating the query string (e.g. inside a `Frame` divider).
/// - **No `TextInput` or undo history is allocated** - only a single
///   `Arc<str>` is stored.
/// - Changes to the `query` prop are picked up automatically via
///   `on_props_changed`, which refreshes the result list.
/// - Navigation keys (`↑↓ Enter PgUp PgDn Home End`) are handled by the
///   component's `on_key` when the results list has focus.
///
/// ```no_run
/// # use tui_lipan::prelude::*;
/// # use std::sync::Arc;
/// // The caller owns `query: Arc<str>` and passes it every render.
/// // SearchPalette only rerenders the results list.
/// SearchPalette::<Arc<str>>::new()
///     .query(Arc::from("search text"))
///     .on_activate(Callback::new(|ev: SearchEvent<Arc<str>>| {
///         // handle activation
///     }));
/// ```
///
/// See `examples/search_palette_hub.rs` (Controlled tab) for a full example embedding
/// the query input inside a `Frame` divider with `join_frame(true)`.
#[derive(Clone)]
pub struct SearchPalette<T> {
    props: SearchPaletteProps<T>,
}

impl<T: Clone + PartialEq> Default for SearchPalette<T> {
    fn default() -> Self {
        Self {
            props: SearchPaletteProps {
                items: Arc::from([]),
                entries: Arc::from([]),
                sync_match_limit: DEFAULT_SYNC_MATCH_LIMIT,
                sync_selection: false,
                initial_query: "".into(),
                reset_key: None,
                initial_selected_item_index: None,
                item_key: None,
                query: None,
                placeholder: "Search...".into(),
                results_header: None,
                input_accessory: None,
                auto_select: true,
                activate_on_click: false,
                width: Length::Flex(1),
                height: Length::Flex(1),
                max_width: None,
                max_height: None,
                input_prefix: None,
                input_suffix: None,
                input_border: false,
                input_divider: true,
                input_divider_style: Style::default(),
                input_divider_join_frame: true,
                input_caret_shape: None,
                input_caret_blinking: None,
                input_caret_color: None,
                input_border_style: BorderStyle::Plain,
                input_padding: Padding {
                    left: 1,
                    right: 1,
                    top: 0,
                    bottom: 0,
                },
                input_style: Style::default(),
                input_hover_style: StyleSlot::Inherit,
                input_focus_style: StyleSlot::Inherit,
                input_focus_content_style: Style::default(),
                input_placeholder_style: Style::default(),
                input_focus_placeholder_style: Style::default(),
                input_prefix_style: Style::default(),
                input_focus_prefix_style: Style::default(),
                input_suffix_style: Style::default(),
                input_focus_suffix_style: Style::default(),
                list_config: ListConfig {
                    border: false,
                    border_style: BorderStyle::Plain,
                    padding: Padding::default(),
                    style: Style::default(),
                    selection_style: StyleSlot::Inherit,
                    unfocused_selection_style: StyleSlot::Inherit,
                    selection_full_width: false,
                    selection_symbol: Some("> ".into()),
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
                list_symbol_column: None,
                list_hover_style: StyleSlot::Inherit,
                list_active_style: StyleSlot::Inherit,
                list_active_symbol: None,
                list_active_symbol_style: None,
                list_unselected_symbol: None,
                list_focusable: true,
                input_key: None,
                tab_stop: true,
                on_focus: None,
                on_blur: None,
                empty_text: Some("No matches".into()),
                item_style: Style::default(),
                active_item_style: None,
                header_style: Style::default(),
                description_style: Style::default(),
                active_description_style: None,
                focus_description_style: None,
                description_placement: DescriptionPlacement::Inline,
                description_separator: None,
                description_selection: true,
                description_overflow: DescriptionOverflow::Truncate,
                primary_truncate_description_first: true,
                primary_description_gap: 0,
                primary_min_label_width: None,
                match_style: Style::default(),
                show_scores: false,
                score_gradient: None,
                score_range: None,
                preserve_groups: false,
                preserve_item_order: false,
                navigation_wrap: true,
                match_mode: SearchMatchMode::default(),
                typo_tolerance: false,
                case_matching: CaseMatching::Smart,
                normalization: Normalization::Smart,
                input_key_interceptor: None,
                on_query_change: None,
                on_highlight: None,
                on_select: None,
                on_activate: None,
                on_context_menu: None,
                render_item: None,
                item_status: None,
                item_gutter: None,
            },
        }
    }
}

impl<T: Clone + PartialEq> SearchPalette<T> {
    /// Create a new search palette.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set searchable items (no headers or spacers).
    pub fn items(mut self, items: impl IntoIterator<Item = SearchItem<T>>) -> Self {
        self.props.items = items.into_iter().collect::<Vec<_>>().into();
        self.props.entries = Arc::from([]);
        self
    }

    /// Set searchable items from a shared slice.
    pub fn items_arc(mut self, items: Arc<[SearchItem<T>]>) -> Self {
        self.props.items = items;
        self.props.entries = Arc::from([]);
        self
    }

    /// Set items with optional headers and spacers.
    ///
    /// Use [`SearchEntry::item`] for searchable rows, [`SearchEntry::header`]
    /// for section labels, and [`SearchEntry::spacer`] for blank separators.
    /// Headers and spacers are excluded from fuzzy matching. They are shown in
    /// the results list only while the query is empty; active search renders a
    /// flat ranked result list for more stable navigation.
    pub fn entries(mut self, entries: impl IntoIterator<Item = SearchEntry<T>>) -> Self {
        let entries: Arc<[SearchEntry<T>]> = entries.into_iter().collect::<Vec<_>>().into();
        self.props.items = entries
            .iter()
            .filter_map(|e| {
                if let SearchEntry::Item(item) = e {
                    Some(item.clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .into();
        self.props.entries = entries;
        self
    }

    /// Set entries from a shared slice.
    ///
    /// Searchable items are derived from [`SearchEntry::Item`] rows in the slice.
    pub fn entries_arc(mut self, entries: Arc<[SearchEntry<T>]>) -> Self {
        self.props.items = entries
            .iter()
            .filter_map(|e| {
                if let SearchEntry::Item(item) = e {
                    Some(item.clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .into();
        self.props.entries = entries;
        self
    }

    /// Set placeholder.
    pub fn placeholder(mut self, placeholder: impl Into<Arc<str>>) -> Self {
        self.props.placeholder = placeholder.into();
        self
    }

    /// Set the maximum item count that still uses synchronous matching.
    ///
    /// Lists at or below this size update immediately on each query change.
    /// Larger lists keep the previous results visible while a background fuzzy
    /// search computes the next result set.
    pub fn sync_match_limit(mut self, limit: usize) -> Self {
        self.props.sync_match_limit = limit;
        self
    }

    /// Keep `on_select` synchronized with the currently visible selection.
    ///
    /// When enabled, the palette also emits `on_select` when it establishes an
    /// initial selection or when query/result changes move the internal
    /// selection to a different source item. Reranking the same selected source
    /// item does not emit a duplicate callback.
    ///
    /// For live previews that must also clear when no result is highlighted,
    /// prefer [`on_highlight`](Self::on_highlight).
    pub fn sync_selection(mut self, sync: bool) -> Self {
        self.props.sync_selection = sync;
        self
    }

    /// Identify items across source updates when their values contain changing indices.
    /// Keys must be stable across refreshes and unique within the source list.
    ///
    /// Without a key, items with equal values are the same item. Assistive technology also goes
    /// by this: it announces the selected row when it becomes another item, not when the label of
    /// the same item changes.
    pub fn item_key(mut self, key: SearchItemKey<T>) -> Self {
        self.props.item_key = Some(key);
        self
    }

    /// Set an initial query to pre-populate the search field.
    ///
    /// Only used in uncontrolled mode (when [`query`](Self::query) is not set).
    pub fn initial_query(mut self, query: impl Into<Arc<str>>) -> Self {
        self.props.initial_query = query.into();
        self
    }

    /// Start over when this value changes, keeping the palette mounted.
    ///
    /// The search field returns to [`initial_query`](Self::initial_query) with an empty undo history
    /// and the highlight to
    /// [`initial_selected_item_index`](Self::initial_selected_item_index), as they would for a
    /// remounted palette, while focus and the scroll position of anything in
    /// [`results_header`](Self::results_header) survive. Use it when one palette presents several
    /// pages, such as category tabs. No callback reports the new query.
    pub fn reset_key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.props.reset_key = Some(key.into());
        self
    }

    /// Start with the result row that corresponds to this index in [`items`](Self::items).
    ///
    /// The item must be present in the current match list; otherwise selection falls back to the
    /// first row. Changing this prop later reseeds the selection, but leaving it unchanged does
    /// not override keyboard or mouse navigation when items are refreshed or reranked. Ignored
    /// when `None` (default).
    pub fn initial_selected_item_index(mut self, index: Option<usize>) -> Self {
        self.props.initial_selected_item_index = index;
        self
    }

    /// Control whether Up/Down navigation wraps at list boundaries.
    ///
    /// Enabled by default. The inner [`List`](crate::widgets::List) uses the same
    /// flag, and input-focused result navigation uses
    /// [`List::step_index`](crate::widgets::List::step_index).
    /// Disable for boundary rows such as "current position" where wrapping from
    /// the last row to the first row would jump unexpectedly.
    pub fn navigation_wrap(mut self, wrap: bool) -> Self {
        self.props.navigation_wrap = wrap;
        self
    }

    /// Drive the search query from outside the widget (controlled mode).
    ///
    /// When set, the palette renders **without** an `Input` widget - the caller
    /// is responsible for displaying and updating the query elsewhere.
    /// Changes to this prop are detected via `on_props_changed` and trigger a
    /// new async search automatically.
    ///
    /// Do not combine with [`initial_query`](Self::initial_query); that prop is
    /// ignored in controlled mode.
    pub fn query(mut self, query: impl Into<Arc<str>>) -> Self {
        self.props.query = Some(query.into());
        self
    }

    /// Place content beside the built-in input. In controlled mode no accessory is shown.
    pub fn input_accessory(mut self, accessory: impl Into<Element>) -> Self {
        self.props.input_accessory = Some(Rc::new(accessory.into()));
        self
    }

    /// Highlight the first result when the query or reset key changes (default: true).
    ///
    /// When disabled, navigation or a click establishes the selection. An explicit
    /// initial selection still takes precedence.
    pub fn auto_select(mut self, enable: bool) -> Self {
        self.props.auto_select = enable;
        self
    }

    /// Insert content above the results, after the built-in input and its divider.
    ///
    /// Use this for category tabs or result controls while retaining the palette's
    /// search input, focus, and keyboard navigation. In controlled mode, the content
    /// appears above the results without a built-in input or divider.
    /// Give the content an explicit height when the palette uses a fixed height.
    pub fn results_header(mut self, header: impl Into<Element>) -> Self {
        self.props.results_header = Some(Rc::new(header.into()));
        self
    }

    /// Set requested palette width.
    pub fn width(mut self, width: Length) -> Self {
        self.props.width = width;
        self
    }

    /// Set requested palette height.
    pub fn height(mut self, height: Length) -> Self {
        self.props.height = height;
        self
    }

    /// Set maximum palette width constraint.
    pub fn max_width(mut self, width: Length) -> Self {
        self.props.max_width = Some(width);
        self
    }

    /// Set maximum palette height constraint.
    pub fn max_height(mut self, height: Length) -> Self {
        self.props.max_height = Some(height);
        self
    }

    /// Set query change callback.
    pub fn on_query_change(mut self, cb: Callback<Arc<str>>) -> Self {
        self.props.on_query_change = Some(cb);
        self
    }

    /// Set highlight change callback for live previews.
    ///
    /// Reports the actually highlighted result, or `None` when nothing is
    /// highlighted (no matches, an empty item list, or [`auto_select`](Self::auto_select)`(false)`
    /// with nothing chosen). Fires at mount (including an initial `None`), on
    /// keyboard and mouse moves, query changes, [`reset_key`](Self::reset_key),
    /// item replacement, controlled and uncontrolled queries, and asynchronous
    /// result updates.
    ///
    /// Fires once per change of highlighted item identity ([`item_key`](Self::item_key)
    /// when set, else the palette's value/index identity). Reranking the same
    /// item does not emit again, and pending asynchronous searches do not emit a
    /// transient `None` while prior results remain visible. Disabled items follow
    /// the palette's normal highlight behavior.
    ///
    /// Use this callback instead of [`on_select`](Self::on_select) with
    /// [`sync_selection`](Self::sync_selection)`(true)` when driving a preview
    /// that needs to clear on empty results. Both callbacks may be set together.
    pub fn on_highlight(mut self, cb: Callback<Option<SearchEvent<T>>>) -> Self {
        self.props.on_highlight = Some(cb);
        self
    }

    /// Set selection callback.
    ///
    /// By default this fires for explicit keyboard or mouse selection changes.
    /// Combine with [`sync_selection`](Self::sync_selection) to also receive the
    /// currently visible selection when the palette initializes or when query
    /// changes move the internal selection. Use [`on_highlight`](Self::on_highlight)
    /// for previews that also need to know when nothing is highlighted.
    pub fn on_select(mut self, cb: Callback<SearchEvent<T>>) -> Self {
        self.props.on_select = Some(cb);
        self
    }

    /// Set a pre-insertion key interceptor for the internal `Input` widget.
    ///
    /// This handler runs **before** text insertion. If it returns `true`, the
    /// key is consumed and no character is inserted. Use this to remap keys
    /// like spacebar to a different action (e.g. toggle) in the palette.
    ///
    /// The palette claims navigation keys (arrows, `PageUp`/`PageDown`, and
    /// `Home`/`End`) first when matching results exist. It claims `Enter` first
    /// only when a matching result is selected. Otherwise the interceptor can
    /// use `Enter` to submit the query, including when matches are visible but
    /// none is selected (see [`auto_select`](Self::auto_select)).
    ///
    /// Only effective in uncontrolled mode (when [`query`](Self::query) is not set).
    pub fn input_key_interceptor(mut self, handler: KeyHandler) -> Self {
        self.props.input_key_interceptor = Some(handler);
        self
    }

    /// Activate enabled results on a single left click.
    ///
    /// By default, one click selects a result for preview and a double-click activates it.
    /// Enter activates the selected result in either mode.
    pub fn activate_on_click(mut self, activate: bool) -> Self {
        self.props.activate_on_click = activate;
        self
    }

    /// Handle activation by Enter, double-click, or a single click when
    /// [`activate_on_click`](Self::activate_on_click) is enabled.
    pub fn on_activate(mut self, cb: Callback<SearchEvent<T>>) -> Self {
        self.props.on_activate = Some(cb);
        self
    }

    /// Handle a right-button press on an enabled result without changing selection or focus.
    ///
    /// The event identifies the result in both the filtered results and the source items.
    pub fn on_context_menu(mut self, cb: Callback<(SearchEvent<T>, crate::MouseEvent)>) -> Self {
        self.props.on_context_menu = Some(cb);
        self
    }

    // -- Input forwarding --

    /// Override the prefix shown before the query text (default: `" "`).
    pub fn input_prefix(mut self, prefix: impl Into<Arc<str>>) -> Self {
        self.props.input_prefix = Some(prefix.into());
        self
    }

    /// Override the suffix shown after the query text (default: `"{matches}/{total}"`).
    pub fn input_suffix(mut self, suffix: impl Into<Arc<str>>) -> Self {
        self.props.input_suffix = Some(suffix.into());
        self
    }

    /// Set input border.
    pub fn input_border(mut self, border: bool) -> Self {
        self.props.input_border = border;
        self
    }

    /// Reserve a row for a divider below the input (uncontrolled mode).
    ///
    /// Default: `true`.
    pub fn input_divider(mut self, divider: bool) -> Self {
        self.props.input_divider = divider;
        self
    }

    /// Set the style of the divider below the input (uncontrolled mode).
    pub fn input_divider_style(mut self, style: Style) -> Self {
        self.props.input_divider_style = style;
        self
    }

    /// Control whether the divider joins the surrounding frame border.
    ///
    /// Default: `true`.
    pub fn input_divider_join_frame(mut self, join: bool) -> Self {
        self.props.input_divider_join_frame = join;
        self
    }

    /// Override the active theme's input caret shape (block, bar, or underline).
    pub fn input_caret_shape(mut self, shape: CaretShape) -> Self {
        self.props.input_caret_shape = Some(shape);
        self
    }

    /// Override whether the input caret blinks.
    ///
    /// Falls back to the active theme when unset, and has no effect while the
    /// resolved shape is [`CaretShape::TerminalDefault`].
    pub fn input_caret_blinking(mut self, blinking: bool) -> Self {
        self.props.input_caret_blinking = Some(blinking);
        self
    }

    /// Override the active theme's input caret color (OSC 12 cursor color, terminal support required).
    pub fn input_caret_color(mut self, color: Color) -> Self {
        self.props.input_caret_color = Some(color);
        self
    }

    /// Set input border style.
    pub fn input_border_style(mut self, border_style: BorderStyle) -> Self {
        self.props.input_border_style = border_style;
        self
    }

    /// Set input padding.
    pub fn input_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.input_padding = padding.into();
        self
    }

    /// Set input style.
    pub fn input_style(mut self, style: Style) -> Self {
        self.props.input_style = style;
        self
    }

    /// Set input hover style.
    pub fn input_hover_style(mut self, style: Style) -> Self {
        self.props.input_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed input hover style.
    pub fn extend_input_hover_style(mut self, style: Style) -> Self {
        self.props.input_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed input hover style.
    pub fn inherit_input_hover_style(mut self) -> Self {
        self.props.input_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set input hover style slot directly for composite forwarding.
    pub fn input_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.input_hover_style = slot;
        self
    }

    /// Set input focus chrome style.
    pub fn input_focus_style(mut self, style: Style) -> Self {
        self.props.input_focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed input focus style.
    pub fn extend_input_focus_style(mut self, style: Style) -> Self {
        self.props.input_focus_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed input focus style.
    pub fn inherit_input_focus_style(mut self) -> Self {
        self.props.input_focus_style = StyleSlot::Inherit;
        self
    }

    /// Set input focus style slot directly for composite forwarding.
    pub fn input_focus_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.input_focus_style = slot;
        self
    }

    /// Set focused input content text style.
    pub fn input_focus_content_style(mut self, style: Style) -> Self {
        self.props.input_focus_content_style = style;
        self
    }

    /// Set input placeholder style.
    pub fn input_placeholder_style(mut self, style: Style) -> Self {
        self.props.input_placeholder_style = style;
        self
    }

    /// Set input focus placeholder style.
    pub fn input_focus_placeholder_style(mut self, style: Style) -> Self {
        self.props.input_focus_placeholder_style = style;
        self
    }

    /// Set input prefix style.
    pub fn input_prefix_style(mut self, style: Style) -> Self {
        self.props.input_prefix_style = style;
        self
    }

    /// Set input focus prefix style.
    pub fn input_focus_prefix_style(mut self, style: Style) -> Self {
        self.props.input_focus_prefix_style = style;
        self
    }

    /// Set input suffix style.
    pub fn input_suffix_style(mut self, style: Style) -> Self {
        self.props.input_suffix_style = style;
        self
    }

    /// Set input focus suffix style.
    pub fn input_focus_suffix_style(mut self, style: Style) -> Self {
        self.props.input_focus_suffix_style = style;
        self
    }

    // -- List forwarding --

    /// Set list config.
    pub fn list_config(mut self, config: ListConfig) -> Self {
        self.props.list_config = config;
        self
    }

    /// Control whether the internal list reserves and renders its built-in symbol column.
    ///
    /// This is a convenience override for search/command palettes that use custom
    /// row gutters instead of the selected-row marker column. Gutter spacing and
    /// non-selectable-row gutter participation remain available through
    /// [`Self::list_config`].
    pub fn list_symbol_column(mut self, enabled: bool) -> Self {
        self.props.list_symbol_column = Some(enabled);
        self
    }

    /// Set list border.
    pub fn list_border(mut self, border: bool) -> Self {
        self.props.list_config.border = border;
        self
    }

    /// Set list border style.
    pub fn list_border_style(mut self, border_style: BorderStyle) -> Self {
        self.props.list_config.border_style = border_style;
        self
    }

    /// Set list padding.
    pub fn list_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.list_config.padding = padding.into();
        self
    }

    /// Set list style.
    pub fn list_style(mut self, style: Style) -> Self {
        self.props.list_config.style = style;
        self
    }

    /// Set list hover style.
    pub fn list_hover_style(mut self, style: Style) -> Self {
        self.props.list_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed list hover style.
    pub fn extend_list_hover_style(mut self, style: Style) -> Self {
        self.props.list_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed list hover style.
    pub fn inherit_list_hover_style(mut self) -> Self {
        self.props.list_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set list hover style slot directly for composite forwarding.
    pub fn list_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.list_hover_style = slot;
        self
    }

    /// Set list highlight style.
    pub fn list_selection_style(mut self, style: Style) -> Self {
        self.props.list_config.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed list highlight style.
    pub fn extend_list_selection_style(mut self, style: Style) -> Self {
        self.props.list_config.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed list highlight style.
    pub fn inherit_list_selection_style(mut self) -> Self {
        self.props.list_config.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set list highlight style slot directly for composite forwarding.
    pub fn list_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.list_config.selection_style = slot;
        self
    }

    /// Set list highlight style while the list is not focused.
    pub fn list_unfocused_selection_style(mut self, style: Style) -> Self {
        self.props.list_config.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed list highlight style while the list is not focused.
    pub fn extend_list_unfocused_selection_style(mut self, style: Style) -> Self {
        self.props.list_config.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed list highlight style while the list is not focused.
    pub fn inherit_list_unfocused_selection_style(mut self) -> Self {
        self.props.list_config.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set list unfocused highlight style slot directly for composite forwarding.
    pub fn list_unfocused_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.list_config.unfocused_selection_style = slot;
        self
    }

    /// Set list highlight symbol.
    pub fn list_selection_symbol(mut self, symbol: impl Into<Arc<str>>) -> Self {
        self.props.list_config.selection_symbol = Some(symbol.into());
        self
    }

    /// Set the trailing list selection symbol (right "pill" cap). Pairs with
    /// [`Self::list_selection_symbol`] and shares the selection symbol style.
    pub fn list_selection_symbol_right(mut self, symbol: impl Into<Arc<str>>) -> Self {
        self.props.list_config.selection_symbol_right = Some(symbol.into());
        self
    }

    /// Set list highlight symbol style.
    pub fn list_selection_symbol_style(mut self, style: Style) -> Self {
        self.props.list_config.selection_symbol_style = Some(style);
        self
    }

    /// Set list highlight symbol style while the list is not focused.
    pub fn list_unfocused_selection_symbol_style(mut self, style: Style) -> Self {
        self.props.list_config.unfocused_selection_symbol_style = Some(style);
        self
    }

    /// Set the symbol shown for non-selected items (indentation alignment).
    pub fn list_unselected_symbol(mut self, symbol: impl Into<Arc<str>>) -> Self {
        self.props.list_unselected_symbol = Some(symbol.into());
        self
    }

    /// Extend the highlight style to the full width of the list.
    pub fn list_selection_full_width(mut self, full_width: bool) -> Self {
        self.props.list_config.selection_full_width = full_width;
        self
    }

    /// Set hover style applied to individual list items on mouse hover.
    pub fn list_item_hover_style(mut self, style: Style) -> Self {
        self.props.list_config.item_hover_style = Some(StyleSlot::Replace(style));
        self
    }

    /// Extend the themed list item-hover style.
    pub fn extend_list_item_hover_style(mut self, style: Style) -> Self {
        self.props.list_config.item_hover_style = Some(StyleSlot::Extend(style));
        self
    }

    /// Inherit the themed list item-hover style.
    pub fn inherit_list_item_hover_style(mut self) -> Self {
        self.props.list_config.item_hover_style = Some(StyleSlot::Inherit);
        self
    }

    /// Set list item-hover style slot directly for composite forwarding.
    pub fn list_item_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.list_config.item_hover_style = Some(slot);
        self
    }

    /// Set list active item style.
    pub fn list_active_style(mut self, style: Style) -> Self {
        self.props.list_active_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the themed list active style.
    pub fn extend_list_active_style(mut self, style: Style) -> Self {
        self.props.list_active_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the themed list active style.
    pub fn inherit_list_active_style(mut self) -> Self {
        self.props.list_active_style = StyleSlot::Inherit;
        self
    }

    /// Set list active style slot directly for composite forwarding.
    pub fn list_active_style_slot(mut self, slot: StyleSlot) -> Self {
        self.props.list_active_style = slot;
        self
    }

    /// Set list active item symbol.
    pub fn list_active_symbol(mut self, symbol: impl Into<Arc<str>>) -> Self {
        self.props.list_active_symbol = Some(symbol.into());
        self
    }

    /// Set list active item symbol style.
    pub fn list_active_symbol_style(mut self, style: Style) -> Self {
        self.props.list_active_symbol_style = Some(style);
        self
    }

    /// Set list row padding for normal rows.
    ///
    /// Only left/right are used by List; top/bottom are ignored.
    pub fn list_item_horizontal_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.list_config.item_horizontal_padding = padding.into();
        self
    }

    /// Set list row padding for header rows.
    ///
    /// Only left/right are used by List; top/bottom are ignored.
    pub fn list_header_horizontal_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.list_config.header_horizontal_padding = padding.into();
        self
    }

    /// Control whether the list can receive keyboard focus.
    pub fn list_focusable(mut self, focusable: bool) -> Self {
        self.props.list_focusable = focusable;
        self
    }

    /// Set a reconciliation key on the query input.
    ///
    /// Keying the palette element itself keys the palette's container, which is not focusable, so
    /// `Context::request_focus` on that key can only reach the input through the container's
    /// first-focusable-descendant fallback - and lands elsewhere the moment the palette gains
    /// another focusable widget. This addresses the input directly:
    ///
    /// ```ignore
    /// SearchPalette::<T>::new().input_key("command-palette-query")
    /// // ...
    /// ctx.request_focus("command-palette-query");
    /// ```
    ///
    /// Only meaningful in uncontrolled mode; a controlled palette renders no input of its own.
    pub fn input_key(mut self, key: impl Into<Key>) -> Self {
        self.props.input_key = Some(key.into());
        self
    }

    /// Control whether the palette's primary focus target participates in tab navigation.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.props.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the palette's primary focus target receives focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.props.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the palette's primary focus target loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.props.on_blur = Some(cb);
        self
    }

    /// Set list scrollbar.
    pub fn list_scrollbar(mut self, scroll: bool) -> Self {
        self.props.list_config.scrollbar = scroll;
        self
    }

    /// Set list scrollbar configuration.
    pub fn list_scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.props.list_config.scrollbar_config = config;
        self
    }

    /// Set empty text.
    pub fn empty_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.props.empty_text = Some(text.into());
        self
    }

    /// Set empty text style.
    pub fn empty_text_style(mut self, style: Style) -> Self {
        self.props.list_config.empty_text_style = style;
        self
    }

    /// Set an extra inset around empty-state text.
    ///
    /// Empty copy is prose rather than a row. Row padding, gutters, and selection caps do not
    /// apply when there are no items, so this insets the placeholder independently. Combined
    /// with [`Self::list_item_horizontal_padding`]. Defaults to none.
    pub fn empty_text_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.props.list_config.empty_text_padding = padding.into();
        self
    }

    // -- Item rendering --

    /// Set item base style.
    pub fn item_style(mut self, style: Style) -> Self {
        self.props.item_style = style;
        self
    }

    /// Set the style applied to section header rows (entries created with
    /// [`SearchEntry::header`]). Defaults to the inherited/ambient style, which
    /// makes headers look like normal items.
    pub fn header_style(mut self, style: Style) -> Self {
        self.props.header_style = style;
        self
    }

    /// Set description style.
    pub fn description_style(mut self, style: Style) -> Self {
        self.props.description_style = style;
        self
    }

    /// Set description placement.
    pub fn description_placement(mut self, placement: DescriptionPlacement) -> Self {
        self.props.description_placement = placement;
        self
    }

    /// Set the separator between label and inline description.
    ///
    /// Only applies to [`DescriptionPlacement::Inline`]. Defaults to `" - "`.
    /// Pass `" "` for a single space gap with no visible separator.
    pub fn description_separator(mut self, separator: impl Into<Arc<str>>) -> Self {
        self.props.description_separator = Some(separator.into());
        self
    }

    /// Control whether selection highlight applies to description text.
    ///
    /// For [`DescriptionPlacement::Inline`], description shares the primary line,
    /// so this setting has no effect.
    pub fn description_selection(mut self, highlight: bool) -> Self {
        self.props.description_selection = highlight;
        self
    }

    /// Control whether descriptions wrap or truncate.
    ///
    /// Wrapping applies to [`DescriptionPlacement::Above`] and
    /// [`DescriptionPlacement::Below`].
    /// [`DescriptionPlacement::Inline`] and [`DescriptionPlacement::Right`]
    /// always truncate to keep a single primary row.
    pub fn description_overflow(mut self, overflow: DescriptionOverflow) -> Self {
        self.props.description_overflow = overflow;
        self
    }

    /// Control which side of a primary row is truncated first when it has right-aligned content.
    ///
    /// Defaults to `true`, preserving the usual palette behavior of truncating descriptions before
    /// labels. Set to `false` when the right-aligned description is metadata that should remain
    /// visible while a long label is shortened.
    pub fn primary_truncate_description_first(mut self, truncate: bool) -> Self {
        self.props.primary_truncate_description_first = truncate;
        self
    }

    /// Keep at least `gap` blank columns between a row's label and its right-aligned description.
    ///
    /// Applies to rows the palette builds for [`DescriptionPlacement::Right`], as
    /// [`ListItem::primary_description_gap`] does for a single row: the gap replaces the single
    /// space the palette otherwise puts in front of the description, and a description that would
    /// be cut down to a bare `…` is hidden together with its gap. Defaults to `0`.
    ///
    /// [`ListItem::primary_description_gap`]: crate::widgets::ListItem::primary_description_gap
    pub fn primary_description_gap(mut self, gap: u16) -> Self {
        self.props.primary_description_gap = gap;
        self
    }

    /// Keep at least this much of a row's label when its right-aligned description wins the row.
    ///
    /// Only matters with [`primary_truncate_description_first(false)`]: the description is cut
    /// first until the label has this much, as [`ListItem::primary_min_label_width`] does for a
    /// single row. `Length::Percent` is a share of the width the row's label, gap, and description
    /// share. Rows from a custom [`render_item`] set their own.
    ///
    /// [`primary_truncate_description_first(false)`]: Self::primary_truncate_description_first
    /// [`ListItem::primary_min_label_width`]: crate::widgets::ListItem::primary_min_label_width
    /// [`render_item`]: Self::render_item
    pub fn primary_min_label_width(mut self, width: Length) -> Self {
        self.props.primary_min_label_width = Some(width);
        self
    }

    /// Set match highlight style.
    pub fn match_style(mut self, style: Style) -> Self {
        self.props.match_style = style;
        self
    }

    /// Show a numeric score in the right slot for matched rows.
    pub fn show_scores(mut self, show: bool) -> Self {
        self.props.show_scores = show;
        self
    }

    /// Set gradient used to color score values.
    pub fn score_gradient(mut self, gradient: ColorGradient) -> Self {
        self.props.score_gradient = Some(gradient);
        self
    }

    /// Set explicit score range used by score gradient.
    pub fn score_range(mut self, min: u64, max: u64) -> Self {
        self.props.score_range = Some(GradientRange::new(min, max));
        self
    }

    /// Keep group structure (headers/spacers) visible during active search.
    ///
    /// By default, groups are only shown while the query is empty and hidden
    /// once a search term is entered. When set to `true`, matched items remain
    /// grouped under their original category headers, empty groups are
    /// suppressed automatically, and arrow-key navigation follows visual
    /// (definition) order rather than score order.
    pub fn preserve_groups(mut self, preserve: bool) -> Self {
        self.props.preserve_groups = preserve;
        self
    }

    /// Keep matched items in their source order instead of reranking them by fuzzy score.
    ///
    /// Matching still filters the items for the current query, but the surviving rows retain the
    /// order supplied to [`Self::items`] or [`Self::entries`]. This is useful when the caller has
    /// already searched or ordered the data (for example, scrollback results). The setting applies
    /// to both synchronous and asynchronous result updates.
    pub fn preserve_item_order(mut self, preserve: bool) -> Self {
        self.props.preserve_item_order = preserve;
        self
    }

    /// Set the matching strategy used to rank results.
    ///
    /// Defaults to [`SearchMatchMode::Fuzzy`]. See [`SearchMatchMode::Hybrid`]
    /// for exact/prefix/word-prefix/substring/fuzzy tiered matching.
    pub fn match_mode(mut self, mode: SearchMatchMode) -> Self {
        self.props.match_mode = mode;
        self
    }

    /// Allow one typo per fuzzy term of 4–64 folded characters. Disabled by default.
    ///
    /// When a subsequence misses, a contiguous span can still match after a
    /// substitution, swapping two adjacent letters, or removing one extra query
    /// letter. Applies only to [`SearchMatchMode::Fuzzy`].
    pub fn typo_tolerance(mut self, enabled: bool) -> Self {
        self.props.typo_tolerance = enabled;
        self
    }

    /// Set case matching configuration.
    pub fn case_matching(mut self, case: CaseMatching) -> Self {
        self.props.case_matching = case;
        self
    }

    /// Set normalization configuration.
    pub fn normalization(mut self, normalization: Normalization) -> Self {
        self.props.normalization = normalization;
        self
    }

    /// Override the label style for active items in the default renderer.
    ///
    /// When set, active items' label spans use this style instead of [`item_style`](Self::item_style).
    /// Has no effect when a custom [`render_item`](Self::render_item) renderer is used.
    pub fn active_item_style(mut self, style: Style) -> Self {
        self.props.active_item_style = Some(style);
        self
    }

    /// Override the description style for active items in the default renderer.
    ///
    /// When set, active items' description spans use this style instead of
    /// [`description_style`](Self::description_style).
    /// Has no effect when a custom [`render_item`](Self::render_item) renderer is used.
    pub fn active_description_style(mut self, style: Style) -> Self {
        self.props.active_description_style = Some(style);
        self
    }

    /// Override the description style for the currently focused (selected) item
    /// in the default renderer.
    ///
    /// When set, the focused item's description spans use this style instead of
    /// [`description_style`](Self::description_style). Takes precedence over
    /// [`active_description_style`](Self::active_description_style).
    /// Has no effect when a custom [`render_item`](Self::render_item) renderer is used.
    pub fn focus_description_style(mut self, style: Style) -> Self {
        self.props.focus_description_style = Some(style);
        self
    }

    /// Set a custom renderer for matched items.
    ///
    /// List owns the selection highlight. Do not paint a selection background here.
    /// Use [`crate::style::RowStylePolicy::PreserveForeground`] on semantic spans
    /// to retain their foreground colours while List applies the selection background.
    /// Prefer [`SearchItem::label_style`] and [`SearchItem::right_style`] for text styling.
    ///
    /// Return [`Some`] to replace the default rendering for that item, or [`None`] to fall
    /// through to the built-in default renderer.
    pub fn render_item(mut self, renderer: SearchRenderer<T>) -> Self {
        self.props.render_item = Some(renderer);
        self
    }

    /// Set a custom per-row status renderer for the list symbol column.
    ///
    /// Status content replaces the selection or unselected symbol/spaces for
    /// that row, while active symbols keep priority.
    pub fn item_status(mut self, renderer: SearchStatusRenderer<T>) -> Self {
        self.props.item_status = Some(renderer);
        self
    }

    /// Set a custom left-gutter renderer for matched items.
    ///
    /// This preserves the built-in row rendering and only attaches a fixed-width
    /// gutter, which is useful for status widgets such as [`Spinner`](crate::widgets::Spinner).
    pub fn item_gutter(mut self, renderer: SearchGutterRenderer<T>) -> Self {
        self.props.item_gutter = Some(renderer);
        self
    }
}

impl<T: Clone + PartialEq + 'static> From<SearchPalette<T>> for Element {
    fn from(palette: SearchPalette<T>) -> Self {
        component::element(palette.props)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        SearchItem, SearchMatchMode, rank_search_palette_indices,
        rank_search_palette_indices_with_mode, rank_search_palette_indices_with_score,
    };

    #[test]
    fn external_ranking_returns_source_order_without_scoring() {
        let items = [SearchItem::new("unrelated", 0), SearchItem::new("other", 1)];
        let ranked = rank_search_palette_indices_with_mode(
            &items,
            "query",
            SearchMatchMode::External,
            |_, _, _| panic!("external mode must not score"),
        );
        assert_eq!(ranked, [0, 1]);
    }

    #[test]
    fn rank_search_palette_indices_uses_identity_scoring() {
        let items = vec![
            SearchItem::new("alpha", 0),
            SearchItem::new("alpine", 1),
            SearchItem::new("beta", 2),
        ];

        let ranked = rank_search_palette_indices(&items, "alp");
        let ranked_with_identity =
            rank_search_palette_indices_with_score(&items, "alp", |_, _, score| score as f64);

        assert_eq!(ranked_with_identity, ranked);
    }

    #[test]
    fn items_arc_and_entries_arc_preserve_shared_slices() {
        use super::{SearchEntry, SearchPalette};
        use std::sync::Arc;

        let items: Arc<[SearchItem<usize>]> =
            Arc::from([SearchItem::new("alpha", 0), SearchItem::new("beta", 1)]);
        let palette = SearchPalette::new().items_arc(Arc::clone(&items));
        assert!(Arc::ptr_eq(&palette.props.items, &items));
        assert!(palette.props.entries.is_empty());

        let entries: Arc<[SearchEntry<usize>]> =
            Arc::from([SearchEntry::header("Group"), SearchEntry::item("gamma", 2)]);
        let palette = SearchPalette::new().entries_arc(Arc::clone(&entries));
        assert!(Arc::ptr_eq(&palette.props.entries, &entries));
        assert_eq!(palette.props.items.len(), 1);
        assert_eq!(palette.props.items[0].label.as_ref(), "gamma");
    }

    #[test]
    fn rank_search_palette_indices_with_score_can_reorder_matches() {
        let items = vec![
            SearchItem::new("alpha", 0),
            SearchItem::new("alpine", 1),
            SearchItem::new("beta", 2),
        ];

        let ranked = rank_search_palette_indices_with_score(&items, "alp", |index, _, score| {
            if index == 1 {
                score as f64 + 1_000_000.0
            } else {
                score as f64
            }
        });

        assert_eq!(ranked, vec![1, 0]);
    }

    #[test]
    fn rank_search_palette_indices_with_score_does_not_score_empty_query() {
        let items = vec![SearchItem::new("alpha", 0), SearchItem::new("alpine", 1)];

        let ranked = rank_search_palette_indices_with_score(&items, "  ", |_, _, _| {
            panic!("empty queries must not call custom scoring")
        });

        assert_eq!(ranked, vec![0, 1]);
    }

    #[test]
    fn rank_search_palette_indices_with_score_places_nan_after_finite_scores() {
        let items = vec![
            SearchItem::new("alpha", 0),
            SearchItem::new("alpine", 1),
            SearchItem::new("atlas", 2),
        ];

        let ranked = rank_search_palette_indices_with_score(&items, "a", |index, _, _| {
            if index == 1 { 1.0 } else { f64::NAN }
        });

        assert_eq!(ranked, vec![1, 0, 2]);
    }

    #[test]
    fn rank_search_palette_indices_with_mode_applies_hybrid_gating() {
        let items = vec![
            SearchItem::new("Enable pane synchronization", 0),
            SearchItem::new("Layout", 1),
        ];

        // Hybrid rejects the weak scattered fuzzy match and keeps only the prefix match.
        let hybrid = rank_search_palette_indices_with_mode(
            &items,
            "layo",
            SearchMatchMode::Hybrid,
            |_, _, score| score as f64,
        );
        assert_eq!(hybrid, vec![1]);

        // Fuzzy (the default) still surfaces the scattered match.
        let fuzzy =
            rank_search_palette_indices_with_score(&items, "layo", |_, _, score| score as f64);
        assert!(fuzzy.contains(&0));
    }
}
