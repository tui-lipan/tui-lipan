//! List widget.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use crate::callback::{Callback, KeyHandler};
use crate::core::element::{Element, ElementKind};
use crate::core::event::{KeyEvent, MouseEvent};
use crate::style::{BorderStyle, Length, Padding, Paint, ScrollbarConfig, Span, Style, StyleSlot};
use unicode_width::UnicodeWidthStr;

use super::{Spinner, SpinnerFrames, SpinnerSpeed};
use crate::core::event::KeyCode;
use crate::widgets::scroll::{
    ScrollAction, ScrollKeymap, has_command_modifier, scroll_action_from_key,
};

/// Shared configuration for the inner [`List`] used by composite widgets
/// like [`Select`](super::Select), [`ComboBox`](super::ComboBox),
/// [`MultiSelect`](super::MultiSelect), and [`SearchPalette`](super::SearchPalette).
///
/// Each of these widgets composes a `List` and proxies many list-related style
/// fields. `ListConfig` deduplicates the common subset so that a single struct
/// can carry them all.
///
/// Individual convenience setters (e.g. `.list_style(...)`) are still available
/// on each widget; they delegate to the embedded `ListConfig`.
#[derive(Clone, Debug, PartialEq)]
pub struct ListConfig {
    /// Whether to draw a border around the list.
    pub border: bool,
    /// Border style.
    /// Default: `BorderStyle::Plain`.
    pub border_style: BorderStyle,
    /// Inner padding.
    /// Default: `Padding::default()`.
    pub padding: Padding,
    /// Base style.
    pub style: Style,
    /// Style applied to the active_index (selected) item.
    pub selection_style: StyleSlot,
    /// Style applied to the selected item while the list is not focused.
    ///
    /// When unset, `selection_style` is used regardless of focus state.
    pub unfocused_selection_style: StyleSlot,
    /// Per-row hover style. `None` lets each host widget apply its own default
    /// (several fall back to `selection_style`).
    pub item_hover_style: Option<StyleSlot>,
    /// Whether the highlight spans the full row width.
    pub selection_full_width: bool,
    /// Symbol shown on the active_index item.
    pub selection_symbol: Option<Arc<str>>,
    /// Trailing symbol after the selected item's label (pairs with
    /// `selection_symbol` for "pill" caps). Shares `selection_symbol_style`.
    pub selection_symbol_right: Option<Arc<str>>,
    /// Style for the highlight symbol.
    pub selection_symbol_style: Option<Style>,
    /// Style for the highlight symbol while the list is not focused.
    ///
    /// When unset, `selection_symbol_style` is used regardless of focus state.
    pub unfocused_selection_symbol_style: Option<Style>,
    /// Whether to enable the left symbol/status column.
    pub symbol_column: bool,
    /// Explicit gap after the widest item gutter.
    pub gutter_gap: u16,
    /// Whether non-selectable rows participate in gutter alignment.
    pub gutter_for_non_selectable: bool,
    /// Left/right padding for normal rows (interior to the selection highlight).
    /// Selection start/end caps consume this inset on the selected row.
    pub item_horizontal_padding: Padding,
    /// Left/right padding for header rows.
    pub header_horizontal_padding: Padding,
    /// Style for the empty-state placeholder text.
    pub empty_text_style: Style,
    /// Extra inset around empty-state text, independent of row padding.
    pub empty_text_padding: Padding,
    /// Whether to show a vertical scrollbar when content overflows.
    pub scrollbar: bool,
    /// Scrollbar configuration.
    pub scrollbar_config: ScrollbarConfig,
}

impl Default for ListConfig {
    fn default() -> Self {
        Self {
            border: false,
            border_style: BorderStyle::Plain,
            padding: Padding::default(),
            style: Style::default(),
            selection_style: StyleSlot::Inherit,
            unfocused_selection_style: StyleSlot::Inherit,
            item_hover_style: None,
            selection_full_width: false,
            selection_symbol: None,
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
            scrollbar: false,
            scrollbar_config: ScrollbarConfig::default(),
        }
    }
}

/// Standalone lists keep the text foreground. Dropdowns resolve their edge
/// against the active theme at paint time, even under a nested ThemeProvider.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ListBorderColor {
    Text,
    Theme,
    Custom(Paint),
}

impl ListConfig {
    /// Start with the shared [`Select`](super::Select) and [`ComboBox`](super::ComboBox)
    /// defaults, including a border and a scrollbar on overflow. Set the
    /// selection symbol separately if the dropdown needs one.
    pub fn dropdown() -> Self {
        Self::new().border(true).scrollbar(true)
    }

    fn vertical_chrome(&self) -> u16 {
        self.padding
            .vertical()
            .saturating_add(u16::from(self.border) * 2)
    }

    pub(crate) fn dropdown_height(&self, count: usize, height: Option<Length>) -> Length {
        height.unwrap_or_else(|| {
            const MAX_ROWS: u16 = 8;
            let rows = if count == 0 {
                self.empty_text_padding.vertical().saturating_add(1)
            } else {
                u16::try_from(count).unwrap_or(u16::MAX).min(MAX_ROWS)
            };
            Length::Px(rows.saturating_add(self.vertical_chrome()))
        })
    }

    // Before opening there is no measured viewport. Match the list's one-row
    // page overlap using the requested size, excluding padding and borders.
    pub(crate) fn dropdown_page_size(&self, height: Length, count: usize) -> usize {
        let rows = match height {
            Length::Px(h) => usize::from(h.saturating_sub(self.vertical_chrome())),
            // Relative heights have no viewport until the popup opens.
            // Keep the existing fallback for explicit non-pixel sizes.
            _ => return 5,
        };
        rows.min(count).saturating_sub(1).max(1)
    }

    pub(crate) fn into_dropdown(self, height: Length, color: Option<Paint>) -> List {
        let selection = self.selection_style.explicit_style().unwrap_or_default();
        let mut list = List::new()
            .height(height)
            .border(self.border)
            .border_style(self.border_style)
            .padding(self.padding)
            .style(self.style)
            .selection_full_width(self.selection_full_width)
            .selection_symbol(self.selection_symbol)
            .selection_symbol_right(self.selection_symbol_right)
            .selection_symbol_style(self.selection_symbol_style.unwrap_or(selection))
            .unfocused_selection_symbol_style(
                self.unfocused_selection_symbol_style
                    .or_else(|| self.unfocused_selection_style.explicit_style())
                    .unwrap_or(selection),
            )
            .selection_style_slot(self.selection_style)
            .unfocused_selection_style_slot(self.unfocused_selection_style)
            .item_hover_style_slot(self.item_hover_style.unwrap_or(self.selection_style))
            .symbol_column(self.symbol_column)
            .gutter_gap(self.gutter_gap)
            .gutter_for_non_selectable(self.gutter_for_non_selectable)
            .scrollbar(self.scrollbar)
            .scrollbar_config(self.scrollbar_config)
            .item_horizontal_padding(self.item_horizontal_padding)
            .header_horizontal_padding(self.header_horizontal_padding)
            .empty_text_style(self.empty_text_style)
            .empty_text_padding(self.empty_text_padding);
        list.border_color = color.map_or(ListBorderColor::Theme, ListBorderColor::Custom);
        list
    }

    /// Create a new `ListConfig` with defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Set border visibility.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, style: BorderStyle) -> Self {
        self.border_style = style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set highlight style.
    pub fn selection_style(mut self, style: Style) -> Self {
        self.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the theme selection style with this partial overlay.
    pub fn extend_selection_style(mut self, style: Style) -> Self {
        self.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme selection style.
    pub fn inherit_selection_style(mut self) -> Self {
        self.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set highlight style while the list is not focused.
    pub fn unfocused_selection_style(mut self, style: Style) -> Self {
        self.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the theme unfocused-selection style with this partial overlay.
    pub fn extend_unfocused_selection_style(mut self, style: Style) -> Self {
        self.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme unfocused-selection style.
    pub fn inherit_unfocused_selection_style(mut self) -> Self {
        self.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set whether highlight spans the full row width.
    pub fn selection_full_width(mut self, full_width: bool) -> Self {
        self.selection_full_width = full_width;
        self
    }

    /// Set highlight symbol.
    pub fn selection_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.selection_symbol = symbol.map(Into::into);
        self
    }

    /// Set the trailing selection symbol (right "pill" cap). Pairs with
    /// [`Self::selection_symbol`] and shares [`Self::selection_symbol_style`].
    pub fn selection_symbol_right(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.selection_symbol_right = symbol.map(Into::into);
        self
    }

    /// Set highlight symbol style.
    pub fn selection_symbol_style(mut self, style: Style) -> Self {
        self.selection_symbol_style = Some(style);
        self
    }

    /// Set highlight symbol style while the list is not focused.
    pub fn unfocused_selection_symbol_style(mut self, style: Style) -> Self {
        self.unfocused_selection_symbol_style = Some(style);
        self
    }

    /// Set whether the left symbol/status column is enabled.
    pub fn symbol_column(mut self, enabled: bool) -> Self {
        self.symbol_column = enabled;
        self
    }

    /// Set the explicit gap after item gutters.
    pub fn gutter_gap(mut self, gap: u16) -> Self {
        self.gutter_gap = gap;
        self
    }

    /// Set whether headers/spacers participate in gutter column alignment.
    pub fn gutter_for_non_selectable(mut self, enabled: bool) -> Self {
        self.gutter_for_non_selectable = enabled;
        self
    }

    /// Set the per-row hover style.
    pub fn item_hover_style(mut self, style: Style) -> Self {
        self.item_hover_style = Some(StyleSlot::Replace(style));
        self
    }

    /// Set the per-row hover style slot directly.
    pub fn item_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.item_hover_style = Some(slot);
        self
    }

    /// Set left/right padding for normal rows (interior to the highlight).
    pub fn item_horizontal_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.item_horizontal_padding = padding.into();
        self
    }

    /// Set left/right padding for header rows.
    pub fn header_horizontal_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.header_horizontal_padding = padding.into();
        self
    }

    /// Set the empty-state placeholder text style.
    pub fn empty_text_style(mut self, style: Style) -> Self {
        self.empty_text_style = style;
        self
    }

    /// Set an extra inset around empty-state text.
    ///
    /// Empty copy is prose rather than a row. Row padding, gutters, and selection caps do not
    /// apply when there are no items, so this insets the placeholder independently. Combined
    /// with [`Self::item_horizontal_padding`]. Defaults to none.
    pub fn empty_text_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.empty_text_padding = padding.into();
        self
    }

    /// Set scrollbar visibility.
    pub fn scrollbar(mut self, scrollbar: bool) -> Self {
        self.scrollbar = scrollbar;
        self
    }

    /// Set scrollbar configuration.
    pub fn scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.scrollbar_config = config;
        self
    }
}

/// Which end of the list a key should seed an empty selection from.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SeedDirection {
    Forward,
    Backward,
}

/// Resolve the direction a navigation key seeds an empty selection from.
///
/// `PageUp`/`PageDown` are handled outside [`ScrollKeymap`], so they are matched
/// explicitly here; without that, `Down` would establish a cursor while
/// `PageDown` stayed inert on the same list. Command-modifier chords never seed.
pub(crate) fn selection_seed_direction(
    key: &KeyEvent,
    scroll_keys: crate::widgets::ScrollKeymap,
) -> Option<SeedDirection> {
    if has_command_modifier(key) {
        return None;
    }
    match key.code {
        KeyCode::PageDown => return Some(SeedDirection::Forward),
        KeyCode::PageUp => return Some(SeedDirection::Backward),
        _ => {}
    }

    match scroll_action_from_key(key, scroll_keys)? {
        ScrollAction::LineDown(_) | ScrollAction::Home => Some(SeedDirection::Forward),
        ScrollAction::LineUp(_) | ScrollAction::End => Some(SeedDirection::Backward),
        ScrollAction::LineLeft(_) | ScrollAction::LineRight(_) => None,
    }
}

/// A list selection event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ListEvent {
    /// Selected item index.
    pub index: usize,
    /// Modifiers held during the click that caused the event. Empty when a key caused it.
    pub mods: crate::core::event::KeyMods,
    /// 2 for the second click of a double-click, the one that activates; 1 for any other click,
    /// including a third in a quick run. 0 when a key caused the event.
    pub clicks: u8,
}

impl ListEvent {
    /// An event caused by a key.
    pub(crate) fn key(index: usize) -> Self {
        Self {
            index,
            mods: crate::core::event::KeyMods::NONE,
            clicks: 0,
        }
    }

    /// An event caused by the `click_count`th click of a run on a row with `mods` held. Only the
    /// second is a double-click; the detector's third reads as a single click.
    pub(crate) fn click(index: usize, mods: crate::core::event::KeyMods, click_count: u8) -> Self {
        Self {
            index,
            mods,
            clicks: if click_count == 2 { 2 } else { 1 },
        }
    }
}

/// The pointer entering or leaving a list row. See [`List::on_hover`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct ListHoverEvent {
    /// Row index.
    pub index: usize,
    /// Whether the pointer is now over the row.
    pub hovered: bool,
}

/// Semantic role of a list row.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ListItemRole {
    /// Regular selectable row.
    #[default]
    Normal,
    /// Non-selectable section/header row.
    Header,
    /// Non-selectable blank spacer row.
    Spacer,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ListItemPrefixKind {
    Plain,
    Numbered(usize),
}

