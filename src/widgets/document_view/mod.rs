//! Document view widget.
//!
//! A read-only rich text display widget with pluggable content formatting,
//! text selection, scroll synchronization, and optional markdown rendering.
//!
//! Unlike [`TextArea`](crate::widgets::TextArea), `DocumentView` can transform
//! content (e.g. strip markdown syntax, render tables with box-drawing) rather
//! than just applying syntax highlighting.

pub mod diagram;
#[cfg(all(feature = "markdown", feature = "diff-view"))]
mod diff_blocks;
mod format;
pub(crate) mod media;
pub use media::{DocumentImage, DocumentImageResolver};
#[cfg(feature = "markdown")]
mod format_markdown;
#[cfg(feature = "markdown")]
mod format_markdown_stream;
pub(crate) mod layout;
#[cfg(feature = "markdown")]
pub(crate) mod mermaid;
pub(crate) mod node;
pub(crate) mod planner;
pub(crate) mod reconcile;
mod tooltips;

pub(crate) use format::FormatCache;
#[cfg(test)]
pub(crate) use format::FormattedLink;
pub use format::{
    ColumnAlign, ContentFormatter, DocumentStyles, FormatInput, FormattedBlock, FormattedCodeBlock,
    FormattedDiagramBlock, FormattedDocument, FormattedLine, FormattedTable, PlainFormatter,
};
#[cfg(feature = "markdown")]
pub use format_markdown::{MarkdownFormatter, MarkdownSpacing, SourceSpacing};
pub use layout::measure_document_view;
pub(crate) use layout::measure_document_view_constrained;
pub use reconcile::reconcile_document_view;

use std::cell::{Cell, RefCell};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use rustc_hash::FxHasher;

use crate::animation::TransitionConfig;
use crate::callback::{Callback, KeyHandler};
use crate::core::element::Element;
use crate::style::{
    BorderStyle, Length, Padding, ScrollbarConfig, ScrollbarVariant, Style, StyleSlot,
};
use crate::widgets::scroll::{ScrollBehavior, ScrollEvent};

/// Event emitted when the user clicks within the document.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DocumentClickEvent {
    /// Source line (0-indexed) that was clicked.
    pub source_line: usize,
    /// If a link span was clicked, its URL.
    pub link: Option<Arc<str>>,
}

/// Event emitted when text is selected.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct DocumentSelectEvent {
    /// Plain text of the selection.
    pub selected_text: Arc<str>,
}

/// Scroll metrics exposed for scroll synchronization.
#[derive(Clone, Debug, Default)]
pub struct DocumentScrollMetrics {
    /// Current scroll offset (visual lines from top).
    pub offset: usize,
    /// Total visual lines in the document.
    pub total_lines: usize,
    /// Number of visual lines visible in the viewport.
    pub viewport_lines: usize,
    /// Source line at the top of the viewport.
    pub top_source_line: usize,
    /// Source line at the bottom of the viewport.
    pub bottom_source_line: usize,
}

/// Line numbering mode for the `DocumentView` gutter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DocumentLineNumberMode {
    /// Number by currently visible visual lines (1, 2, 3...).
    #[default]
    Visual,
    /// Number by source line mapping from the formatter.
    Source,
}

/// Width strategy for markdown/formatted tables rendered by `DocumentView`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DocumentTableWidthMode {
    /// Size table columns from content; do not stretch to fill viewport.
    #[default]
    Content,
    /// Stretch table columns to fill the available viewport width.
    Fill,
}

/// Controls horizontal separator lines between table rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TableRowSeparators {
    /// No horizontal row separators.
    None,
    /// Separator only between header and data rows (markdown default).
    #[default]
    Header,
    /// Separator between all rows (header + between every data row).
    All,
}

/// Vertical padding rendered above and below fenced code blocks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CodeBlockPadding {
    /// No extra vertical padding rows (default).
    #[default]
    None,
    /// Half-cell vertical cushion using `▄` above and `▀` below in the code
    /// block's background color over the surrounding canvas background.
    HalfBlock,
    /// One blank row painted in the code block's background color above and below.
    Full,
}

/// Optional header row rendered at the top of fenced code blocks when a
/// language tag is present.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum CodeBlockHeader {
    /// Do not render a language header row (default).
    #[default]
    None,
    /// Render the fence language label (for example `rust` or `sh`).
    Label,
    /// Render only the language's Nerd Font icon (from
    /// [`crate::style::FileIconPalette`]), falling back to the plain label when
    /// no icon is registered for that language.
    Icon,
    /// Render the language's Nerd Font icon (from [`crate::style::FileIconPalette`])
    /// followed by the language label (for example ` rust`), falling back to
    /// the plain label when no icon is registered for that language.
    IconAndLabel,
}

/// A read-only rich text document viewer with pluggable formatting.
///
/// # Example
///
/// ```rust,no_run
/// use tui_lipan::prelude::*;
///
/// let view = DocumentView::new("# Hello\n\nWorld")
///     .wrap(true)
///     .line_numbers(true);
/// ```
#[derive(Clone)]
pub struct DocumentView {
    dispatch: &'static node::DocumentDispatch,
    // ── Content ──────────────────────────────────────────────────────────
    /// The raw source text.
    pub value: Arc<str>,
    /// Lazily computed hash of [`Self::value`] for layout caches, with the
    /// `(ptr, len)` identity of the `Arc` allocation used when it was computed.
    ///
    /// [`LayoutHash`] and measurement must **not** use the raw `Arc` address
    /// alone: `view()` often rebuilds the same body into a new `Arc`, which
    /// would bust [`crate::layout::hash::element_layout_hash`] and the global
    /// measure cache on every frame (e.g. theme-only updates). We still
    /// recompute when the allocation changes (including `dv.value = ...` without
    /// going through [`Self::value`]).
    layout_content_fingerprint: Cell<Option<(u64, usize, usize)>>,
    /// Optional content-type hint passed to the formatter.
    pub content_type: Option<Arc<str>>,
    /// Pluggable content formatter. Defaults to [`PlainFormatter`].
    pub formatter: Option<Rc<dyn ContentFormatter>>,
    image_resolver: Option<DocumentImageResolver>,

    // ── Layout ───────────────────────────────────────────────────────────
    /// Requested width.
    /// Default: `Length::Flex(1)`.
    pub width: Length,
    /// Requested height.
    /// Default: `Length::Flex(1)`.
    pub height: Length,
    /// Word-wrap long lines.
    /// Default: `true`.
    pub wrap: bool,
    /// Show line numbers in the gutter.
    pub line_numbers: bool,
    /// Minimum digit width reserved for line numbers.
    pub min_line_number_width: u8,
    /// Show separator after built-in line numbers.
    /// Default: `true`.
    pub line_number_separator: bool,
    /// Empty cells between built-in line numbers and content.
    pub line_number_content_gap: u16,
    /// Line numbering mode.
    pub line_number_mode: DocumentLineNumberMode,
    /// Style override for built-in line-number gutter text.
    pub line_number_style: Style,
    /// Extend per-line background highlights across the full content width.
    pub highlight_full_width: bool,
    /// Show a border around the widget.
    /// Default: `true`.
    pub border: bool,
    /// Border style.
    /// Default: `BorderStyle::Plain`.
    pub border_style: BorderStyle,
    /// Padding inside the border.
    /// Default: `Padding::default()`.
    pub padding: Padding,
    /// Wrap table cell text to fit current column widths.
    pub table_wrap: bool,
    /// Table width behavior.
    pub table_width_mode: DocumentTableWidthMode,
    /// Draw table outer frame.
    pub table_outer_frame: bool,
    /// Draw vertical column separators between cells.
    pub table_column_separators: bool,
    /// Controls horizontal separator lines between rows.
    pub table_row_separators: TableRowSeparators,
    /// Horizontal table cell padding (left + right).
    pub table_cell_padding: u16,
    /// Border glyph variant used for table lines.
    /// Default: `BorderStyle::Plain`.
    pub table_border_variant: BorderStyle,
    /// Width of fenced code-block background rectangles.
    /// Default: `Length::Flex(1)`.
    pub code_block_width: Length,
    /// Vertical padding rendered above and below fenced code blocks.
    /// Default: [`CodeBlockPadding::None`].
    pub code_block_padding: CodeBlockPadding,
    /// Optional language header rendered at the top of fenced code blocks.
    /// Default: [`CodeBlockHeader::None`].
    pub code_block_header: CodeBlockHeader,
    /// Blank columns between a code block's edge and its code.
    /// Default: `1`.
    pub code_block_inset: u16,
    #[cfg(all(feature = "markdown", feature = "diff-view"))]
    pub(crate) diff_block_mode: Option<crate::widgets::DiffViewMode>,
    #[cfg(all(feature = "markdown", feature = "diff-view"))]
    pub(crate) diff_block_line_numbers: bool,

    // ── Styling ──────────────────────────────────────────────────────────
    /// Base text style.
    pub style: Style,
    /// Style applied when hovered.
    pub hover_style: StyleSlot,
    /// Chrome/surface style applied when focused.
    pub focus_style: StyleSlot,
    /// Text content style applied when focused.
    pub focus_content_style: Style,
    /// Style for selected text regions.
    pub selection_style: StyleSlot,
    /// Per-element styles. Crate-private so every write goes through a builder,
    /// which decides whether the theme still applies.
    pub(crate) doc_styles: DocumentStyleSource,
    /// Border style override when hovered.
    pub hover_border_style: Option<BorderStyle>,

    // ── Scrolling ────────────────────────────────────────────────────────
    /// Explicit vertical scroll offset (visual lines from top).
    pub scroll_offset: Option<usize>,
    /// Scroll to this source line (for scroll sync).
    pub scroll_to_source_line: Option<usize>,
    /// Behavior used when applying [`Self::scroll_to_source_line`].
    pub scroll_behavior: ScrollBehavior,
    /// Vertical scrollbar visibility.
    pub scrollbar: bool,
    /// Scrollbar configuration.
    pub scrollbar_config: ScrollbarConfig,
    /// Show horizontal scrollbar (only effective when `wrap` is `false`).
    pub h_scrollbar: bool,
    /// Horizontal scrollbar rendering style.
    pub h_scrollbar_variant: ScrollbarVariant,
    /// Horizontal scrollbar thumb character override.
    pub h_scrollbar_thumb: Option<char>,
    #[cfg(feature = "diff-view")]
    pub(crate) pin_scrollbar_focus_style: bool,
    /// Enable mouse wheel scrolling.
    pub scroll_wheel: bool,
    /// Widget-local mouse wheel step multiplier, overriding the app default when set.
    pub scroll_wheel_multiplier: Option<u16>,

    // ── Interaction ──────────────────────────────────────────────────────
    /// Whether the widget participates in focus traversal.
    pub focusable: bool,
    /// Whether the widget participates in tab traversal when focusable.
    pub tab_stop: bool,
    /// Callback fired when the widget gains focus.
    pub on_focus: Option<Callback<()>>,
    /// Callback fired when the widget loses focus.
    pub on_blur: Option<Callback<()>>,
    /// Scroll event callback.
    pub on_scroll: Option<Callback<ScrollEvent>>,
    /// Click event callback (with source line + link info).
    pub on_click: Option<Callback<DocumentClickEvent>>,
    /// Optional handler for a right-button press in the content viewport.
    pub on_context_menu: Option<Callback<(DocumentClickEvent, crate::core::event::MouseEvent)>>,
    /// Text selection callback.
    pub on_select: Option<Callback<DocumentSelectEvent>>,
    /// Keyboard handler (when focused).
    pub on_key: Option<KeyHandler>,
    /// Tooltips for parts that hide information; see [`Self::tooltips`].
    pub(crate) tooltips: Option<crate::widgets::TooltipConfig>,
    /// Reports the hint under the pointer to the tooltip host.
    pub(crate) on_hover_hint: Option<Callback<Option<node::DocumentHoverHint>>>,
    /// Optional shared selection group identifier.
    ///
    /// When multiple `DocumentView`s under the same `ScrollView` share this id,
    /// drag selection can extend across them and copy concatenates in visual order.
    pub shared_selection_id: Option<Arc<str>>,