/// Placement of list symbols relative to the main label content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ListSymbolPosition {
    /// Render the symbol in the left symbol column.
    #[default]
    Left,
    /// Render the symbol immediately after the label content.
    Right,
}

/// A fixed-width left gutter rendered before a list row label.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItemGutter {
    pub(crate) kind: ListItemGutterKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ListItemGutterKind {
    Text(Vec<Span>),
    Spinner(ListItemSpinnerSlot),
}

/// Per-row status content rendered in the list symbol column.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItemStatus {
    pub(crate) kind: ListItemStatusKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ListItemStatusKind {
    Text(Vec<Span>),
    Spinner(ListItemSpinnerSlot),
}

/// Keep the two styles out of the four optional slots in every ListItem.
/// Wrapped rows share them while their animation frames advance independently.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ListSpinnerStyles {
    pub glyph: Style,
    pub label: Style,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListItemSpinnerSlot {
    pub spinner_style: SpinnerFrames,
    pub speed: SpinnerSpeed,
    pub frame: usize,
    pub auto_frame: bool,
    pub label: Option<Arc<str>>,
    pub gap: u16,
    /// Blank cells before the glyph, so a 1-cell frame can match text markers like `" ●"`.
    pub leading: u16,
    pub styles: Option<Arc<ListSpinnerStyles>>,
    /// Keep semantic foregrounds when the row selection supplies its own colour.
    pub preserve_foreground: bool,
}

impl ListItemSpinnerSlot {
    /// Build a spinner slot from a public [`Spinner`].
    pub(crate) fn from_spinner(spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        Self {
            spinner_style: spinner.spinner_style.into(),
            speed: spinner.speed,
            frame: spinner.frame.unwrap_or(0),
            auto_frame: spinner.frame.is_none(),
            label: spinner.label,
            gap: spinner.gap,
            leading: 0,
            styles: (!spinner.style.is_empty() || !spinner.label_style.is_empty()).then(|| {
                Arc::new(ListSpinnerStyles {
                    glyph: spinner.style,
                    label: spinner.label_style,
                })
            }),
            preserve_foreground: false,
        }
    }

    pub(crate) fn glyph_style(&self) -> Style {
        self.styles
            .as_ref()
            .map(|styles| styles.glyph)
            .unwrap_or_default()
    }

    pub(crate) fn label_style(&self) -> Style {
        self.styles
            .as_ref()
            .map(|styles| styles.label)
            .unwrap_or_default()
    }

    pub(crate) fn animated(&self) -> bool {
        self.auto_frame && self.spinner_style.animated()
    }

    /// Columns the spinner itself occupies, including its own label and leading inset.
    pub(crate) fn slot_width(&self) -> u16 {
        let label_width = self
            .label
            .as_ref()
            .map(|label| UnicodeWidthStr::width(label.as_ref()).min(u16::MAX as usize) as u16)
            .unwrap_or(0);
        let label_gap = if label_width > 0 { self.gap } else { 0 };
        self.leading
            .saturating_add(self.spinner_style.width())
            .saturating_add(label_gap)
            .saturating_add(label_width)
    }

    /// Columns the slot occupies next to the text run it is anchored to, including the
    /// gap that separates the two.
    pub(crate) fn anchored_width(&self, has_text: bool) -> u16 {
        let text_gap = if has_text { self.gap } else { 0 };
        self.slot_width().saturating_add(text_gap)
    }
}

impl ListItemGutter {
    /// Create a plain text gutter.
    pub fn text(text: impl Into<Arc<str>>) -> Self {
        Self::from_spans([Span::new(text)])
    }

    /// Create a rich-text gutter.
    pub fn from_spans(spans: impl IntoIterator<Item = Span>) -> Self {
        Self {
            kind: ListItemGutterKind::Text(spans.into_iter().collect()),
        }
    }

    /// Create a spinner gutter.
    pub fn spinner(spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        spinner.into()
    }

    /// Blank cells before a spinner glyph (no-op for text gutters).
    ///
    /// Use `1` when the spinner should line up with text markers like `" ●"`.
    pub fn leading(mut self, leading: u16) -> Self {
        if let ListItemGutterKind::Spinner(spinner) = &mut self.kind {
            spinner.leading = leading;
        }
        self
    }

    pub(crate) fn width(&self) -> u16 {
        match &self.kind {
            ListItemGutterKind::Text(spans) => spans
                .iter()
                .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                .sum::<usize>()
                .min(u16::MAX as usize) as u16,
            ListItemGutterKind::Spinner(spinner) => spinner.slot_width(),
        }
    }

    pub(crate) fn has_animated_spinner(&self) -> bool {
        matches!(&self.kind, ListItemGutterKind::Spinner(slot) if slot.animated())
    }

    pub(crate) fn spinner_mut(&mut self) -> Option<&mut ListItemSpinnerSlot> {
        match &mut self.kind {
            ListItemGutterKind::Spinner(spinner) => Some(spinner),
            ListItemGutterKind::Text(_) => None,
        }
    }
}

impl<S: Into<SpinnerFrames>> From<Spinner<S>> for ListItemGutter {
    fn from(spinner: Spinner<S>) -> Self {
        Self {
            kind: ListItemGutterKind::Spinner(ListItemSpinnerSlot::from_spinner(spinner)),
        }
    }
}

impl ListItemStatus {
    /// Create a plain-text status symbol.
    pub fn text(text: impl Into<Arc<str>>) -> Self {
        Self::from_spans([Span::new(text)])
    }

    /// Create a rich-text status symbol.
    pub fn from_spans(spans: impl IntoIterator<Item = Span>) -> Self {
        Self {
            kind: ListItemStatusKind::Text(spans.into_iter().collect()),
        }
    }

    /// Create an animated spinner status symbol.
    pub fn spinner(spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        spinner.into()
    }

    pub(crate) fn width(&self) -> u16 {
        match &self.kind {
            ListItemStatusKind::Text(spans) => spans
                .iter()
                .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
                .sum::<usize>()
                .min(u16::MAX as usize) as u16,
            ListItemStatusKind::Spinner(spinner) => spinner.spinner_style.width(),
        }
    }

    pub(crate) fn has_animated_spinner(&self) -> bool {
        matches!(&self.kind, ListItemStatusKind::Spinner(slot) if slot.animated())
    }

    pub(crate) fn spinner_mut(&mut self) -> Option<&mut ListItemSpinnerSlot> {
        match &mut self.kind {
            ListItemStatusKind::Spinner(spinner) => Some(spinner),
            ListItemStatusKind::Text(_) => None,
        }
    }
}

impl<S: Into<SpinnerFrames>> From<Spinner<S>> for ListItemStatus {
    fn from(mut spinner: Spinner<S>) -> Self {
        // Only the glyph belongs in the status column.
        spinner.label = None;
        spinner.gap = 0;
        Self {
            kind: ListItemStatusKind::Spinner(ListItemSpinnerSlot::from_spinner(spinner)),
        }
    }
}

/// Which end of a list description loses characters when it does not fit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ListTruncation {
    /// Keep the start and end with `…` (default).
    #[default]
    End,
    /// Keep the end and start with `…`. Suits paths and branch names, whose tail is the part
    /// that tells neighbours apart.
    Start,
}

/// Optional semantic overrides carried by composite widgets (e.g. `ContextMenu`, `Tree`) that
/// project rows through [`List`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ListItemSemantic {
    pub role: Option<crate::automation::SemanticRole>,
    pub name: Option<Arc<str>>,
    pub description: Option<Arc<str>>,
    pub expanded: Option<bool>,
    pub checked: Option<crate::automation::SemanticChecked>,
    pub level: Option<usize>,
}

/// A list item.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItem {
    pub(crate) id: Option<crate::ItemId>,
    /// Which item of its own source a widget draws here. See [`ListItem::identified_by`].
    pub(crate) source: Option<u64>,
    pub(crate) pointer_shape: Option<crate::PointerShape>,
    pub(crate) spans: smallvec::SmallVec<[Span; 1]>,
    /// Width of tree chrome prepended to the label, before its spinner.
    pub(crate) label_prefix_width: u16,
    pub(crate) description_spans: smallvec::SmallVec<[Span; 1]>,
    pub(crate) label_spinner: Option<ListItemSpinnerSlot>,
    pub(crate) label_spinner_position: ListSymbolPosition,
    pub(crate) description_spinner: Option<ListItemSpinnerSlot>,
    pub(crate) description_spinner_position: ListSymbolPosition,
    pub(crate) extra_lines: Vec<ListItemLine>,
    pub(crate) status: Option<ListItemStatus>,
    pub(crate) gutter: Option<ListItemGutter>,
    pub(crate) gutter_line: usize,
    pub(crate) prefix: Option<Arc<str>>,
    pub(crate) prefix_kind: ListItemPrefixKind,
    pub(crate) prefix_style: Option<Style>,
    pub(crate) extra_line_indent: u16,
    pub(crate) style: Style,
    pub(crate) role: ListItemRole,
    pub(crate) disabled: bool,
    pub(crate) active: bool,
    pub(crate) primary_selection_label: bool,
    pub(crate) primary_selection_description: bool,
    pub(crate) primary_hover_label: bool,
    pub(crate) primary_hover_description: bool,
    pub(crate) primary_truncate_description_first: bool,
    pub(crate) primary_wrap_label: bool,
    pub(crate) primary_wrap_description: bool,
    pub(crate) primary_max_label_width: Option<u16>,
    pub(crate) primary_max_description_width: Option<u16>,
    pub(crate) primary_min_label_width: Option<Length>,
    pub(crate) primary_description_truncation: ListTruncation,
    pub(crate) primary_description_fallback_suffix: Option<usize>,
    pub(crate) primary_description_gap: u16,
    pub(crate) symbol_line: usize,
    /// When set, the row is drawn as a horizontal rule in this style with the label centered on
    /// it. See [`ListItem::divider`].
    pub(crate) rule: Option<Arc<Style>>,
    /// Element drawn in place of the label. See [`ListItem::content`].
    pub(crate) content: Option<ElementSlot>,
    pub(crate) content_height: u16,
    pub(crate) key: Option<Arc<str>>,
    pub(crate) effects: Vec<crate::style::VisualEffect>,
    pub(crate) semantic: Option<Box<ListItemSemantic>>,
}

/// An element shared by every clone of the props that hold it, compared by identity.
#[derive(Clone)]
pub(crate) struct ElementSlot(std::rc::Rc<Element>);

impl ElementSlot {
    pub(crate) fn new(element: impl Into<Element>) -> Self {
        Self(std::rc::Rc::new(element.into()))
    }

    pub(crate) fn element(&self) -> Element {
        self.0.as_ref().clone()
    }
}

impl std::fmt::Debug for ElementSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ElementSlot(..)")
    }
}

impl PartialEq for ElementSlot {
    fn eq(&self, other: &Self) -> bool {
        std::rc::Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ElementSlot {}

/// An additional rendered line for a [`ListItem`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListItemLine {
    pub(crate) spans: Vec<Span>,
    pub(crate) description_spans: Vec<Span>,
    pub(crate) label_spinner: Option<ListItemSpinnerSlot>,
    pub(crate) label_spinner_position: ListSymbolPosition,
    pub(crate) description_spinner: Option<ListItemSpinnerSlot>,
    pub(crate) description_spinner_position: ListSymbolPosition,
    pub(crate) style: Style,
    pub(crate) selection_label: bool,
    pub(crate) selection_description: bool,
    pub(crate) hover_label: bool,
    pub(crate) hover_description: bool,
    pub(crate) truncate_description_first: bool,
    pub(crate) wrap_label: bool,
    pub(crate) wrap_description: bool,
    pub(crate) max_label_width: Option<u16>,
    pub(crate) max_description_width: Option<u16>,
    pub(crate) min_label_width: Option<Length>,
    pub(crate) description_truncation: ListTruncation,
    pub(crate) description_gap: u16,
}

impl ListItemLine {
    /// Create a new line.
    pub fn new(content: impl Into<Arc<str>>) -> Self {
        Self {
            spans: vec![Span::new(content)],
            description_spans: Vec::new(),
            label_spinner: None,
            label_spinner_position: ListSymbolPosition::Left,
            description_spinner: None,
            description_spinner_position: ListSymbolPosition::Left,
            style: Style::default(),
            selection_label: true,
            selection_description: true,
            hover_label: true,
            hover_description: true,
            truncate_description_first: false,
            wrap_label: false,
            wrap_description: false,
            max_label_width: None,
            max_description_width: None,
            min_label_width: None,
            description_truncation: ListTruncation::End,
            description_gap: 0,
        }
    }

    /// Create from multiple spans.
    pub fn from_spans(spans: impl IntoIterator<Item = Span>) -> Self {
        Self {
            spans: spans.into_iter().collect(),
            description_spans: Vec::new(),
            label_spinner: None,
            label_spinner_position: ListSymbolPosition::Left,
            description_spinner: None,
            description_spinner_position: ListSymbolPosition::Left,
            style: Style::default(),
            selection_label: true,
            selection_description: true,
            hover_label: true,
            hover_description: true,
            truncate_description_first: false,
            wrap_label: false,
            wrap_description: false,
            max_label_width: None,
            max_description_width: None,
            min_label_width: None,
            description_truncation: ListTruncation::End,
            description_gap: 0,
        }
    }