    // ── Code block highlighting ─────────────────
    /// Syntax highlighting strategy for code blocks.
    #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
    pub code_syntax_strategy: Option<Rc<dyn crate::widgets::TextAreaColorStrategy>>,

    // ── Custom gutter ────────────────────────────────────────────────────
    /// Per-logical-line custom gutter spans. When set, replaces the built-in
    /// `line_numbers` gutter. Indexed by logical line (0-based); continuation
    /// visual lines render an empty gutter.
    pub gutter_lines: Option<Arc<Vec<Vec<crate::style::Span>>>>,
    /// Fixed column width reserved for the custom gutter. When > 0, overrides
    /// the `line_numbers` gutter width everywhere.
    pub gutter_col_width: u16,
    /// Fixed empty cells before the gutter / line numbers.
    pub gutter_gap: u16,
    pub(crate) line_bar: Option<crate::widgets::internal::LineBar>,
    /// Logical source-line indices (0-based) to exclude from clipboard copy.
    pub copy_excluded_source_lines: Option<Arc<Vec<usize>>>,
    /// Optional peer source lines used for split-view wrap synchronization.
    pub peer_source_lines: Option<Arc<Vec<Arc<str>>>>,
    /// Lazily computed content fingerprint of [`Self::peer_source_lines`].
    ///
    /// `LayoutHash` and measurement must use this instead of `Arc` pointer
    /// addresses: `trim_render_common_indent` creates new `Arc<str>`
    /// allocations every frame even when the text is identical.
    peer_source_fingerprint: Cell<Option<u64>>,
    #[cfg(feature = "diff-view")]
    pub(crate) split_wrap_sync: Option<crate::widgets::diff_view::SharedSplitWrapSync>,
    #[cfg(feature = "diff-view")]
    pub(crate) split_wrap_side: Option<crate::widgets::diff_view::SplitPaneSide>,
    #[cfg(feature = "diff-view")]
    pub(crate) diff_split_pane: Option<crate::widgets::DiffPane>,
    #[cfg(feature = "diff-view")]
    pub(crate) diff_context_separator_click:
        Option<crate::widgets::diff_view::DiffContextSeparatorClickConfig>,
    #[cfg(feature = "diff-view")]
    pub(crate) diff_line_click: Option<crate::widgets::diff_view::DiffLineClickConfig>,
    /// Style used for synthetic wrap-padding gutter rows inserted for peer sync.
    pub(crate) split_wrap_padding_gutter_style: Option<Style>,
    /// Style used for synthetic wrap-padding content rows inserted for peer sync.
    pub(crate) split_wrap_padding_style: Option<Style>,
    /// Enable word/line selection on double/triple click.
    /// Default: `true`.
    pub multi_click_select: bool,
    /// Triple-click selection behavior.
    pub triple_click_mode: crate::widgets::TripleClickSelectionMode,
    /// Forward clicks to a wrapping [`MouseRegion`](crate::widgets::MouseRegion)
    /// while keeping drag-to-select.
    /// Default: `false`.
    ///
    /// When `true`, a click positions the cursor and sets up the drag anchor
    /// as usual, but the click is also forwarded to the nearest enabled
    /// `MouseRegion` ancestor that has an `on_click` handler - without
    /// requiring `capture_click(true)` on the region. If `on_click` is also
    /// set, link clicks still go to the document callback and non-link clicks
    /// pass through to the ancestor.
    pub passthrough_clicks: bool,

    // Shared auto-height measurement cache used by both measure and reconcile
    // passes during width-driven layout changes (e.g. terminal resize).
    pub(crate) measure_cache:
        RefCell<[Option<super::document_view::layout::DocumentMeasureCacheEntry>; 2]>,
    /// Width-independent format cache for the measurement path.
    ///
    /// During resize, `max_w` changes every frame which invalidates
    /// `measure_cache`, but the formatted document (markdown parse result)
    /// doesn't depend on width.  Caching it here avoids re-parsing markdown
    /// on every measurement when only the width changed.
    pub(crate) measure_format_cache: RefCell<Option<(u64, std::rc::Rc<format::SharedDocument>)>>,
}