    /// Replace the description (right-aligned) content.
    pub fn description_spans(mut self, spans: impl IntoIterator<Item = Span>) -> Self {
        self.description_spans = spans.into_iter().collect();
        self
    }

    /// Set description as plain text (creates a single unstyled span).
    pub fn description(mut self, text: impl Into<Arc<str>>) -> Self {
        self.description_spans = vec![Span::new(text)];
        self
    }

    /// Apply a style to all current description spans.
    pub fn description_style(mut self, style: Style) -> Self {
        for span in &mut self.description_spans {
            span.style = style;
        }
        self
    }

    /// Show an animated spinner alongside this line's description.
    ///
    /// The spinner occupies its own reserved cells next to the description text (see
    /// [`ListItemLine::description_spinner_position`]); it never mixes into the
    /// description spans, so description truncation and wrapping stay stable while it
    /// animates. Leaving [`Spinner::frame`] unset lets the runtime animate it.
    pub fn description_spinner(mut self, spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        self.description_spinner = Some(ListItemSpinnerSlot::from_spinner(spinner));
        self
    }

    /// Place the description spinner before ([`ListSymbolPosition::Left`], the default)
    /// or after ([`ListSymbolPosition::Right`]) the description text.
    pub fn description_spinner_position(mut self, position: ListSymbolPosition) -> Self {
        self.description_spinner_position = position;
        self
    }

    /// Show an animated spinner alongside this line's label text.
    ///
    /// Like [`ListItemLine::description_spinner`], the spinner keeps its own reserved
    /// cells, so label truncation stays stable while it animates.
    pub fn label_spinner(mut self, spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        self.label_spinner = Some(ListItemSpinnerSlot::from_spinner(spinner));
        self
    }

    /// Place the label spinner before ([`ListSymbolPosition::Left`], the default) or
    /// after ([`ListSymbolPosition::Right`]) the label text.
    pub fn label_spinner_position(mut self, position: ListSymbolPosition) -> Self {
        self.label_spinner_position = position;
        self
    }

    /// Set line style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Control whether selection highlight applies to the label side.
    pub fn selection_label(mut self, highlight: bool) -> Self {
        self.selection_label = highlight;
        self
    }

    /// Control whether selection highlight applies to the description side.
    pub fn selection_description(mut self, highlight: bool) -> Self {
        self.selection_description = highlight;
        self
    }

    /// Control whether hover style applies to the label side.
    pub fn hover_label(mut self, hover: bool) -> Self {
        self.hover_label = hover;
        self
    }

    /// Control whether hover style applies to the description side.
    pub fn hover_description(mut self, hover: bool) -> Self {
        self.hover_description = hover;
        self
    }

    /// Prefer truncating description content before label content.
    pub fn truncate_description_first(mut self, truncate: bool) -> Self {
        self.truncate_description_first = truncate;
        self
    }

    /// Wrap label content onto additional lines when needed.
    pub fn wrap_label(mut self, wrap: bool) -> Self {
        self.wrap_label = wrap;
        self
    }

    /// Wrap description content onto extra lines when needed.
    pub fn wrap_description(mut self, wrap: bool) -> Self {
        self.wrap_description = wrap;
        self
    }

    /// Limit the label to at most this many columns. Surplus space goes to the description.
    pub fn max_label_width(mut self, width: u16) -> Self {
        self.max_label_width = Some(width);
        self
    }

    /// Limit the description to at most this many columns. Surplus space goes to the label.
    pub fn max_description_width(mut self, width: u16) -> Self {
        self.max_description_width = Some(width);
        self
    }

    /// Keep at least this much of the label when it and the description do not both fit.
    ///
    /// The description is cut first, but only until the label has this many columns; past that
    /// the label is cut as usual. `Percent` is a share of the width the label, gap, and
    /// description share on the line, so it follows the row as the list resizes. `Px` is a column
    /// count. `Auto` and `Flex` keep the whole label, like
    /// [`truncate_description_first`](Self::truncate_description_first). A label narrower than the minimum is never padded,
    /// and a description that fits is never cut.
    ///
    /// ```
    /// use tui_lipan::ListItemLine;
    /// use tui_lipan::prelude::*;
    ///
    /// // A long name gives way to a long description, but never below a third of the row.
    /// let item = ListItemLine::new("Codex: reviewing the focus restore path")
    ///     .description("Working · 2m · rozi (fix/agent-picker-cursor)")
    ///     .min_label_width(Length::Percent(33));
    /// # let _ = item;
    /// ```
    pub fn min_label_width(mut self, width: Length) -> Self {
        self.min_label_width = Some(width);
        self
    }

    /// Choose which end of the description is cut when it does not fit.
    pub fn description_truncation(mut self, truncation: ListTruncation) -> Self {
        self.description_truncation = truncation;
        self
    }

    /// Keep at least `gap` blank columns between the label and the description.
    ///
    /// The gap applies only when both sides have content. With a gap set, a description that
    /// would be cut down to a bare `…` is hidden instead, together with its gap.
    pub fn description_gap(mut self, gap: u16) -> Self {
        self.description_gap = gap;
        self
    }
}

impl ListItem {
    /// Override Interactive-mode feedback for this row without changing selection behavior.
    /// Use `PointerShape::Default` for a row that is selectable but cannot activate.
    pub fn pointer_shape(mut self, shape: crate::PointerShape) -> Self {
        self.pointer_shape = Some(shape);
        self
    }

    /// Create a new list item.
    pub fn new(label: impl Into<Arc<str>>) -> Self {
        Self::from_spans([Span::new(label)])
    }

    /// Draw `content` as the row in place of its label, which stays the row's accessible name.
    ///
    /// The element can hold buttons, tooltips, and other interactive widgets with their own
    /// clicks; the list keeps selection, hover, activation, and keyboard navigation. A list with
    /// any content row renders every row as a composed row (see `docs/widgets/data.md`).
    pub fn content(mut self, content: impl Into<Element>) -> Self {
        self.content = Some(ElementSlot::new(content));
        self
    }

    /// Height of the [`content`](Self::content) element in terminal rows. Default 1.
    ///
    /// `0` collapses the row while keeping its content mounted at the row's width, for example to
    /// keep an active [`DragSource`](crate::widgets::DragSource) alive while its slot closes.
    pub fn content_height(mut self, height: u16) -> Self {
        self.content_height = height;
        self
    }

    /// Stable identity for a composed row, so its widgets keep their state when rows reorder.
    /// A row without a key goes by its [`id`](Self::id), or by its position without either.
    pub fn key(mut self, key: impl Into<Arc<str>>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Create a non-selectable section/header row.
    pub fn header(content: impl Into<Arc<str>>) -> Self {
        Self::new(content)
            .role(ListItemRole::Header)
            .style(Style::default())
    }

    /// Create a non-selectable section header drawn as a horizontal rule with the label centered
    /// on it, like a labelled [`Divider`](crate::widgets::Divider).
    ///
    /// The rule is laid out when the row is rendered, so it spans the row and stays centered at
    /// any list width. For a styled label, build the row with [`ListItem::from_spans`], then set
    /// [`role`](Self::role) to [`ListItemRole::Header`] and [`rule`](Self::rule).
    pub fn divider(content: impl Into<Arc<str>>) -> Self {
        Self::header(content).rule(Style::default())
    }

    /// Draw this row as a horizontal rule in `style`, with its label centered on the rule. The
    /// label keeps its own span styles. Intended for [`ListItemRole::Header`] rows.
    pub fn rule(mut self, style: Style) -> Self {
        self.rule = Some(Arc::new(style));
        self
    }

    /// Create a non-selectable blank spacer row.
    pub fn spacer() -> Self {
        Self::new("").role(ListItemRole::Spacer)
    }

    /// Create from multiple spans.
    pub fn from_spans(spans: impl IntoIterator<Item = Span>) -> Self {
        Self {
            pointer_shape: None,
            spans: spans.into_iter().collect(),
            label_prefix_width: 0,
            description_spans: Default::default(),
            label_spinner: None,
            label_spinner_position: ListSymbolPosition::Left,
            description_spinner: None,
            description_spinner_position: ListSymbolPosition::Left,
            extra_lines: Vec::new(),
            status: None,
            gutter: None,
            gutter_line: 0,
            prefix: None,
            prefix_kind: ListItemPrefixKind::Plain,
            prefix_style: None,
            extra_line_indent: 0,
            style: Style::default(),
            role: ListItemRole::Normal,
            disabled: false,
            active: false,
            id: None,
            source: None,
            primary_selection_label: true,
            primary_selection_description: true,
            primary_hover_label: true,
            primary_hover_description: true,
            primary_truncate_description_first: false,
            primary_wrap_label: false,
            primary_wrap_description: false,
            primary_max_label_width: None,
            primary_max_description_width: None,
            primary_min_label_width: None,
            primary_description_truncation: ListTruncation::End,
            primary_description_fallback_suffix: None,
            primary_description_gap: 0,
            symbol_line: 0,
            rule: None,
            content: None,
            content_height: 1,
            key: None,
            effects: Vec::new(),
            semantic: None,
        }
    }

    pub(crate) fn with_semantic(mut self, semantic: ListItemSemantic) -> Self {
        self.semantic = Some(Box::new(semantic));
        self
    }

    /// Append a render-time visual post-processing effect to this list row.
    pub fn effect(mut self, effect: crate::style::VisualEffect) -> Self {
        self.effects.push(effect);
        self
    }

    /// Append a user-defined per-cell visual effect to this list row.
    ///
    /// Only composed lists capture a pre-paint backdrop. Plain lists pass the painted
    /// cell as the backdrop for effects that request it.
    pub fn custom_effect(self, effect: impl crate::style::CellEffect) -> Self {
        self.effect(crate::style::VisualEffect::Custom(Arc::new(effect)))
    }

    /// Append visual effects to this list row from an iterator.
    pub fn effects<I>(mut self, effects: I) -> Self
    where
        I: IntoIterator<Item = crate::style::VisualEffect>,
    {
        self.effects.extend(effects);
        self
    }

    /// Replace the description (right-aligned) content.
    pub fn description_spans(mut self, spans: impl IntoIterator<Item = Span>) -> Self {
        self.description_spans = spans.into_iter().collect();
        self
    }

    /// Set description as plain text (creates a single unstyled span).
    pub fn description(mut self, text: impl Into<Arc<str>>) -> Self {
        self.description_spans = smallvec::smallvec![Span::new(text)];
        self
    }

    /// Apply a style to all current description spans.
    pub fn description_style(mut self, style: Style) -> Self {
        for span in &mut self.description_spans {
            span.style = style;
        }
        self
    }

    /// Show an animated spinner alongside the primary description.
    ///
    /// The spinner occupies its own reserved cells next to the description text (see
    /// [`ListItem::description_spinner_position`]); it never mixes into the description
    /// spans, so description truncation and wrapping stay stable while it animates.
    /// Leaving [`Spinner::frame`] unset lets the runtime animate it.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tui_lipan::prelude::{ListItem, Spinner};
    /// let item = ListItem::new("Deploy")
    ///     .description("building")
    ///     .description_spinner(Spinner::new());
    /// ```
    pub fn description_spinner(mut self, spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        self.description_spinner = Some(ListItemSpinnerSlot::from_spinner(spinner));
        self
    }

    /// Place the description spinner before ([`ListSymbolPosition::Left`], the default)
    /// or after ([`ListSymbolPosition::Right`]) the description text.
    pub fn description_spinner_position(mut self, position: ListSymbolPosition) -> Self {
        self.description_spinner_position = position;
        self
    }

    /// Show an animated spinner alongside the primary label text.
    ///
    /// Like [`ListItem::description_spinner`], the spinner keeps its own reserved cells,
    /// so label truncation stays stable while it animates. Unlike
    /// [`ListItem::gutter`], the slot belongs to this row alone and does not reserve a
    /// column across every row of the list.
    ///
    /// # Examples
    ///
    /// ```
    /// # use tui_lipan::{ListItem, ListSymbolPosition, Spinner};
    /// let item = ListItem::new("Indexing repository")
    ///     .label_spinner(Spinner::new())
    ///     .label_spinner_position(ListSymbolPosition::Right);
    /// ```
    pub fn label_spinner(mut self, spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        self.label_spinner = Some(ListItemSpinnerSlot::from_spinner(spinner));
        self
    }

    /// Place the label spinner before ([`ListSymbolPosition::Left`], the default) or
    /// after ([`ListSymbolPosition::Right`]) the label text.
    pub fn label_spinner_position(mut self, position: ListSymbolPosition) -> Self {
        self.label_spinner_position = position;
        self
    }

    /// Add an extra rendered line below the primary line.
    pub fn line(mut self, line: impl Into<ListItemLine>) -> Self {
        self.extra_lines.push(line.into());
        self
    }

    /// Set extra lines below the primary line.
    pub fn lines(mut self, lines: impl IntoIterator<Item = ListItemLine>) -> Self {
        self.extra_lines = lines.into_iter().collect();
        self
    }

    /// Set a fixed-width left gutter rendered before the primary label column.
    pub fn gutter(mut self, gutter: impl Into<ListItemGutter>) -> Self {
        self.gutter = Some(gutter.into());
        self
    }

    /// Set per-row status content in the existing list symbol column.
    ///
    /// The status is used only when the row is not showing an active or selected
    /// symbol. This is useful for status markers such as a busy spinner without
    /// creating an extra label gutter column.
    pub fn status(mut self, status: impl Into<ListItemStatus>) -> Self {
        self.status = Some(status.into());
        self
    }

    /// Set a plain-text per-row status symbol.
    pub fn status_symbol(self, symbol: impl Into<Arc<str>>) -> Self {
        self.status(ListItemStatus::text(symbol))
    }

    /// Set an animated per-row status spinner.
    pub fn status_spinner(self, spinner: Spinner<impl Into<SpinnerFrames>>) -> Self {
        self.status(ListItemStatus::spinner(spinner))
    }

    /// Set which visual line carries the gutter.
    ///
    /// `0` means primary line, `1` means first extra line, etc.
    pub fn gutter_line(mut self, line: usize) -> Self {
        self.gutter_line = line;
        self
    }

    /// Set a text prefix for the primary line.
    pub fn prefix(mut self, prefix: impl Into<Arc<str>>) -> Self {
        let prefix = prefix.into();
        self.extra_line_indent =
            UnicodeWidthStr::width(prefix.as_ref()).min(u16::MAX as usize) as u16;
        self.prefix = Some(prefix);
        self.prefix_kind = ListItemPrefixKind::Plain;
        self
    }

    /// Set style for the primary-line prefix.
    pub fn prefix_style(mut self, style: Style) -> Self {
        self.prefix_style = Some(style);
        self
    }

    /// Prefix the row with `"N. "`.
    pub fn numbered(mut self, n: usize) -> Self {
        let prefix = format!("{n}. ");
        self.extra_line_indent =
            UnicodeWidthStr::width(prefix.as_str()).min(u16::MAX as usize) as u16;
        self.prefix = Some(prefix.into());
        self.prefix_kind = ListItemPrefixKind::Numbered(n);
        self
    }

    /// Prefix the row with `"<ch> "`.
    pub fn bulleted(self, ch: char) -> Self {
        self.prefix(format!("{ch} "))
    }

    /// Set extra-line indentation width in terminal columns.
    pub fn extra_line_indent(mut self, indent: u16) -> Self {
        self.extra_line_indent = indent;
        self
    }

    /// Control whether selection highlight applies to primary label content.
    pub fn primary_selection_label(mut self, highlight: bool) -> Self {
        self.primary_selection_label = highlight;
        self
    }

    /// Control whether selection highlight applies to primary description content.
    pub fn primary_selection_description(mut self, highlight: bool) -> Self {
        self.primary_selection_description = highlight;
        self
    }

    /// Control whether hover style applies to primary label content.
    pub fn primary_hover_label(mut self, hover: bool) -> Self {
        self.primary_hover_label = hover;
        self
    }

    /// Control whether hover style applies to primary description content.
    pub fn primary_hover_description(mut self, hover: bool) -> Self {
        self.primary_hover_description = hover;
        self
    }

    /// Prefer truncating primary description content before primary label content.
    pub fn primary_truncate_description_first(mut self, truncate: bool) -> Self {
        self.primary_truncate_description_first = truncate;
        self
    }

    /// Keep the full label before fitting the description. If the description does not fit,
    /// keep only the last `spans` display spans, and only if they fit in full.
    pub(crate) fn primary_description_fallback_suffix(mut self, spans: usize) -> Self {
        self.primary_truncate_description_first = true;
        self.primary_description_fallback_suffix = Some(spans);
        self
    }

    /// Wrap primary label content onto extra lines when needed.
    pub fn primary_wrap_label(mut self, wrap: bool) -> Self {
        self.primary_wrap_label = wrap;
        self
    }

    /// Wrap primary description content onto extra lines when needed.
    pub fn primary_wrap_description(mut self, wrap: bool) -> Self {
        self.primary_wrap_description = wrap;
        self
    }

    /// Limit the primary label to at most this many columns.
    pub fn primary_max_label_width(mut self, width: u16) -> Self {
        self.primary_max_label_width = Some(width);
        self
    }

    /// Limit the primary description to at most this many columns.
    pub fn primary_max_description_width(mut self, width: u16) -> Self {
        self.primary_max_description_width = Some(width);
        self
    }

    /// Keep at least this much of the primary label when it and the description do not both fit.
    ///
    /// The description is cut first, but only until the label has this many columns; past that
    /// the label is cut as usual. `Percent` is a share of the width the label, gap, and
    /// description share on the line, so it follows the row as the list resizes. `Px` is a column
    /// count. `Auto` and `Flex` keep the whole label, like
    /// [`primary_truncate_description_first`](Self::primary_truncate_description_first). A label narrower than the minimum is never padded,
    /// and a description that fits is never cut.
    ///
    /// ```
    /// use tui_lipan::prelude::*;
    ///
    /// // A long name gives way to a long description, but never below a third of the row.
    /// let item = ListItem::new("Codex: reviewing the focus restore path")
    ///     .description("Working · 2m · rozi (fix/agent-picker-cursor)")
    ///     .primary_min_label_width(Length::Percent(33));
    /// # let _ = item;
    /// ```
    pub fn primary_min_label_width(mut self, width: Length) -> Self {
        self.primary_min_label_width = Some(width);
        self
    }

    /// Choose which end of the primary description is cut when it does not fit.
    pub fn primary_description_truncation(mut self, truncation: ListTruncation) -> Self {
        self.primary_description_truncation = truncation;
        self
    }

    /// Keep at least `gap` blank columns between the primary label and description.
    ///
    /// The gap applies only when both sides have content. With a gap set, a description that
    /// would be cut down to a bare `…` is hidden instead, together with its gap.
    pub fn primary_description_gap(mut self, gap: u16) -> Self {
        self.primary_description_gap = gap;
        self
    }

    /// Set which visual line carries the symbol column.
    ///
    /// `0` means primary line, `1` means first extra line, etc.
    pub fn symbol_line(mut self, line: usize) -> Self {
        self.symbol_line = line;
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set semantic row role.
    pub fn role(mut self, role: ListItemRole) -> Self {
        self.role = role;
        self
    }

    /// Stable application identity within the list.
    ///
    /// Give rows an ID when the list filters, sorts or inserts them. Events report it, and
    /// assistive technology and automation follow the item instead of its position, so a screen
    /// reader notices when another item takes the selected place. Changing the label of a row
    /// does not make it another item.
    ///
    /// ```
    /// use tui_lipan::prelude::*;
    ///
    /// let mail = [(7, "Lunch?"), (4, "Invoice")];
    /// let list = List::new().items(mail.map(|(id, subject)| ListItem::new(subject).id(id as u64)));
    /// # let _ = list;
    /// ```
    pub fn id(mut self, id: impl Into<crate::ItemId>) -> Self {
        self.id = Some(id.into());
        self
    }

    fn choice_event(&self, index: usize) -> super::ChoiceEvent {
        super::ChoiceEvent {
            id: self.id.clone(),
            index,
        }
    }

    /// Tell this row from the others by what the widget that builds it knows, such as the
    /// position of an option before filtering. An ID or key from the application comes first.
    pub(crate) fn identified_by(mut self, source: impl std::hash::Hash) -> Self {
        self.source = Some(super::item_ids::identity_hash(source));
        self
    }

    /// What makes this the same item wherever it is, or `None` if only its position does.
    pub(crate) fn identity(&self) -> Option<u64> {
        use super::item_ids::identity_hash;
        match (&self.id, &self.key, self.source) {
            (Some(id), _, _) => Some(identity_hash((0u8, id))),
            (_, Some(key), _) => Some(identity_hash((1u8, key))),
            (_, _, Some(source)) => Some(identity_hash((2u8, source))),
            _ => None,
        }
    }

    pub(crate) fn shows_symbol(&self, selected: bool) -> bool {
        self.is_selectable()
            || selected
            || self.semantic.as_ref().is_some_and(|s| s.checked.is_some())
    }

    /// Mark this row as disabled. Disabled rows cannot be selected or activated, while keeping
    /// normal row padding and gutter alignment.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Mark this row as active.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Whether this row is keyboard/mouse selectable.
    pub fn is_selectable(&self) -> bool {
        matches!(self.role, ListItemRole::Normal) && !self.disabled
    }

    /// Whether this row is disabled.
    pub fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Whether this row is active.
    pub fn is_active(&self) -> bool {
        self.active
    }

    /// Returns the concatenated plain text content.
    pub fn plain_content(&self) -> String {
        let mut s = String::new();
        for span in &self.spans {
            s.push_str(&span.content);
        }
        for line in &self.extra_lines {
            s.push('\n');
            for span in &line.spans {
                s.push_str(&span.content);
            }
        }
        s
    }

    pub(crate) fn line_count(&self) -> usize {
        match self.content {
            Some(_) => self.content_height as usize,
            None => 1 + self.extra_lines.len(),
        }
    }
}

impl From<&'static str> for ListItemLine {
    fn from(value: &'static str) -> Self {
        Self::new(value)
    }
}

impl From<String> for ListItemLine {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<Arc<str>> for ListItemLine {
    fn from(value: Arc<str>) -> Self {
        Self::new(value)
    }
}

impl From<&'static str> for ListItem {
    fn from(value: &'static str) -> Self {
        Self::new(value)
    }
}

impl ListItem {
    pub(crate) fn has_wrap_markers(&self) -> bool {
        self.primary_wrap_label
            || self.primary_wrap_description
            || self
                .extra_lines
                .iter()
                .any(|line| line.wrap_label || line.wrap_description)
    }

    pub(crate) fn has_animated_spinner(&self) -> bool {
        let animated = |spinner: &Option<ListItemSpinnerSlot>| {
            spinner.as_ref().is_some_and(|spinner| spinner.animated())
        };
        self.status
            .as_ref()
            .is_some_and(|status| status.has_animated_spinner())
            || self
                .gutter
                .as_ref()
                .is_some_and(|gutter| gutter.has_animated_spinner())
            || animated(&self.description_spinner)
            || animated(&self.label_spinner)
            || self
                .extra_lines
                .iter()
                .any(|line| animated(&line.description_spinner) || animated(&line.label_spinner))
    }
}

impl From<String> for ListItem {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}

impl From<Arc<str>> for ListItem {
    fn from(value: Arc<str>) -> Self {
        Self::new(value)
    }
}

pub(crate) fn reserved_symbol_width_for_items(
    items: &(impl ListRows + ?Sized),
    symbol_column: bool,
    active_symbol_position: ListSymbolPosition,
    active_symbol: Option<&str>,
    selection_symbol: Option<&str>,
    unselected_symbol: Option<&str>,
) -> u16 {
    if !symbol_column {
        return 0;
    }

    let status_width = items
        .iter_from(if items.facts().status { 0 } else { items.len() })
        .filter(|item| item.is_selectable())
        .filter_map(|item| item.status.as_ref())
        .map(ListItemStatus::width)
        .max()
        .unwrap_or(0) as usize;

    selection_symbol
        .map(UnicodeWidthStr::width)
        .unwrap_or(0)
        .max(
            if matches!(active_symbol_position, ListSymbolPosition::Left) {
                active_symbol.map(UnicodeWidthStr::width).unwrap_or(0)
            } else {
                0
            },
        )
        .max(unselected_symbol.map(UnicodeWidthStr::width).unwrap_or(0))
        .max(status_width)
        .min(u16::MAX as usize) as u16
}

pub(crate) struct ListSymbolWidthCtx<'a> {
    pub active_symbol_position: ListSymbolPosition,
    pub active_symbol: Option<&'a str>,
    pub selection_symbol: Option<&'a str>,
    pub unselected_symbol: Option<&'a str>,
}

pub(crate) fn item_symbol_width_for_reserved(
    reserved: u16,
    item: &ListItem,
    is_selected: bool,
    ctx: ListSymbolWidthCtx<'_>,
) -> u16 {
    let ListSymbolWidthCtx {
        active_symbol_position,
        active_symbol,
        selection_symbol,
        unselected_symbol,
    } = ctx;
    if reserved == 0 || !item.shows_symbol(is_selected) {
        return 0;
    }

    if matches!(active_symbol_position, ListSymbolPosition::Left)
        && item.is_active()
        && let Some(symbol) = active_symbol
    {
        return UnicodeWidthStr::width(symbol).min(u16::MAX as usize) as u16;
    }

    if item.status.is_some() {
        return reserved;
    }

    if is_selected {
        return selection_symbol
            .map(|symbol| UnicodeWidthStr::width(symbol).min(u16::MAX as usize) as u16)
            .unwrap_or(reserved);
    }

    unselected_symbol
        .map(|symbol| UnicodeWidthStr::width(symbol).min(u16::MAX as usize) as u16)
        .unwrap_or(reserved)
}

pub(crate) fn item_active_right_symbol_width(list: &List, item: &ListItem) -> u16 {
    if matches!(list.active_symbol_position, ListSymbolPosition::Right)
        && item.is_active()
        && let Some(symbol) = list.active_symbol.as_deref()
    {
        UnicodeWidthStr::width(symbol).min(u16::MAX as usize) as u16
    } else {
        0
    }
}

/// Width of the trailing selection symbol for a given row.
///
/// Returns 0 unless the row is the selected, selectable row and a
/// `selection_symbol_right` is configured. A right-positioned `active_symbol`
/// occupies the same trailing slot and takes priority, so this returns 0 when
/// that symbol applies to the row to avoid double-reserving width.
pub(crate) fn item_selection_right_symbol_width(
    list: &List,
    item: &ListItem,
    is_selected: bool,
) -> u16 {
    if is_selected
        && item.shows_symbol(is_selected)
        && item_active_right_symbol_width(list, item) == 0
        && let Some(symbol) = list.selection_symbol_right.as_deref()
    {
        UnicodeWidthStr::width(symbol).min(u16::MAX as usize) as u16
    } else {
        0
    }
}

pub(crate) fn item_uses_gutter(item: &ListItem, gutter_for_non_selectable: bool) -> bool {
    item.is_selectable() || item.disabled || gutter_for_non_selectable
}

pub(crate) fn reserved_gutter_width_for_items(
    items: &(impl ListRows + ?Sized),
    gutter_gap: u16,
    gutter_for_non_selectable: bool,
) -> u16 {
    let width = items
        .iter_from(if items.facts().gutter { 0 } else { items.len() })
        .filter(|item| item_uses_gutter(item, gutter_for_non_selectable))
        .filter_map(|item| item.gutter.as_ref())
        .map(ListItemGutter::width)
        .max()
        .unwrap_or(0);
    if width > 0 {
        width.saturating_add(gutter_gap)
    } else {
        0
    }
}

/// Shared by every row in one measurement or wrapping pass. Derive these
/// widths from the current items once, including rows outside the viewport.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ListColumns {
    pub symbol: u16,
    pub gutter: u16,
    pub numbered_prefix: u16,
}