impl Default for DocumentView {
    fn default() -> Self {
        Self {
            dispatch: &node::DOCUMENT_DISPATCH,
            value: "".into(),
            layout_content_fingerprint: Cell::new(None),
            content_type: None,
            formatter: None,
            image_resolver: None,
            width: Length::Flex(1),
            height: Length::Flex(1),
            wrap: true,
            line_numbers: false,
            min_line_number_width: 0,
            line_number_separator: true,
            line_number_content_gap: 0,
            line_number_mode: DocumentLineNumberMode::default(),
            line_number_style: Style::default(),
            highlight_full_width: false,
            border: false,
            border_style: BorderStyle::Plain,
            padding: Padding::default(),
            table_wrap: false,
            table_width_mode: DocumentTableWidthMode::default(),
            table_outer_frame: true,
            table_column_separators: true,
            table_row_separators: TableRowSeparators::default(),
            table_cell_padding: 0,
            table_border_variant: BorderStyle::Plain,
            code_block_width: Length::Flex(1),
            code_block_padding: CodeBlockPadding::None,
            code_block_header: CodeBlockHeader::None,
            code_block_inset: 1,
            #[cfg(all(feature = "markdown", feature = "diff-view"))]
            diff_block_mode: None,
            #[cfg(all(feature = "markdown", feature = "diff-view"))]
            diff_block_line_numbers: true,
            style: Style::default(),
            hover_style: StyleSlot::Inherit,
            focus_style: StyleSlot::Inherit,
            focus_content_style: Style::default(),
            selection_style: StyleSlot::Inherit,
            doc_styles: DocumentStyleSource::Theme,
            hover_border_style: None,
            scroll_offset: None,
            scroll_to_source_line: None,
            scroll_behavior: ScrollBehavior::default(),
            scrollbar: true,
            scrollbar_config: ScrollbarConfig::default(),
            h_scrollbar: false,
            h_scrollbar_variant: ScrollbarVariant::default(),
            h_scrollbar_thumb: None,
            #[cfg(feature = "diff-view")]
            pin_scrollbar_focus_style: false,
            scroll_wheel: true,
            scroll_wheel_multiplier: None,
            focusable: true,
            tab_stop: true,
            on_focus: None,
            on_blur: None,
            on_scroll: None,
            on_click: None,
            on_context_menu: None,
            on_select: None,
            on_key: None,
            tooltips: None,
            on_hover_hint: None,
            shared_selection_id: None,
            #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
            code_syntax_strategy: None,
            gutter_lines: None,
            gutter_col_width: 0,
            gutter_gap: 0,
            line_bar: None,
            copy_excluded_source_lines: None,
            peer_source_lines: None,
            peer_source_fingerprint: Cell::new(None),
            #[cfg(feature = "diff-view")]
            split_wrap_sync: None,
            #[cfg(feature = "diff-view")]
            split_wrap_side: None,
            #[cfg(feature = "diff-view")]
            diff_split_pane: None,
            #[cfg(feature = "diff-view")]
            diff_context_separator_click: None,
            #[cfg(feature = "diff-view")]
            diff_line_click: None,
            split_wrap_padding_gutter_style: None,
            split_wrap_padding_style: None,
            multi_click_select: true,
            triple_click_mode: crate::widgets::TripleClickSelectionMode::Line,
            passthrough_clicks: false,
            measure_cache: RefCell::new([None, None]),
            measure_format_cache: RefCell::new(None),
        }
    }
}

/// Where a view's document styles come from and whether the theme still applies.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum DocumentStyleSource {
    /// The theme's document styles.
    #[default]
    Theme,
    /// Builder shortcuts, patched over the theme's document styles.
    Overrides(Rc<DocumentStyles>),
    /// Set by [`DocumentView::doc_styles`]: used exactly, the theme never applies.
    Exact(Rc<DocumentStyles>),
    /// Resolved for a theme scope. Theme baking runs once inside each
    /// `ThemeProvider` during expansion and again over the whole tree, so later
    /// passes keep these styles and views in one scope keep sharing them.
    Resolved(Rc<DocumentStyles>),
}

impl DocumentStyleSource {
    fn shared_default_styles() -> Rc<DocumentStyles> {
        thread_local! {
            static DEFAULT_STYLES: Rc<DocumentStyles> = Rc::new(DocumentStyles::default());
        }
        DEFAULT_STYLES.with(Rc::clone)
    }

    /// The styles used for formatting and rendering.
    pub(crate) fn into_styles(self) -> Rc<DocumentStyles> {
        match self {
            Self::Theme => Self::shared_default_styles(),
            Self::Overrides(styles) | Self::Exact(styles) | Self::Resolved(styles) => styles,
        }
    }
}

impl DocumentView {
    fn edit_doc_styles(&mut self) -> &mut DocumentStyles {
        if self.doc_styles == DocumentStyleSource::Theme {
            self.doc_styles = DocumentStyleSource::Overrides(Rc::default());
        }
        match &mut self.doc_styles {
            DocumentStyleSource::Theme => unreachable!("replaced with overrides above"),
            DocumentStyleSource::Overrides(styles)
            | DocumentStyleSource::Exact(styles)
            | DocumentStyleSource::Resolved(styles) => Rc::make_mut(styles),
        }
    }

    pub(crate) fn should_use_implicit_auto_height(&self) -> bool {
        matches!(self.height, Length::Flex(1))
            && self.wrap
            && !self.scrollbar
            && !self.h_scrollbar
            && !self.focusable
    }

    pub(crate) fn resolved_height(&self) -> Length {
        if self.should_use_implicit_auto_height() {
            Length::Auto
        } else {
            self.height
        }
    }

    /// Create a new document view with the given source text.
    pub fn new(value: impl Into<Arc<str>>) -> Self {
        Self::default().value(value)
    }

    /// Set the text content.
    pub fn value(mut self, value: impl Into<Arc<str>>) -> Self {
        self.layout_content_fingerprint.set(None);
        self.value = value.into();
        self
    }

    pub(crate) fn cached_layout_content_fingerprint(&self) -> Option<u64> {
        let ptr = self.value.as_ptr() as usize;
        let len = self.value.len();
        self.layout_content_fingerprint
            .get()
            .filter(|&(_, cached_ptr, cached_len)| cached_ptr == ptr && cached_len == len)
            .map(|(fp, _, _)| fp)
    }

    pub(crate) fn layout_content_fingerprint(&self) -> u64 {
        let ptr = self.value.as_ptr() as usize;
        let len = self.value.len();
        if let Some((fp, cached_ptr, cached_len)) = self.layout_content_fingerprint.get()
            && cached_ptr == ptr
            && cached_len == len
        {
            return fp;
        }
        let mut h = FxHasher::default();
        self.value.as_ref().hash(&mut h);
        let fp = h.finish();
        self.layout_content_fingerprint.set(Some((fp, ptr, len)));
        fp
    }

    /// Content fingerprint of [`Self::peer_source_lines`] for layout caching.
    ///
    /// Hashes peer line content instead of `Arc` pointers, which change every
    /// frame when `trim_render_common_indent` creates new allocations.
    pub(crate) fn peer_source_content_fingerprint(&self) -> Option<u64> {
        let peer = self.peer_source_lines.as_ref()?;
        if let Some(fp) = self.peer_source_fingerprint.get() {
            return Some(fp);
        }
        let mut h = FxHasher::default();
        peer.len().hash(&mut h);
        for line in peer.iter() {
            line.as_ref().hash(&mut h);
        }
        let fp = h.finish();
        self.peer_source_fingerprint.set(Some(fp));
        Some(fp)
    }