struct ListLeadingMetrics {
    pub symbol_width: u16,
    pub gutter_width: u16,
    pub active_right_symbol_width: u16,
    pub selection_right_symbol_width: u16,
    pub prefix_width: usize,
    pub extra_line_indent: u16,
}

impl ListColumns {
    fn new(list: &List) -> Self {
        if let Some(row) = list.composed_row {
            return row.columns;
        }
        Self {
            symbol: reserved_symbol_width_for_items(
                &list.items,
                list.symbol_column,
                list.active_symbol_position,
                list.active_symbol.as_deref(),
                list.selection_symbol.as_deref(),
                list.unselected_symbol.as_deref(),
            ),
            gutter: reserved_gutter_width_for_items(
                &list.items,
                list.gutter_gap,
                list.gutter_for_non_selectable,
            ),
            numbered_prefix: max_numbered_prefix_width_for_items(&list.items),
        }
    }

    fn leading_metrics(
        &self,
        list: &List,
        item: &ListItem,
        is_selected: bool,
    ) -> ListLeadingMetrics {
        ListLeadingMetrics {
            symbol_width: item_symbol_width_for_reserved(
                self.symbol,
                item,
                is_selected,
                ListSymbolWidthCtx {
                    active_symbol_position: list.active_symbol_position,
                    active_symbol: list.active_symbol.as_deref(),
                    selection_symbol: list.selection_symbol.as_deref(),
                    unselected_symbol: list.unselected_symbol.as_deref(),
                },
            ),
            gutter_width: if item_uses_gutter(item, list.gutter_for_non_selectable) {
                self.gutter
            } else {
                0
            },
            active_right_symbol_width: item_active_right_symbol_width(list, item),
            selection_right_symbol_width: item_selection_right_symbol_width(
                list,
                item,
                is_selected,
            ),
            prefix_width: match item.prefix_kind {
                ListItemPrefixKind::Numbered(_) => usize::from(self.numbered_prefix),
                ListItemPrefixKind::Plain => {
                    item.prefix.as_deref().map_or(0, UnicodeWidthStr::width)
                }
            },
            extra_line_indent: effective_extra_line_indent_for_width(item, self.numbered_prefix),
        }
    }
}

pub(crate) fn max_numbered_prefix_width_for_items(items: &(impl ListRows + ?Sized)) -> u16 {
    // Decimal digits and the trailing ". " each take one cell.
    items
        .iter_from(if items.facts().numbered {
            0
        } else {
            items.len()
        })
        .filter_map(|item| match item.prefix_kind {
            ListItemPrefixKind::Numbered(n) => Some(n),
            ListItemPrefixKind::Plain => None,
        })
        .max()
        .map_or(0, |n| n.max(1).ilog10() as u16 + 3)
}

pub(crate) fn effective_prefix_for_width<'a>(
    item: &'a ListItem,
    numbered_prefix_width: u16,
) -> Option<std::borrow::Cow<'a, str>> {
    match (&item.prefix, &item.prefix_kind) {
        (Some(prefix), ListItemPrefixKind::Numbered(_)) => {
            let target_width = usize::from(numbered_prefix_width);
            if target_width > prefix.len() {
                Some(std::borrow::Cow::Owned(format!("{prefix:>target_width$}")))
            } else {
                Some(std::borrow::Cow::Borrowed(prefix.as_ref()))
            }
        }
        (Some(prefix), ListItemPrefixKind::Plain) => {
            Some(std::borrow::Cow::Borrowed(prefix.as_ref()))
        }
        (None, _) => None,
    }
}

pub(crate) fn effective_extra_line_indent_for_width(
    item: &ListItem,
    numbered_prefix_width: u16,
) -> u16 {
    match item.prefix_kind {
        ListItemPrefixKind::Numbered(_) => {
            numbered_prefix_width.saturating_add(item.label_prefix_width)
        }
        ListItemPrefixKind::Plain => item.extra_line_indent,
    }
}

/// The outer composed row owns interaction. Its inner one-item list only
/// measures and paints, using the whole list's column widths and focus state.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ComposedTextRow {
    pub columns: ListColumns,
    pub focused: bool,
    pub hovered: bool,
}

/// A vertically scrolling list.
#[derive(Clone, PartialEq)]
pub struct List {
    pub(crate) dispatch: &'static node::ListDispatch,
    composed_row: Option<ComposedTextRow>,
    identity: super::choice::IdControl,
    /// The owner already reported duplicate item IDs.
    pub(crate) ids_checked: bool,
    pub(crate) exact_selection: bool,
    on_select_id: Option<Callback<super::ChoiceEvent>>,
    on_activate_id: Option<Callback<super::ChoiceEvent>>,
    on_ctrl_activate_id: Option<Callback<super::ChoiceEvent>>,
    on_context_menu_id: Option<Callback<(super::ChoiceEvent, MouseEvent)>>,
    pub(crate) items: ListItems,
    pub(crate) selected: Option<usize>,
    pub(crate) scroll_keys: ScrollKeymap,
    pub(crate) scroll_wheel: bool,
    pub(crate) style: Style,
    pub(crate) hover_style: StyleSlot,
    pub(crate) item_hover_style: StyleSlot,
    pub(crate) active_style: StyleSlot,
    pub(crate) selection_style: StyleSlot,
    pub(crate) unfocused_selection_style: StyleSlot,
    pub(crate) active_symbol: Option<Arc<str>>,
    pub(crate) active_symbol_position: ListSymbolPosition,
    pub(crate) active_symbol_style: Option<Style>,
    pub(crate) selection_symbol: Option<Arc<str>>,
    pub(crate) selection_symbol_right: Option<Arc<str>>,
    pub(crate) selection_symbol_style: Option<Style>,
    pub(crate) unfocused_selection_symbol_style: Option<Style>,
    pub(crate) unselected_symbol: Option<Arc<str>>,
    pub(crate) symbol_column: bool,
    pub(crate) gutter_gap: u16,
    pub(crate) gutter_for_non_selectable: bool,
    pub(crate) selection_full_width: bool,
    pub(crate) item_horizontal_padding: Padding,
    pub(crate) header_horizontal_padding: Padding,
    pub(crate) border: bool,
    pub(crate) border_style: BorderStyle,
    pub(crate) border_color: ListBorderColor,
    // A composite that keeps its input focused can page by the actual clipped height.
    pub(crate) viewport_rows: Option<Rc<Cell<usize>>>,
    pub(crate) title: Option<Arc<str>>,
    pub(crate) title_style: Style,
    pub(crate) padding: Padding,
    pub(crate) scrollbar: bool,
    pub(crate) scrollbar_config: ScrollbarConfig,
    pub(crate) width: Length,
    pub(crate) height: Length,
    pub(crate) on_select: Option<Callback<ListEvent>>,
    pub(crate) on_item_click: Option<Callback<ListEvent>>,
    pub(crate) on_activate: Option<Callback<ListEvent>>,
    pub(crate) on_ctrl_activate: Option<Callback<ListEvent>>,
    pub(crate) on_context_menu: Option<Callback<(ListEvent, MouseEvent)>>,
    pub(crate) host_drag: Option<crate::dnd::HostDragItems>,
    pub(crate) on_click: Option<Callback<MouseEvent>>,
    pub(crate) activate_on_click: bool,
    pub(crate) on_scroll_to: Option<Callback<usize>>,
    pub(crate) on_key: Option<KeyHandler>,
    pub(crate) disabled: bool,
    pub(crate) disabled_style: Style,
    pub(crate) focusable: bool,
    pub(crate) tab_stop: bool,
    pub(crate) on_focus: Option<Callback<()>>,
    pub(crate) on_blur: Option<Callback<()>>,
    pub(crate) on_hover: Option<Callback<ListHoverEvent>>,
    pub(crate) show_scroll_indicators: bool,
    pub(crate) scroll_indicator_style: Style,
    pub(crate) empty_text: Option<Arc<str>>,
    pub(crate) empty_text_style: Style,
    pub(crate) empty_text_padding: Padding,
    pub(crate) force_scroll_to_selected: bool,
    pub(crate) navigation_wrap: bool,
}

impl Default for List {
    fn default() -> Self {
        Self {
            dispatch: &node::LIST_DISPATCH,
            composed_row: None,
            items: ListItems::default(),
            identity: Default::default(),
            ids_checked: false,
            exact_selection: false,
            on_select_id: None,
            on_activate_id: None,
            on_ctrl_activate_id: None,
            on_context_menu_id: None,
            selected: Some(0),
            scroll_keys: ScrollKeymap::default(),
            scroll_wheel: true,
            style: Style::default(),
            hover_style: StyleSlot::Inherit,
            item_hover_style: StyleSlot::Inherit,
            active_style: StyleSlot::Inherit,
            selection_style: StyleSlot::Inherit,
            unfocused_selection_style: StyleSlot::Inherit,
            active_symbol: None,
            active_symbol_position: ListSymbolPosition::Left,
            active_symbol_style: None,
            selection_symbol: None,
            selection_symbol_right: None,
            selection_symbol_style: None,
            unfocused_selection_symbol_style: None,
            unselected_symbol: None,
            symbol_column: true,
            gutter_gap: 0,
            gutter_for_non_selectable: false,
            selection_full_width: false,
            item_horizontal_padding: Padding::default(),
            header_horizontal_padding: Padding::default(),
            border: false,
            border_style: BorderStyle::Plain,
            border_color: ListBorderColor::Text,
            viewport_rows: None,
            title: None,
            title_style: Style::default(),
            padding: Padding::default(),
            scrollbar: false,
            scrollbar_config: ScrollbarConfig::default(),
            width: Length::Flex(1),
            height: Length::Flex(1),
            on_select: None,
            on_item_click: None,
            on_activate: None,
            on_ctrl_activate: None,
            on_context_menu: None,
            host_drag: None,
            on_click: None,
            activate_on_click: true,
            on_scroll_to: None,
            on_key: None,
            disabled: false,
            disabled_style: Style::default(),
            focusable: true,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            on_hover: None,
            show_scroll_indicators: false,
            scroll_indicator_style: Style::default(),
            empty_text: None,
            empty_text_style: Style::default(),
            empty_text_padding: Padding::default(),
            force_scroll_to_selected: false,
            navigation_wrap: false,
        }
    }
}

impl List {
    /// Create an empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace list items.
    pub fn items<I>(mut self, items: I) -> Self
    where
        I: IntoIterator<Item = ListItem>,
    {
        self.items = items.into_iter().collect();
        self
    }

    /// Add an item.
    ///
    /// Note: This clones the internal Arc if it's shared, which might be expensive.
    /// For bulk updates, use `items()`.
    pub fn item(mut self, item: impl Into<ListItem>) -> Self {
        let mut items = self.items.to_vec();
        items.push(item.into());
        self.items = items.into_iter().collect();
        self
    }

    /// Set items from a shared slice.
    ///
    /// This is efficient for avoiding allocations when the list items don't change often.
    pub fn items_rc(mut self, items: Rc<[ListItem]>) -> Self {
        self.items = items.into();
        self
    }

    pub(crate) fn shared_items(mut self, items: ListItems) -> Self {
        self.items = items;
        self
    }

    /// Set selected item index.
    ///
    /// Pass `None` for no current row (no selection highlight). Bare integers
    /// still work via `From<T> for Option<T>` (`list.selected(0)`).
    pub fn selected(mut self, selected: impl Into<Option<usize>>) -> Self {
        self.identity.index_set = true;
        self.selected = selected.into();
        self
    }

    /// Control by ID, including an explicit empty selection. Overrides `selected`.
    pub fn selected_id(mut self, id: impl Into<Option<crate::ItemId>>) -> Self {
        self.identity.by_id = Some(id.into());
        self
    }

    /// Report the ID and current index alongside any `on_select` callback.
    pub fn on_select_id(mut self, cb: Callback<super::ChoiceEvent>) -> Self {
        self.on_select_id = Some(cb);
        self
    }

    /// Report the ID and current index alongside any `on_activate` callback.
    pub fn on_activate_id(mut self, cb: Callback<super::ChoiceEvent>) -> Self {
        self.on_activate_id = Some(cb);
        self
    }

    pub(crate) fn resolved_selection(&self, items: &(impl ListRows + ?Sized)) -> Option<usize> {
        let index = self.selected?;
        if self.exact_selection {
            return items
                .get(index)
                .filter(|item| item.role == ListItemRole::Normal)
                .map(|_| index);
        }
        Self::nearest_selectable_index(items, index)
    }

    /// Force scroll to make the selected item visible on next render.
    ///
    /// Use this when you want the list to jump directly to the selected item,
    /// bypassing the smart scroll logic that normally preserves scroll position.
    /// This is useful for auto-follow scenarios where you always want to show
    /// the latest item.
    pub fn force_scroll_to_selected(mut self, force: bool) -> Self {
        self.force_scroll_to_selected = force;
        self
    }

    /// Configure which keys move the selection.
    pub fn scroll_keys(mut self, keys: ScrollKeymap) -> Self {
        self.scroll_keys = keys;
        self
    }

    /// Control whether Up/Down wrap at the first and last selectable rows.
    ///
    /// Off by default, so a focused list stops at the ends. [`SearchPalette`](super::SearchPalette)
    /// turns this on so a short choice list loops.
    pub fn navigation_wrap(mut self, wrap: bool) -> Self {
        self.navigation_wrap = wrap;
        self
    }

    /// Enable mouse wheel selection changes.
    pub fn scroll_wheel(mut self, enabled: bool) -> Self {
        self.scroll_wheel = enabled;
        self
    }