    /// Set the content-type hint (e.g. `"markdown"`, `"log"`).
    pub fn content_type(mut self, ct: impl Into<Arc<str>>) -> Self {
        self.content_type = Some(ct.into());
        self
    }

    /// Set the content formatter.
    pub fn formatter(mut self, f: impl ContentFormatter + 'static) -> Self {
        self.formatter = Some(Rc::new(f));
        self
    }

    /// Add still previews below lines with image links, keeping the clickable
    /// labels. No destinations are opened automatically. Without the image
    /// feature only the links are shown and the resolver is never called.
    pub fn image_resolver(mut self, resolver: DocumentImageResolver) -> Self {
        self.image_resolver = cfg!(feature = "image").then_some(resolver);
        self
    }

    /// Set the requested width.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Set the requested height.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Enable or disable word wrapping.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap = wrap;
        self
    }

    /// Show or hide line numbers.
    pub fn line_numbers(mut self, show: bool) -> Self {
        self.line_numbers = show;
        self
    }

    /// Set minimum line-number gutter digits.
    pub fn min_line_number_width(mut self, width: u8) -> Self {
        self.min_line_number_width = width;
        self
    }

    /// Show or hide the built-in line-number separator.
    pub fn line_number_separator(mut self, show: bool) -> Self {
        self.line_number_separator = show;
        self
    }

    /// Set empty cells between built-in line numbers and content.
    pub fn line_number_content_gap(mut self, gap: u16) -> Self {
        self.line_number_content_gap = gap;
        self
    }

    /// Set line numbering mode for the gutter.
    pub fn line_number_mode(mut self, mode: DocumentLineNumberMode) -> Self {
        self.line_number_mode = mode;
        self
    }

    /// Set style override for built-in line-number gutter text.
    pub fn line_number_style(mut self, style: Style) -> Self {
        self.line_number_style = style;
        self
    }

    /// Extend line background highlights across the full content width.
    pub fn highlight_full_width(mut self, enabled: bool) -> Self {
        self.highlight_full_width = enabled;
        self
    }

    /// Show or hide a border around the widget.
    pub fn border(mut self, border: bool) -> Self {
        self.border = border;
        self
    }

    /// Set the border style.
    pub fn border_style(mut self, style: BorderStyle) -> Self {
        self.border_style = style;
        self
    }

    /// Set the border style when hovered.
    pub fn hover_border_style(mut self, style: BorderStyle) -> Self {
        self.hover_border_style = Some(style);
        self
    }

    /// Set the padding inside the border.
    pub fn padding(mut self, padding: impl Into<Padding>) -> Self {
        self.padding = padding.into();
        self
    }

    /// Enable or disable table cell wrapping.
    pub fn table_wrap(mut self, wrap: bool) -> Self {
        self.table_wrap = wrap;
        self
    }

    /// Set table width mode.
    pub fn table_width_mode(mut self, mode: DocumentTableWidthMode) -> Self {
        self.table_width_mode = mode;
        self
    }

    /// Show or hide table outer frame.
    pub fn table_outer_frame(mut self, enabled: bool) -> Self {
        self.table_outer_frame = enabled;
        self
    }

    /// Show or hide vertical column separators between table cells.
    pub fn table_column_separators(mut self, enabled: bool) -> Self {
        self.table_column_separators = enabled;
        self
    }

    /// Set horizontal row separator mode.
    pub fn table_row_separators(mut self, mode: TableRowSeparators) -> Self {
        self.table_row_separators = mode;
        self
    }

    /// Set horizontal table cell padding (left and right).
    pub fn table_cell_padding(mut self, padding: u16) -> Self {
        self.table_cell_padding = padding;
        self
    }

    /// Set border glyph variant used for table lines.
    pub fn table_border_variant(mut self, variant: BorderStyle) -> Self {
        self.table_border_variant = variant;
        self
    }

    /// Set style applied to table borders (color/emphasis).
    pub fn table_border_style(mut self, style: Style) -> Self {
        self.edit_doc_styles().table_border_style = style;
        self
    }

    /// Set the base text style.
    pub fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    /// Set the hover style.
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

    /// Set hover style slot directly for composite forwarding.
    pub fn hover_style_slot(mut self, slot: StyleSlot) -> Self {
        self.hover_style = slot;
        self
    }

    /// Set the focus chrome style.
    pub fn focus_style(mut self, style: Style) -> Self {
        self.focus_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's focus style with additional fields.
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

    /// Set the focused content text style.
    pub fn focus_content_style(mut self, style: Style) -> Self {
        self.focus_content_style = style;
        self
    }

    /// Set the selection style.
    pub fn selection_style(mut self, style: Style) -> Self {
        self.selection_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's selection style with additional fields.
    pub fn extend_selection_style(mut self, style: Style) -> Self {
        self.selection_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit selection style from the active theme.
    pub fn inherit_selection_style(mut self) -> Self {
        self.selection_style = StyleSlot::Inherit;
        self
    }

    /// Set selection style slot directly for composite forwarding.
    pub fn selection_style_slot(mut self, slot: StyleSlot) -> Self {
        self.selection_style = slot;
        self
    }

    /// Replace the document-element styles.
    ///
    /// `styles` is used exactly as given; the theme's document styles no longer
    /// apply. Shortcuts such as [`Self::code_block_style`] instead patch a single
    /// element over the theme.
    pub fn doc_styles(mut self, styles: DocumentStyles) -> Self {
        self.doc_styles = DocumentStyleSource::Exact(Rc::new(styles));
        self
    }

    /// Set style applied to code block rows.
    ///
    /// Useful for setting code block background and default foreground when
    /// syntax highlighting is disabled.
    pub fn code_block_style(mut self, style: Style) -> Self {
        self.edit_doc_styles().code_block_style = style;
        self
    }

    /// Set style applied to code block language header rows.
    pub fn code_block_header_style(mut self, style: Style) -> Self {
        self.edit_doc_styles().code_block_header_style = style;
        self
    }

    /// Set the width of fenced code-block background rectangles.
    ///
    /// `Length::Flex(1)` (the default) stretches each code block across the
    /// available content width; `Length::Auto` hugs the widest line (including
    /// the language header when enabled); `Length::Px(n)` and
    /// `Length::Percent(p)` size the rectangle to a fixed column count or
    /// fraction of the available width while wrapping, and act as minimum
    /// widths with `wrap(false)`, where long lines cannot shrink.
    pub fn code_block_width(mut self, width: impl Into<Length>) -> Self {
        self.code_block_width = width.into();
        self
    }

    /// Set vertical padding rendered above and below fenced code blocks.
    pub fn code_block_padding(mut self, padding: CodeBlockPadding) -> Self {
        self.code_block_padding = padding;
        self
    }

    /// Set the blank columns between a fenced code block's edge and its code.
    ///
    /// Applies on the left, and on the right too for decorated blocks
    /// (padding, a header, or a non-`Flex` width). Insets fit inside the
    /// block's width and shrink until the widest character fits. Default: `1`.
    pub fn code_block_inset(mut self, cols: u16) -> Self {
        self.code_block_inset = cols;
        self
    }

    /// Set the language header style rendered at the top of fenced code blocks.
    pub fn code_block_header(mut self, header: CodeBlockHeader) -> Self {
        self.code_block_header = header;
        self
    }

    /// Set explicit scroll offset (controlled mode).
    pub fn scroll_offset(mut self, offset: usize) -> Self {
        self.scroll_offset = Some(offset);
        self
    }

    /// Scroll to the given source line (for scroll sync).
    pub fn scroll_to_source_line(mut self, line: usize) -> Self {
        self.scroll_to_source_line = Some(line);
        self
    }

    /// Set how [`Self::scroll_to_source_line`] targets are applied.
    pub fn scroll_behavior(mut self, behavior: ScrollBehavior) -> Self {
        self.scroll_behavior = behavior;
        self
    }

    /// Smoothly animate [`Self::scroll_to_source_line`] targets with `transition`.
    pub fn scroll_transition(mut self, transition: TransitionConfig) -> Self {
        self.scroll_behavior = ScrollBehavior::smooth(transition);
        self
    }

    /// Show or hide the vertical scrollbar.
    pub fn scrollbar(mut self, show: bool) -> Self {
        self.scrollbar = show;
        self
    }

    /// Set scrollbar configuration.
    pub fn scrollbar_config(mut self, config: ScrollbarConfig) -> Self {
        self.scrollbar_config = config;
        self
    }

    /// Show or hide the horizontal scrollbar (only effective when `wrap` is `false`).
    pub fn h_scrollbar(mut self, show: bool) -> Self {
        self.h_scrollbar = show;
        self
    }

    /// Set the horizontal scrollbar rendering style.
    pub fn h_scrollbar_variant(mut self, variant: ScrollbarVariant) -> Self {
        self.h_scrollbar_variant = variant;
        self
    }

    /// Set the horizontal scrollbar thumb character.
    pub fn h_scrollbar_thumb(mut self, c: char) -> Self {
        self.h_scrollbar_thumb = Some(c);
        self
    }

    /// Set a custom gutter column.
    ///
    /// `lines` is indexed by logical line (0-based). Continuation visual lines
    /// show an empty gutter. `col_width` is the fixed column width reserved;
    /// when > 0 it overrides the `line_numbers` gutter width everywhere.
    pub fn gutter_lines(
        mut self,
        lines: Arc<Vec<Vec<crate::style::Span>>>,
        col_width: u16,
    ) -> Self {
        self.gutter_lines = Some(lines);
        self.gutter_col_width = col_width;
        self
    }

    /// Mark source lines on the adjacent left border or splitter. The function
    /// receives a zero-based source line and the active theme. Return `None` to
    /// leave a line unmarked. Wrapped lines carry the bar through each row.
    ///
    /// The bar uses no layout space. Without an edge it can use an empty cell
    /// in the gutter. Use [`Self::gutter_inset`] with line numbers to provide one.
    pub fn line_bar(
        mut self,
        color: impl Fn(usize, &crate::Theme) -> Option<crate::Color> + 'static,
    ) -> Self {
        self.line_bar = Some(Rc::new(color));
        self
    }

    /// Reserve empty cells before the gutter / line numbers.
    pub fn gutter_inset(mut self, inset: u16) -> Self {
        self.gutter_gap = inset;
        self
    }

    /// Set logical source-line indices (0-based) to exclude from clipboard copy.
    pub fn copy_excluded_source_lines(mut self, indices: Arc<Vec<usize>>) -> Self {
        self.copy_excluded_source_lines = Some(indices);
        self
    }

    /// Enable or disable mouse wheel scrolling.
    pub fn scroll_wheel(mut self, enabled: bool) -> Self {
        self.scroll_wheel = enabled;
        self
    }

    /// Override the app-wide mouse wheel step multiplier for this document view.
    pub fn scroll_wheel_multiplier(mut self, multiplier: u16) -> Self {
        self.scroll_wheel_multiplier = Some(multiplier.max(1));
        self
    }

    /// Set whether the widget is focusable.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable = focusable;
        self
    }

    /// Control whether the widget participates in tab traversal.
    pub fn tab_stop(mut self, tab_stop: bool) -> Self {
        self.tab_stop = tab_stop;
        self
    }

    /// Set the callback fired when the widget gains focus.
    pub fn on_focus(mut self, cb: Callback<()>) -> Self {
        self.on_focus = Some(cb);
        self
    }

    /// Set the callback fired when the widget loses focus.
    pub fn on_blur(mut self, cb: Callback<()>) -> Self {
        self.on_blur = Some(cb);
        self
    }

    /// Enable or disable word/line selection on double/triple click.
    ///
    /// When `false`, double and triple clicks behave as single clicks
    /// (no word or line selection). Drag-to-select remains unaffected.
    pub fn multi_click_select(mut self, enabled: bool) -> Self {
        self.multi_click_select = enabled;
        self
    }

    /// Set how triple-click expands selection.
    pub fn triple_click_mode(mut self, mode: crate::widgets::TripleClickSelectionMode) -> Self {
        self.triple_click_mode = mode;
        self
    }

    /// Forward clicks to a wrapping [`MouseRegion`](crate::widgets::MouseRegion)
    /// while keeping drag-to-select.
    ///
    /// When `true`, a click positions the cursor and sets up the drag anchor
    /// as usual, and then also fires the nearest enabled `MouseRegion`
    /// ancestor's `on_click` handler - without requiring `capture_click(true)`
    /// on the region. If `on_click` is also set, link clicks still go to the
    /// document callback and non-link clicks pass through to the ancestor.
    pub fn passthrough_clicks(mut self, passthrough: bool) -> Self {
        self.passthrough_clicks = passthrough;
        self
    }

    /// Set the scroll event callback.
    pub fn on_scroll(mut self, cb: Callback<ScrollEvent>) -> Self {
        self.on_scroll = Some(cb);
        self
    }

    /// Handle a right-button press without changing selection or focus.
    /// The handler owns the full gesture. Mouse coordinates anchor an application-owned popup.
    pub fn on_context_menu(
        mut self,
        cb: Callback<(DocumentClickEvent, crate::core::event::MouseEvent)>,
    ) -> Self {
        self.on_context_menu = Some(cb);
        self
    }

    /// Set the click event callback.
    ///
    /// For the common "just open the URL" case when a link span was hit, see
    /// [`crate::callbacks::open_document_link`].
    pub fn on_click(mut self, cb: Callback<DocumentClickEvent>) -> Self {
        self.on_click = Some(cb);
        self
    }

    /// Show a tooltip over parts of the document that hide information: an icon-only code-block
    /// header ([`CodeBlockHeader::Icon`]) names its language, and a link whose text differs from
    /// its target shows the URL. `config` sets the tooltip's timing, surface and placement.
    pub fn tooltips(mut self, config: crate::widgets::TooltipConfig) -> Self {
        self.tooltips = Some(config);
        self
    }

    /// Set the text selection callback.
    pub fn on_select(mut self, cb: Callback<DocumentSelectEvent>) -> Self {
        self.on_select = Some(cb);
        self
    }

    /// Set the keyboard handler.
    pub fn on_key(mut self, cb: KeyHandler) -> Self {
        self.on_key = Some(cb);
        self
    }

    /// Set the shared selection group id.
    ///
    /// `DocumentView`s under the same `ScrollView` that share this value
    /// participate in cross-widget linear selection and unified copy.
    pub fn shared_selection_id(mut self, id: impl Into<Arc<str>>) -> Self {
        self.shared_selection_id = Some(id.into());
        self
    }

    /// Set the syntax highlighting strategy for code blocks.
    #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
    pub fn code_syntax_strategy(
        mut self,
        strategy: impl crate::widgets::TextAreaColorStrategy + 'static,
    ) -> Self {
        self.code_syntax_strategy = Some(Rc::new(strategy));
        self
    }

    #[cfg(feature = "markdown")]
    fn with_default_code_strategy(self) -> Self {
        #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
        if self.code_syntax_strategy.is_none() {
            #[cfg(feature = "syntax-syntect")]
            return self.code_syntax_strategy(
                crate::widgets::SyntectStrategy::default().default_theme("One Dark (Atom)"),
            );
            #[cfg(not(feature = "syntax-syntect"))]
            {
                thread_local! {
                    static DEFAULT: Rc<dyn crate::widgets::TextAreaColorStrategy> =
                        Rc::new(crate::widgets::LipanSyntax::default());
                }
                let mut doc = self;
                doc.code_syntax_strategy = Some(DEFAULT.with(Rc::clone));
                return doc;
            }
        }
        self
    }

    #[cfg(feature = "markdown")]
    fn shared_default_markdown_formatter() -> Rc<dyn ContentFormatter> {
        thread_local! {
            static DEFAULT_MARKDOWN: Rc<dyn ContentFormatter> =
                Rc::new(MarkdownFormatter::default());
        }
        DEFAULT_MARKDOWN.with(Rc::clone)
    }

    #[cfg(feature = "markdown")]
    fn shared_markdown_content_type() -> Arc<str> {
        static MARKDOWN_CT: std::sync::OnceLock<Arc<str>> = std::sync::OnceLock::new();
        Arc::clone(MARKDOWN_CT.get_or_init(|| Arc::from("markdown")))
    }

    /// Use Markdown with default styles. An explicit code strategy wins,
    /// followed by Syntect when enabled, then LipanSyntax.
    #[cfg(feature = "markdown")]
    pub fn markdown(mut self) -> Self {
        self.formatter = Some(Self::shared_default_markdown_formatter());
        self.content_type = Some(Self::shared_markdown_content_type());
        self.with_default_code_strategy()
    }

    /// Convenience: set markdown formatting with a specific [`MarkdownSpacing`] policy.
    ///
    /// If the view already uses a [`MarkdownFormatter`], updates its spacing in
    /// place without discarding other settings such as `render_diagrams` or
    /// custom `styles`. Otherwise installs [`MarkdownFormatter::default()`] with
    /// the requested spacing.
    #[cfg(feature = "markdown")]
    pub fn markdown_spacing(mut self, spacing: MarkdownSpacing) -> Self {
        let updated_existing = if let Some(formatter_rc) = self.formatter.as_mut() {
            if let Some(md) = formatter_rc
                .as_ref()
                .as_any()
                .downcast_ref::<MarkdownFormatter>()
            {
                if md.spacing == spacing {
                    true
                } else {
                    if Rc::get_mut(formatter_rc).is_none() {
                        *formatter_rc = Rc::from(formatter_rc.clone_box());
                    }
                    if let Some(formatter) = Rc::get_mut(formatter_rc)
                        && let Some(md) = formatter.as_any_mut().downcast_mut::<MarkdownFormatter>()
                    {
                        md.spacing = spacing;
                        true
                    } else {
                        false
                    }
                }
            } else {
                false
            }
        } else {
            false
        };

        if !updated_existing {
            if spacing == MarkdownSpacing::BALANCED {
                self.formatter = Some(Self::shared_default_markdown_formatter());
            } else {
                self = self.formatter(MarkdownFormatter::default().spacing(spacing));
            }
            self.content_type = Some(Self::shared_markdown_content_type());
            self = self.with_default_code_strategy();
        }

        self
    }

    /// Render complete Markdown `diff` and `patch` fences with DiffView's
    /// alignment, syntax and word highlighting. Use with [`Self::markdown`].
    /// The default, unfinished fences and malformed patches retain ordinary
    /// code-block rendering. Split blocks copy as a single unified patch.
    #[cfg(all(feature = "markdown", feature = "diff-view"))]
    pub fn diff_blocks(mut self, mode: crate::widgets::DiffViewMode) -> Self {
        self.diff_block_mode = Some(mode);
        self
    }

    /// Show file line numbers inside [`Self::diff_blocks`] (default: true).
    /// Independent of the outer document's line numbers.
    #[cfg(all(feature = "markdown", feature = "diff-view"))]
    pub fn diff_block_line_numbers(mut self, show: bool) -> Self {
        self.diff_block_line_numbers = show;
        self
    }

    /// Toggle Mermaid diagram rendering on the active [`MarkdownFormatter`].
    ///
    /// Defaults to `true` via `.markdown()` / `.markdown_spacing(...)`. Set to
    /// `false` to render ```mermaid fences as plain code blocks. No effect
    /// if the current formatter is not a [`MarkdownFormatter`].
    #[cfg(feature = "markdown")]
    pub fn render_diagrams(mut self, enabled: bool) -> Self {
        if let Some(formatter_rc) = self.formatter.as_mut() {
            if Rc::get_mut(formatter_rc).is_none() {
                *formatter_rc = Rc::from(formatter_rc.clone_box());
            }
            if let Some(formatter) = Rc::get_mut(formatter_rc)
                && let Some(md) = formatter.as_any_mut().downcast_mut::<MarkdownFormatter>()
            {
                md.render_diagrams = enabled;
            }
        }
        self
    }
}

impl From<DocumentView> for Element {
    fn from(mut value: DocumentView) -> Self {
        if let Some(config) = value.tooltips.take() {
            return tooltips::document_tooltips(value, config);
        }
        Element::new(crate::core::element::ElementKind::DocumentView(Box::new(
            value,
        )))
    }
}

impl crate::layout::hash::LayoutHash for DocumentView {
    fn layout_hash(
        &self,
        hasher: &mut impl std::hash::Hasher,
        _recurse: &dyn Fn(&crate::core::element::Element) -> Option<u64>,
    ) -> Option<()> {
        // Content identity must survive `Arc` reallocation when `view()` rebuilds
        // the same string; use a lazily cached full-text fingerprint (computed once
        // per `DocumentView` instance, not on every hash call after caching).
        self.layout_content_fingerprint().hash(hasher);
        self.content_type.hash(hasher);
        self.image_resolver.as_ref().map(|r| r.id).hash(hasher);

        // Formatter geometry hash (stable across Rc recreations). Purely visual
        // theme changes must not invalidate layout hashing.
        self.formatter
            .as_ref()
            .map(|f| f.measure_cache_key())
            .hash(hasher);

        // Layout dimensions.
        self.width.hash(hasher);
        self.resolved_height().hash(hasher);
        self.wrap.hash(hasher);

        // Chrome that affects measured size.
        self.border.hash(hasher);
        self.padding.hash(hasher);
        self.scrollbar.hash(hasher);
        self.scrollbar_config.variant.hash(hasher);
        self.scrollbar_config.gap.hash(hasher);
        self.line_numbers.hash(hasher);
        self.line_number_mode.hash(hasher);
        self.min_line_number_width.hash(hasher);
        self.line_number_separator.hash(hasher);
        self.line_number_content_gap.hash(hasher);
        self.gutter_col_width.hash(hasher);
        self.gutter_gap.hash(hasher);
        self.peer_source_content_fingerprint().hash(hasher);

        #[cfg(feature = "diff-view")]
        if let Some(sync) = &self.split_wrap_sync {
            self.split_wrap_side.hash(hasher);
            self.split_wrap_side
                .and_then(|side| crate::widgets::diff_view::split_wrap_pane_widths(sync, side))
                .hash(hasher);
            crate::widgets::diff_view::split_wrap_scrollbar_cols_pair(sync).hash(hasher);
            crate::widgets::diff_view::split_wrap_layout_pass(sync).hash(hasher);
        }

        // Table & code-block layout properties that affect dimensions.
        self.table_wrap.hash(hasher);
        self.table_width_mode.hash(hasher);
        self.table_outer_frame.hash(hasher);
        self.table_column_separators.hash(hasher);
        self.table_row_separators.hash(hasher);
        self.table_cell_padding.hash(hasher);
        self.table_border_variant.hash(hasher);
        self.code_block_width.hash(hasher);
        self.code_block_padding.hash(hasher);
        self.code_block_header.hash(hasher);
        self.code_block_inset.hash(hasher);
        #[cfg(all(feature = "markdown", feature = "diff-view"))]
        (self.diff_block_mode, self.diff_block_line_numbers).hash(hasher);

        Some(())
    }
}