    /// Set base style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set style when list is hovered.
    pub fn hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the theme hover style with this partial overlay.
    pub fn extend_hover_style(mut self, style: Style) -> Self {
        self.hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme hover style.
    pub fn inherit_hover_style(mut self) -> Self {
        self.hover_style = StyleSlot::Inherit;
        self
    }

    /// Set hover style slot directly for composite forwarding.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Set style for hovered items.
    pub fn item_hover_style(mut self, style: Style) -> Self {
        self.item_hover_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the theme item-hover style with this partial overlay.
    pub fn extend_item_hover_style(mut self, style: Style) -> Self {
        self.item_hover_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme item-hover style.
    pub fn inherit_item_hover_style(mut self) -> Self {
        self.item_hover_style = StyleSlot::Inherit;
        self
    }

    /// Set item-hover style slot directly for composite forwarding.
    pub fn item_hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.item_hover_style = slot;
        self
    }

    /// Set style for active rows.
    pub fn active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the theme active style with this partial overlay.
    pub fn extend_active_style(mut self, style: Style) -> Self {
        self.active_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme active-row style.
    pub fn inherit_active_style(mut self) -> Self {
        self.active_style = StyleSlot::Inherit;
        self
    }

    /// Set active style slot directly for composite forwarding.
    pub fn active_style_slot(mut self, slot: StyleSlot) -> Self {
        self.active_style = slot;
        self
    }

    /// Set selected item style.
    pub fn selection_style(mut self, style: Style) -> Self {
        self.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the theme selection style with this partial overlay.
    pub fn extend_selection_style(mut self, style: Style) -> Self {
        self.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme selection style.
    pub fn inherit_selection_style(mut self) -> Self {
        self.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set selection style slot directly for composite forwarding.
    pub fn selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.selection_style = slot;
        self
    }

    /// Set selected item style while the list is not focused.
    ///
    /// When unset, [`Self::selection_style`] is used regardless of focus state.
    pub fn unfocused_selection_style(mut self, style: Style) -> Self {
        self.unfocused_selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the theme unfocused-selection style with this partial overlay.
    pub fn extend_unfocused_selection_style(mut self, style: Style) -> Self {
        self.unfocused_selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme unfocused-selection style.
    pub fn inherit_unfocused_selection_style(mut self) -> Self {
        self.unfocused_selection_style = StyleSlot::Inherit;
        self
    }

    /// Set unfocused-selection style slot directly for composite forwarding.
    pub fn unfocused_selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.unfocused_selection_style = slot;
        self
    }

    /// Set the symbol shown on the selected (active_index) item.
    ///
    /// Symbols are shown with a consistent left-aligned prefix column whose width
    /// is the maximum of `selection_symbol`, `unselected_symbol`, and `active_symbol`
    /// when `active_symbol_position` is [`ListSymbolPosition::Left`].
    ///
    /// Symbol rendering priority per row:
    /// 1. `active_symbol` - shown whenever the item is active (overrides highlight).
    /// 2. `selection_symbol` - shown for the selected item when not active.
    /// 3. `unselected_symbol` - shown for all other rows.
    /// 4. Spaces - auto-padding to the reserved column width when no symbol matches.
    pub fn selection_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.selection_symbol = symbol.map(Into::into);
        self
    }

    /// Set a trailing symbol rendered immediately after the selected row's
    /// label content.
    ///
    /// This mirrors [`Self::selection_symbol`] (the leading symbol) on the right
    /// side, enabling "pill"/capsule selection styles: pair a left cap (e.g.
    /// `""`) via `selection_symbol` with a right cap (e.g. `""`) here, and
    /// Color both with [`Self::selection_symbol_style`] so their foreground
    /// equals the selection background. That foreground is a fill, not text, so
    /// it is not WCAG-adjusted against the row body unless the symbol style sets
    /// its own `contrast_policy`. On the selected row the caps consume
    /// [`Self::item_horizontal_padding`], so unselected rows keep their inset
    /// while the highlight's caps sit in those cells. Combine with
    /// `selection_full_width(false)` so the highlight hugs the label and the
    /// caps sit on the surrounding background.
    ///
    /// The trailing symbol shares [`Self::selection_symbol_style`] /
    /// [`Self::unfocused_selection_symbol_style`] with the leading symbol — both
    /// caps of a pill are the same color by definition. It renders only on the
    /// selected row's symbol line, in the same position as a right-positioned
    /// [`Self::active_symbol`]; when a row is both selected and shows a
    /// right-positioned active symbol, the active symbol takes priority.
    pub fn selection_symbol_right(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.selection_symbol_right = symbol.map(Into::into);
        self
    }

    /// Set the symbol shown on active rows.
    ///
    /// When `active_symbol_position` is [`ListSymbolPosition::Left`], `active_symbol`
    /// takes priority over `selection_symbol`, even when the item is both active and
    /// selected. When set to [`ListSymbolPosition::Right`], the active symbol is rendered
    /// immediately after the label content instead.
    pub fn active_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.active_symbol = symbol.map(Into::into);
        self
    }

    /// Set where the active symbol is rendered.
    pub fn active_symbol_position(mut self, position: ListSymbolPosition) -> Self {
        self.active_symbol_position = position;
        self
    }

    /// Set style for the active symbol.
    ///
    /// If not set, it defaults to the computed row style.
    pub fn active_symbol_style(mut self, style: Style) -> Self {
        self.active_symbol_style = Some(style);
        self
    }

    /// Set style for the highlight symbol.
    ///
    /// If not set, it defaults to the computed row style (with `selection_style` applied).
    /// An explicit style is treated as a fill (pill caps): contrast stays off unless
    /// the style sets its own `contrast_policy`.
    pub fn selection_symbol_style(mut self, style: Style) -> Self {
        self.selection_symbol_style = Some(style);
        self
    }

    /// Set selected item symbol style while the list is not focused.
    ///
    /// When unset, [`Self::selection_symbol_style`] is used regardless of focus state.
    pub fn unfocused_selection_symbol_style(mut self, style: Style) -> Self {
        self.unfocused_selection_symbol_style = Some(style);
        self
    }

    /// Set the symbol shown for rows that are neither selected nor active.
    ///
    /// When not set, non-selected rows are padded with spaces equal to the
    /// reserved prefix column width (the max of all three symbol widths), keeping
    /// all content aligned. To remove all left padding set this to `Some("")`.
    pub fn unselected_symbol(mut self, symbol: Option<impl Into<Arc<str>>>) -> Self {
        self.unselected_symbol = symbol.map(Into::into);
        self
    }

    /// Set whether the left symbol/status column is enabled.
    ///
    /// This does not affect right-positioned active symbols.
    pub fn symbol_column(mut self, enabled: bool) -> Self {
        self.symbol_column = enabled;
        self
    }

    /// Set the explicit gap after the widest item gutter.
    pub fn gutter_gap(mut self, gap: u16) -> Self {
        self.gutter_gap = gap;
        self
    }

    /// Set whether non-selectable rows reserve the gutter column.
    pub fn gutter_for_non_selectable(mut self, enabled: bool) -> Self {
        self.gutter_for_non_selectable = enabled;
        self
    }

    /// Set whether the highlight should span the full width of the list.
    pub fn selection_full_width(mut self, full_width: bool) -> Self {
        self.selection_full_width = full_width;
        self
    }

    /// Set row padding for normal rows.
    ///
    /// Only left/right are used by the renderer; top/bottom are ignored.
    pub fn item_horizontal_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.item_horizontal_padding = padding.into();
        self
    }

    /// Set row padding for header rows.
    ///
    /// Only left/right are used by the renderer; top/bottom are ignored.
    pub fn header_horizontal_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.header_horizontal_padding = padding.into();
        self
    }

    /// Draw a border.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set border style.
    pub fn border_style(mut self, border_style: BorderStyle) -> Self {
        self.border_style = border_style;
        self
    }

    /// Set the title (only visible when `border` is true).
    pub fn title(mut self, title: impl Into<Arc<str>>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// Set title style.
    pub fn title_style(mut self, style: Style) -> Self {
        self.title_style = style;
        self
    }

    /// Set padding.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Draw a vertical scrollbar.
    pub fn scrollbar(mut self, scrollbar: bool) -> Self {
        self.scrollbar = scrollbar;
        self
    }

    /// Set scrollbar configuration.
    pub fn scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.scrollbar_config = config;
        self
    }

    /// Override requested width.
    pub fn width(mut self, width: Length) -> Self {
        self.width = width;
        self
    }

    /// Override requested height.
    pub fn height(mut self, height: Length) -> Self {
        self.height = height;
        self
    }

    /// Callback fired when selection changes (keyboard or mouse).
    pub fn on_select(mut self, cb: Callback<ListEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Callback fired when a row is clicked with the mouse.
    pub fn on_item_click(mut self, cb: Callback<ListEvent>) -> Self {
        self.on_item_click = Some(cb);
        self
    }

    /// Activate an entry with Ctrl+click or Ctrl+Enter, separately from normal activation.
    ///
    /// When set, these gestures invoke this callback instead of `on_activate`. Ordinary
    /// selection callbacks still run for pointer selection.
    pub fn on_ctrl_activate(mut self, cb: Callback<ListEvent>) -> Self {
        self.on_ctrl_activate = Some(cb);
        self
    }

    /// Report the ID and current index for Ctrl+click or Ctrl+Enter alongside
    /// any `on_ctrl_activate` callback. Replaces ordinary activation.
    pub fn on_ctrl_activate_id(mut self, cb: Callback<super::ChoiceEvent>) -> Self {
        self.on_ctrl_activate_id = Some(cb);
        self
    }

    /// Handle a right-button press on a selectable row without selecting or activating it.
    /// The event includes the item index and pointer coordinates in terminal content space.
    /// Borders, scroll indicators, blank rows and scrollbar tracks do not emit a row event.
    pub fn on_context_menu(mut self, cb: Callback<(ListEvent, MouseEvent)>) -> Self {
        self.on_context_menu = Some(cb);
        self
    }

    /// Report the right-clicked row's ID, index and pointer event without changing selection.
    /// Runs alongside any `on_context_menu` callback.
    pub fn on_context_menu_id(mut self, cb: Callback<(super::ChoiceEvent, MouseEvent)>) -> Self {
        self.on_context_menu_id = Some(cb);
        self
    }

    /// Let the user drag items out of the app, to other applications.
    ///
    /// When a drag begins on a selectable item, in a host terminal that supports drag and drop
    /// (see [`crate::dnd`]), `items` decides by the item's index what it offers. Borders, scroll
    /// indicators and blank rows offer nothing.
    pub fn host_drag(mut self, items: crate::dnd::HostDragItems) -> Self {
        self.host_drag = Some(items);
        self
    }

    /// Callback fired on activation (Enter).
    pub fn on_activate(mut self, cb: Callback<ListEvent>) -> Self {
        self.on_activate = Some(cb);
        self
    }

    /// Control whether clicking an item emits `on_activate`.
    pub fn activate_on_click(mut self, activate: bool) -> Self {
        self.activate_on_click = activate;
        self
    }

    /// Set on-click handler.
    pub fn on_click(mut self, cb: Callback<MouseEvent>) -> Self {
        self.on_click = Some(cb);
        self
    }

    /// Set on-scroll-to handler.
    pub fn on_scroll_to(mut self, cb: Callback<usize>) -> Self {
        self.on_scroll_to = Some(cb);
        self
    }

    /// Set on-key handler.
    pub fn on_key(mut self, handler: KeyHandler) -> Self {
        self.on_key = Some(handler);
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

    /// Control whether the node is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the list participates in Tab / Shift+Tab traversal.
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

    /// Report the pointer entering and leaving each row, including headers and other
    /// non-selectable rows.
    ///
    /// A move between rows reports the old row leaving before the new one entering.
    pub fn on_hover(mut self, cb: Callback<ListHoverEvent>) -> Self {
        self.on_hover = Some(cb);
        self
    }

    /// Enable "N more" scroll indicators when items are hidden.
    pub fn show_scroll_indicators(mut self, show: bool) -> Self {
        self.show_scroll_indicators = show;
        self
    }

    /// Set style for scroll indicators.
    pub fn scroll_indicator_style(mut self, style: Style) -> Self {
        self.scroll_indicator_style = style;
        self
    }

    /// Set text to display when the list is empty.
    pub fn empty_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.empty_text = Some(text.into());
        self
    }

    /// Set style for empty text.
    pub fn empty_text_style(mut self, style: Style) -> Self {
        self.empty_text_style = style;
        self
    }

    /// Set an extra inset around empty-state text.
    ///
    /// Empty copy is prose rather than a row. Row padding, gutters, and selection caps do not
    /// apply when there are no items, so this insets the placeholder independently. Combined
    /// with [`Self::item_horizontal_padding`]. Defaults to none.
    pub fn empty_text_padding(mut self, padding: impl Into<Padding>) -> Self {
        self.empty_text_padding = padding.into();
        self
    }

    pub(crate) fn first_selectable_index(items: &(impl ListRows + ?Sized)) -> Option<usize> {
        items.iter_from(0).position(ListItem::is_selectable)
    }

    pub(crate) fn last_selectable_index(items: &(impl ListRows + ?Sized)) -> Option<usize> {
        Self::selectable_at_or_before(items, items.len())
    }

    pub(crate) fn is_selectable_index(items: &(impl ListRows + ?Sized), index: usize) -> bool {
        items.get(index).is_some_and(ListItem::is_selectable)
    }

    pub(crate) fn selectable_at_or_after(
        items: &(impl ListRows + ?Sized),
        start: usize,
    ) -> Option<usize> {
        if items.is_empty() {
            return None;
        }

        let from = start.min(items.len().saturating_sub(1));
        items
            .iter_from(from)
            .position(ListItem::is_selectable)
            .map(|offset| from + offset)
    }

    pub(crate) fn selectable_at_or_before(
        items: &(impl ListRows + ?Sized),
        start: usize,
    ) -> Option<usize> {
        if items.is_empty() {
            return None;
        }

        let to = start.min(items.len().saturating_sub(1));
        (0..=to)
            .rev()
            .find(|&index| Self::is_selectable_index(items, index))
    }

    pub(crate) fn nearest_selectable_index(
        items: &(impl ListRows + ?Sized),
        preferred: usize,
    ) -> Option<usize> {
        if items.is_empty() {
            return None;
        }

        let preferred = preferred.min(items.len().saturating_sub(1));
        if Self::is_selectable_index(items, preferred) {
            return Some(preferred);
        }

        let before = Self::selectable_at_or_before(items, preferred);
        let after = Self::selectable_at_or_after(items, preferred);

        match (before, after) {
            (Some(left), Some(right)) => {
                if preferred.abs_diff(right) <= preferred.abs_diff(left) {
                    Some(right)
                } else {
                    Some(left)
                }
            }
            (Some(left), None) => Some(left),
            (None, Some(right)) => Some(right),
            (None, None) => None,
        }
    }

    pub(crate) fn selection_for_action(
        selected: usize,
        items: &(impl ListRows + ?Sized),
        action: ScrollAction,
        wrap: bool,
    ) -> Option<usize> {
        let len = items.len();
        if len == 0 {
            return None;
        }

        // ID control can retain a disabled value. Start on its actual row,
        // so the first arrow never overshoots the adjacent enabled option.
        if items.get(selected).is_some_and(ListItem::is_disabled) {
            match action {
                ScrollAction::LineUp(n) => {
                    let before = Self::selectable_at_or_before(items, selected)
                        .or_else(|| wrap.then(|| Self::last_selectable_index(items)).flatten())?;
                    return Self::step_rows(before, items, -(n.saturating_sub(1) as isize), wrap);
                }
                ScrollAction::LineDown(n) => {
                    let after = Self::selectable_at_or_after(items, selected)
                        .or_else(|| wrap.then(|| Self::first_selectable_index(items)).flatten())?;
                    return Self::step_rows(after, items, n.saturating_sub(1) as isize, wrap);
                }
                _ => {}
            }
        }
        let selected = Self::nearest_selectable_index(items, selected)?;

        match action {
            ScrollAction::LineUp(lines) => {
                Self::step_rows(selected, items, -(lines as isize), wrap)
            }
            ScrollAction::LineDown(lines) => Self::step_rows(selected, items, lines as isize, wrap),
            ScrollAction::LineLeft(_) | ScrollAction::LineRight(_) => None,
            ScrollAction::Home => Self::first_selectable_index(items),
            ScrollAction::End => Self::last_selectable_index(items),
        }
    }

    /// Next dense index after moving `delta` rows.
    ///
    /// `wrap` loops at the ends; otherwise the index stops at `0` and `len - 1`.
    pub fn step_index(selected: usize, len: usize, delta: isize, wrap: bool) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let last = len.saturating_sub(1);
        let selected = selected.min(last);
        if wrap {
            Some(
                (selected as isize)
                    .saturating_add(delta)
                    .rem_euclid(len as isize) as usize,
            )
        } else {
            Some(selected.saturating_add_signed(delta).min(last))
        }
    }

    /// Next matching row after moving `delta` matching steps.
    ///
    /// `matches[i]` is `true` when row `i` can be selected. Use this when the caller
    /// intercepts keys and does not have [`ListItem`]s. [`SearchPalette`](super::SearchPalette)
    /// uses [`Self::step_index`] for dense result lists; grouped lists should pass the
    /// selectable mask here.
    pub fn step_matching(
        matches: &[bool],
        selected: usize,
        delta: isize,
        wrap: bool,
    ) -> Option<usize> {
        let rows: Vec<usize> = matches
            .iter()
            .enumerate()
            .filter_map(|(index, selectable)| selectable.then_some(index))
            .collect();
        Self::step_among(&rows, selected, delta, wrap)
    }

    /// Next selectable row after moving `delta` selectable steps, skipping headers
    /// and spacers.
    pub fn step_selectable(
        selected: usize,
        items: &[ListItem],
        delta: isize,
        wrap: bool,
    ) -> Option<usize> {
        Self::step_rows(selected, items, delta, wrap)
    }

    /// Walk outward from the selection, so a step costs the rows it passes.
    fn step_rows(
        selected: usize,
        items: &(impl ListRows + ?Sized),
        delta: isize,
        wrap: bool,
    ) -> Option<usize> {
        let mut at = if Self::is_selectable_index(items, selected) {
            selected
        } else {
            Self::first_selectable_index(items)?
        };
        let origin = at;
        let mut left = delta.unsigned_abs();
        let mut steps = 0;
        while left > 0 {
            let next = if delta > 0 {
                (at + 1 < items.len())
                    .then(|| Self::selectable_at_or_after(items, at + 1))
                    .flatten()
                    .or_else(|| wrap.then(|| Self::first_selectable_index(items)).flatten())
            } else {
                at.checked_sub(1)
                    .and_then(|before| Self::selectable_at_or_before(items, before))
                    .or_else(|| wrap.then(|| Self::last_selectable_index(items)).flatten())
            };
            match next.filter(|&next| next != at) {
                Some(next) => at = next,
                None => break,
            }
            left -= 1;
            steps += 1;
            // Back at the start: skip the full rounds.
            if at == origin {
                left %= steps;
            }
        }
        Some(at)
    }

    fn step_among(rows: &[usize], selected: usize, delta: isize, wrap: bool) -> Option<usize> {
        let count = rows.len();
        let last = count.checked_sub(1)?;
        let position = rows.iter().position(|&row| row == selected).unwrap_or(0);
        let next = if wrap {
            (position as isize)
                .saturating_add(delta)
                .rem_euclid(count as isize) as usize
        } else {
            position.saturating_add_signed(delta).min(last)
        };
        Some(rows[next])
    }

    pub(crate) fn selection_for_action_in_len(
        selected: usize,
        len: usize,
        action: ScrollAction,
        wrap: bool,
    ) -> Option<usize> {
        if len == 0 {
            return None;
        }

        let selected = selected.min(len.saturating_sub(1));
        match action {
            ScrollAction::LineUp(lines) => Self::step_index(selected, len, -(lines as isize), wrap),
            ScrollAction::LineDown(lines) => Self::step_index(selected, len, lines as isize, wrap),
            ScrollAction::LineLeft(_) | ScrollAction::LineRight(_) => None,
            ScrollAction::Home => Some(0),
            ScrollAction::End => Some(len.saturating_sub(1)),
        }
    }

    /// Where a navigation key moves the selection, or `None` when the key does not navigate.
    ///
    /// An empty selection is seeded from the end the key points away from. Page keys step by
    /// `page_size` rows and land on the nearest selectable row in their direction.
    pub(crate) fn navigation_target(
        selected: Option<usize>,
        items: &(impl ListRows + ?Sized),
        key: &KeyEvent,
        scroll_keys: ScrollKeymap,
        wrap: bool,
        page_size: usize,
    ) -> Option<usize> {
        let Some(selected) = selected else {
            return match selection_seed_direction(key, scroll_keys)? {
                SeedDirection::Forward => Self::first_selectable_index(items),
                SeedDirection::Backward => Self::last_selectable_index(items),
            };
        };
        let page =
            !has_command_modifier(key) && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown);
        if !page {
            return Self::next_selection(selected, items, key, scroll_keys, wrap);
        }
        let last = items.len().saturating_sub(1);
        if key.code == KeyCode::PageDown {
            let target = (selected + page_size).min(last);
            Self::selectable_at_or_after(items, target)
                .or_else(|| Self::selectable_at_or_before(items, target))
        } else {
            let target = selected.saturating_sub(page_size);
            Self::selectable_at_or_before(items, target)
                .or_else(|| Self::selectable_at_or_after(items, target))
        }
    }

    pub(crate) fn next_selection(
        selected: usize,
        items: &(impl ListRows + ?Sized),
        key: &KeyEvent,
        scroll_keys: ScrollKeymap,
        wrap: bool,
    ) -> Option<usize> {
        let action = scroll_action_from_key(key, scroll_keys)?;
        Self::selection_for_action(selected, items, action, wrap)
    }
    /// Resolve ID-controlled selection, disable ambiguous or unidentified rows under ID control,
    /// and wire ID callbacks onto the underlying list callbacks.
    fn prepare_for_element(&mut self) {
        if (self.items.facts().ids && !self.ids_checked) || self.identity.by_id.is_some() {
            let ids =
                super::choice::IdIndex::new("List", self.items.iter().map(|item| item.id.as_ref()));
            if self.identity.by_id.is_some() {
                self.selected = self.identity.resolve(&ids, self.selected);
                self.exact_selection = true;
                if self.items.iter().any(|item| {
                    item.is_selectable() && item.id.as_ref().and_then(|id| ids.get(id)).is_none()
                }) {
                    for index in 0..self.items.len() {
                        let item = &self.items[index];
                        if item.is_selectable()
                            && item.id.as_ref().and_then(|id| ids.get(id)).is_none()
                        {
                            self.items.get_mut(index).disabled = true;
                        }
                    }
                }
            }
        }
        for (callback, identity) in [
            (&mut self.on_select, self.on_select_id.take()),
            (&mut self.on_activate, self.on_activate_id.take()),
            (&mut self.on_ctrl_activate, self.on_ctrl_activate_id.take()),
        ] {
            if let Some(identity) = identity {
                let items = self.items.clone();
                let legacy = callback.take();
                *callback = Some(Callback::new(move |event: ListEvent| {
                    if let Some(cb) = &legacy {
                        cb.emit(event);
                    }
                    if let Some(item) = items.get(event.index) {
                        identity.emit(item.choice_event(event.index));
                    }
                }));
            }
        }
        if let Some(identity) = self.on_context_menu_id.take() {
            let items = self.items.clone();
            let legacy = self.on_context_menu.take();
            self.on_context_menu = Some(Callback::new(
                move |(event, mouse): (ListEvent, MouseEvent)| {
                    if let Some(cb) = &legacy {
                        cb.emit((event, mouse));
                    }
                    if let Some(item) = items.get(event.index) {
                        identity.emit((item.choice_event(event.index), mouse));
                    }
                },
            ));
        }
    }
}

impl From<List> for Element {
    fn from(mut value: List) -> Self {
        value.prepare_for_element();
        if value.items.facts().content && value.items.iter().any(|item| item.content.is_some()) {
            return composed::ComposedListProps::new(value).into_element();
        }
        Element::new(ElementKind::List(Box::new(value)))
    }
}

fn hash_list_item_layout(item: &ListItem, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;

    item.role.hash(hasher);
    item.disabled.hash(hasher);
    item.active.hash(hasher);
    item.status.as_ref().map(ListItemStatus::width).hash(hasher);
    item.gutter.as_ref().map(ListItemGutter::width).hash(hasher);
    item.gutter_line.hash(hasher);
    item.prefix.hash(hasher);
    item.prefix_kind.hash(hasher);
    item.extra_line_indent.hash(hasher);
    item.label_prefix_width.hash(hasher);
    item.primary_truncate_description_first.hash(hasher);
    item.primary_wrap_label.hash(hasher);
    item.primary_wrap_description.hash(hasher);
    item.primary_max_label_width.hash(hasher);
    item.primary_max_description_width.hash(hasher);
    item.primary_min_label_width.hash(hasher);
    item.primary_description_truncation.hash(hasher);
    item.primary_description_fallback_suffix.hash(hasher);
    item.primary_description_gap.hash(hasher);
    item.symbol_line.hash(hasher);
    // Slot widths only: they are constant per spinner style, so an animating frame
    // never invalidates the layout hash.
    hash_spinner_slot(
        item.label_spinner.as_ref(),
        item.label_spinner_position,
        hasher,
    );
    hash_spinner_slot(
        item.description_spinner.as_ref(),
        item.description_spinner_position,
        hasher,
    );
}

fn hash_spinner_slot(
    spinner: Option<&ListItemSpinnerSlot>,
    position: ListSymbolPosition,
    hasher: &mut impl std::hash::Hasher,
) {
    use std::hash::Hash;

    spinner.map(ListItemSpinnerSlot::slot_width).hash(hasher);
    if spinner.is_some() {
        position.hash(hasher);
    }
}

fn hash_list_item_line_layout(line: &ListItemLine, hasher: &mut impl std::hash::Hasher) {
    use std::hash::Hash;

    line.truncate_description_first.hash(hasher);
    line.wrap_label.hash(hasher);
    line.wrap_description.hash(hasher);
    line.max_label_width.hash(hasher);
    line.max_description_width.hash(hasher);
    line.min_label_width.hash(hasher);
    line.description_truncation.hash(hasher);
    line.description_gap.hash(hasher);
    hash_spinner_slot(
        line.label_spinner.as_ref(),
        line.label_spinner_position,
        hasher,
    );
    hash_spinner_slot(
        line.description_spinner.as_ref(),
        line.description_spinner_position,
        hasher,
    );
}

impl crate::layout::hash::LayoutHash for List {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        _recurse: &dyn Fn(&Element) -> Option<u64>,
    ) -> Option<()> {
        use crate::layout::hash::hash_spans_content;
        use std::hash::Hash;

        self.composed_row.map(|row| row.columns).hash(hasher);
        self.width.hash(hasher);
        self.height.hash(hasher);
        self.border.hash(hasher);
        self.scrollbar.hash(hasher);
        self.scrollbar_config.variant.hash(hasher);
        self.scrollbar_config.gap.hash(hasher);
        self.padding.hash(hasher);
        self.item_horizontal_padding.hash(hasher);
        self.header_horizontal_padding.hash(hasher);
        self.empty_text_padding.hash(hasher);
        self.symbol_column.hash(hasher);
        self.gutter_gap.hash(hasher);
        self.gutter_for_non_selectable.hash(hasher);

        let needs_content = matches!(self.width, Length::Auto);
        let needs_len = matches!(self.height, Length::Auto) || self.scrollbar;

        if needs_len {
            self.items.len().hash(hasher);
        }

        if needs_content || needs_len {
            self.selected.hash(hasher);
            for (skip, chunk) in self.items.chunks() {
                skip.hash(hasher);
                let hash = chunk.layout_hash(|items| {
                    let mut hasher = rustc_hash::FxHasher::default();
                    for item in items {
                        hash_list_item_layout(item, &mut hasher);
                        hash_spans_content(&item.spans, &mut hasher);
                        hash_spans_content(&item.description_spans, &mut hasher);
                        for line in &item.extra_lines {
                            hash_list_item_line_layout(line, &mut hasher);
                            hash_spans_content(&line.spans, &mut hasher);
                            hash_spans_content(&line.description_spans, &mut hasher);
                        }
                    }
                    std::hash::Hasher::finish(&hasher)
                });
                hash.hash(hasher);
            }
        }

        if self.items.facts().effects {
            for item in self.items.iter() {
                item.effects.hash(hasher);
            }
        }

        self.title.hash(hasher);
        self.empty_text.hash(hasher);
        self.selection_symbol.hash(hasher);
        self.selection_symbol_right.hash(hasher);
        self.active_symbol.hash(hasher);
        self.active_symbol_position.hash(hasher);
        self.unselected_symbol.hash(hasher);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::element::Element;
    use crate::core::event::{KeyCode, KeyEvent, KeyMods};
    use crate::layout::hash::element_layout_hash;
    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyMods::default())
    }

    fn fixture_items() -> Vec<ListItem> {
        vec![
            ListItem::header("Group A"),
            ListItem::new("Alpha"),
            ListItem::new("Beta"),
            ListItem::spacer(),
            ListItem::header("Group B"),
            ListItem::new("Gamma"),
        ]
    }

    #[test]
    fn keyboard_navigation_skips_headers_and_spacers() {
        let items = fixture_items();
        let next = List::next_selection(
            1,
            &items,
            &key(KeyCode::Down),
            ScrollKeymap::default(),
            false,
        );
        assert_eq!(next, Some(2));

        let next = List::next_selection(
            2,
            &items,
            &key(KeyCode::Down),
            ScrollKeymap::default(),
            false,
        );
        assert_eq!(next, Some(5));
    }

    #[test]
    fn home_end_resolve_to_selectable_rows() {
        let items = fixture_items();

        let home = List::next_selection(
            5,
            &items,
            &key(KeyCode::Home),
            ScrollKeymap::default(),
            false,
        );
        assert_eq!(home, Some(1));

        let end = List::next_selection(
            1,
            &items,
            &key(KeyCode::End),
            ScrollKeymap::default(),
            false,
        );
        assert_eq!(end, Some(5));
    }

    #[test]
    fn all_non_selectable_rows_have_no_selection_target() {
        let items = vec![ListItem::header("Section"), ListItem::spacer()];

        assert_eq!(List::first_selectable_index(&items), None);
        assert_eq!(
            List::next_selection(
                0,
                &items,
                &key(KeyCode::Down),
                ScrollKeymap::default(),
                false
            ),
            None
        );
    }

    #[test]
    fn large_wrapping_steps_take_the_remainder() {
        let items = [
            ListItem::header("group"),
            ListItem::new("a"),
            ListItem::new("b"),
            ListItem::new("c"),
        ];
        for (delta, expected) in [(isize::MAX, 1 + (isize::MAX % 3) as usize), (-7, 3), (7, 2)] {
            let next = List::step_selectable(1, &items, delta, true);
            assert_eq!(next, Some(expected), "{delta}");
        }
        assert_eq!(List::step_selectable(1, &items, isize::MAX, false), Some(3));
    }

    #[test]
    fn line_up_down_wrap_at_selectable_ends() {
        let items = fixture_items();
        let keys = ScrollKeymap::default();

        assert_eq!(
            List::next_selection(1, &items, &key(KeyCode::Up), keys, true),
            Some(5)
        );
        assert_eq!(
            List::next_selection(5, &items, &key(KeyCode::Down), keys, true),
            Some(1)
        );
        assert_eq!(
            List::next_selection(1, &items, &key(KeyCode::Up), keys, false),
            Some(1)
        );
        assert_eq!(
            List::next_selection(5, &items, &key(KeyCode::Down), keys, false),
            Some(5)
        );
        assert_eq!(
            List::next_selection(5, &items, &key(KeyCode::Home), keys, true),
            Some(1)
        );
        assert_eq!(
            List::next_selection(1, &items, &key(KeyCode::End), keys, true),
            Some(5)
        );
        assert_eq!(List::step_index(0, 3, -1, true), Some(2));
        assert_eq!(List::step_index(2, 3, 1, true), Some(0));
        assert_eq!(List::step_index(0, 3, -1, false), Some(0));
        assert_eq!(
            List::step_matching(&[false, true, false, true], 1, -1, true),
            Some(3)
        );
    }

    #[test]
    fn auto_height_layout_hash_tracks_extra_line_content() {
        let base: Element = List::new()
            .items(vec![ListItem::new("Type your own answer")])
            .height(Length::Auto)
            .into();
        let with_answer: Element = List::new()
            .items(vec![
                ListItem::new("Type your own answer").line("saved answer"),
            ])
            .height(Length::Auto)
            .into();

        assert_ne!(
            element_layout_hash(&base),
            element_layout_hash(&with_answer)
        );
    }

    #[test]
    fn layout_hash_tracks_leading_column_config() {
        let base: Element = List::new()
            .items(vec![ListItem::new("Alpha").gutter(Spinner::new())])
            .width(Length::Auto)
            .into();
        let no_symbol: Element = List::new()
            .items(vec![ListItem::new("Alpha").gutter(Spinner::new())])
            .width(Length::Auto)
            .symbol_column(false)
            .into();
        let gap: Element = List::new()
            .items(vec![ListItem::new("Alpha").gutter(Spinner::new())])
            .width(Length::Auto)
            .gutter_gap(1)
            .into();

        assert_ne!(element_layout_hash(&base), element_layout_hash(&no_symbol));
        assert_ne!(element_layout_hash(&base), element_layout_hash(&gap));
    }

    #[test]
    fn layout_hash_tracks_row_leading_width_fields() {
        let base: Element = List::new()
            .items(vec![ListItem::new("A")])
            .width(Length::Auto)
            .into();
        let with_status: Element = List::new()
            .items(vec![ListItem::new("A").status_symbol("!!")])
            .width(Length::Auto)
            .into();
        let with_gutter: Element = List::new()
            .items(vec![ListItem::new("A").gutter(ListItemGutter::text(">>"))])
            .width(Length::Auto)
            .into();
        let header_with_gutter: Element = List::new()
            .items(vec![
                ListItem::header("A").gutter(ListItemGutter::text(">>")),
            ])
            .width(Length::Auto)
            .into();

        assert_ne!(
            element_layout_hash(&base),
            element_layout_hash(&with_status)
        );
        assert_ne!(
            element_layout_hash(&base),
            element_layout_hash(&with_gutter)
        );
        assert_ne!(
            element_layout_hash(&with_gutter),
            element_layout_hash(&header_with_gutter)
        );
    }

    #[test]
    fn layout_hash_tracks_wrap_flags_for_auto_height() {
        let base: Element = List::new()
            .items(vec![ListItem::new("alpha beta gamma")])
            .height(Length::Auto)
            .into();
        let wrapped: Element = List::new()
            .items(vec![
                ListItem::new("alpha beta gamma").primary_wrap_label(true),
            ])
            .height(Length::Auto)
            .into();

        assert_ne!(element_layout_hash(&base), element_layout_hash(&wrapped));
    }

    #[test]
    fn layout_hash_and_measurement_track_disabled_rows() {
        let enabled_list = List::new()
            .width(Length::Auto)
            .symbol_column(true)
            .selection_symbol(None::<&str>)
            .items(vec![
                ListItem::new("item").status(ListItemStatus::from_spans([Span::new("[STATUS] ")])),
            ]);
        let disabled_list = List::new()
            .width(Length::Auto)
            .symbol_column(true)
            .selection_symbol(None::<&str>)
            .items(vec![
                ListItem::new("item")
                    .status(ListItemStatus::from_spans([Span::new("[STATUS] ")]))
                    .disabled(true),
            ]);

        let (enabled_w, _) = layout::measure_list(&enabled_list);
        let (disabled_w, _) = layout::measure_list(&disabled_list);
        assert!(
            enabled_w > disabled_w,
            "disabled row's status symbol should not reserve symbol width ({enabled_w} vs {disabled_w})"
        );

        let enabled_el: Element = enabled_list.into();
        let disabled_el: Element = disabled_list.into();
        assert_ne!(
            element_layout_hash(&enabled_el),
            element_layout_hash(&disabled_el)
        );
    }

    #[test]
    fn empty_state_builders_update_padding() {
        let list = List::new();
        assert_eq!(list.empty_text_padding, Padding::default());

        let list = list
            .empty_text("No sessions")
            .empty_text_padding((0, 0, 0, 1));
        assert_eq!(list.empty_text.as_deref(), Some("No sessions"));
        assert_eq!(list.empty_text_padding, Padding::from((0, 0, 0, 1)));
    }
}

pub(crate) mod composed;
pub use composed::RowView as ListRowView;

impl ListRowView<'_> {
    /// Styled runs of the primary label.
    pub fn label(&self) -> &[crate::Span] {
        &self.item.spans
    }

    /// Styled runs of the description.
    pub fn description(&self) -> &[crate::Span] {
        &self.item.description_spans
    }

    /// Whether this row is disabled.
    pub fn disabled(&self) -> bool {
        self.item.disabled
    }
}

impl List {
    /// Finish this list with a custom content renderer for each row.
    ///
    /// The list owns navigation, pointer dispatch, scrolling and selection.
    /// The callback draws the row body, including decorations, in the space
    /// reserved by the source item. Use a single line for ordinary text items.
    pub fn render_rows(self, render: impl Fn(ListRowView<'_>) -> Element + 'static) -> Element {
        let mut list = self;
        list.prepare_for_element();
        let mut props = composed::ComposedListProps::new(list);
        props.render = Some(composed::RowRenderer::new(render));
        props.into_element()
    }
}
pub(crate) mod layout;
pub(crate) mod node;
pub(crate) mod reconcile;
mod rows;
pub(crate) mod utils;

pub use node::ListNode;
pub(crate) use rows::{CHUNK_ROWS, ListChunk, ListItems, ListRows};
