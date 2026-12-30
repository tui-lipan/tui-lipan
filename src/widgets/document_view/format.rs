//! Content formatting types and traits for [`DocumentView`](super::DocumentView).
//!
//! The [`ContentFormatter`] trait transforms raw text into styled display blocks.
//! Unlike [`TextAreaColorStrategy`](crate::widgets::TextAreaColorStrategy), formatters
//! can **rewrite** content (e.g. strip markdown syntax) and produce structured blocks
//! (tables, code blocks, lists) rather than flat styled lines.

use std::any::{Any, TypeId};
use std::cell::RefCell;
#[cfg(feature = "markdown")]
use std::hash::BuildHasher;
use std::hash::{Hash, Hasher};
use std::rc::{Rc, Weak};

use rustc_hash::FxHasher;
use std::sync::Arc;

#[cfg(feature = "profiling-tracing")]
use tracing::trace_span;

use crate::style::{DiffPalette, Span, Style, Theme};

use super::diagram::ParsedDiagram;

// ─── Formatter trait ────────────────────────────────────────────────────────

/// Input data for content formatting.
#[derive(Clone, Copy, Debug)]
pub struct FormatInput<'a> {
    /// The full source text.
    pub value: &'a str,
    /// Optional content-type hint (e.g. `"markdown"`, `"log"`, file extension).
    pub content_type: Option<&'a str>,
    /// Effective document styles for theme-aware formatters.
    pub document_styles: Option<&'a DocumentStyles>,
}

/// Transforms raw text into a structured, styled document.
///
/// Implement this trait to provide custom rendering for any text format.
/// The framework ships [`PlainFormatter`] (no transformation) and, behind the
#[cfg_attr(
    feature = "markdown",
    doc = " `markdown` feature, [`MarkdownFormatter`](super::MarkdownFormatter)."
)]
#[cfg_attr(
    not(feature = "markdown"),
    doc = " `markdown` feature, `MarkdownFormatter`."
)]
pub trait ContentFormatter: Any {
    /// Transform source text into display-ready formatted blocks.
    fn format(&self, input: FormatInput<'_>) -> FormattedDocument;

    /// Transform source text into a geometry-only formatted document for
    /// measurement.
    ///
    /// The default falls back to [`Self::format`]. Override this when you can
    /// preserve line count / wrapping behavior without doing expensive visual
    /// styling work such as syntax highlighting.
    fn measure_format(&self, input: FormatInput<'_>) -> FormattedDocument {
        self.format(input)
    }

    /// Stable hash for cache invalidation.
    ///
    /// Return a value that changes when the formatter's configuration changes
    /// (e.g. style overrides, options). The default returns `0`, meaning
    /// "always re-format when the value changes".
    fn cache_key(&self) -> u64 {
        0
    }

    /// Stable hash for geometry-only measurement cache invalidation.
    ///
    /// Unlike [`Self::cache_key`], this should exclude purely cosmetic style
    /// changes that do not alter line count, wrapping, or measured width.
    /// The default falls back to `cache_key()` for custom formatters.
    fn measure_cache_key(&self) -> u64 {
        self.cache_key()
    }

    /// Downcast support for framework theme integration.
    fn as_any(&self) -> &dyn Any;

    /// Mutable downcast support for framework theme integration.
    fn as_any_mut(&mut self) -> &mut dyn Any;

    /// Clone into an owned `Box` for theme application when the formatter `Rc` is shared.
    ///
    /// Prefer `Box::new(self.clone())` when the concrete type is [`Clone`].
    fn clone_box(&self) -> Box<dyn ContentFormatter>;

    /// Called when a [`Theme`] is applied to a [`super::DocumentView`] during theme-provider
    /// expansion. Default is a no-op.
    ///
    /// With `syntax-syntect`, forward into a shared inner strategy the same way `ThemeProvider`
    /// does for [`TextArea`](crate::widgets::TextArea): call `apply_syntect_strategy_app_theme`
    /// on the inner `Rc` (re-exported at the crate root).
    ///
    /// ```ignore
    /// fn set_app_theme_if_absent(&mut self, theme: &Theme) {
    ///     apply_syntect_strategy_app_theme(&mut self.syntax, theme);
    /// }
    /// ```
    fn set_app_theme_if_absent(&mut self, _theme: &Theme) {}
}

// ─── Document model ─────────────────────────────────────────────────────────

/// A fully formatted document, ready for layout and rendering.
#[derive(Clone, Debug, Default)]
pub struct FormattedDocument {
    /// The top-level blocks in the document.
    pub blocks: Vec<FormattedBlock>,
}

/// A structural block in a formatted document.
#[derive(Clone, Debug)]
pub enum FormattedBlock {
    /// One or more styled text lines.
    Lines(Vec<FormattedLine>),
    /// A table with headers, rows, and column alignments.
    Table(FormattedTable),
    /// A fenced code block with optional language hint.
    CodeBlock(FormattedCodeBlock),
    /// A parsed Mermaid diagram block.
    Diagram(FormattedDiagramBlock),
    /// A horizontal rule / divider.
    HorizontalRule {
        /// Source line in the original text.
        source_line: usize,
    },
    /// A blockquote (can nest other blocks).
    BlockQuote(FormattedBlockQuote),
    /// An ordered or unordered list.
    List(FormattedList),
}

/// A single styled display line.
#[derive(Clone, Debug)]
pub struct FormattedLine {
    /// Styled segments for this line.
    pub spans: Vec<Span>,
    /// Which source line (0-indexed) this display line maps to.
    pub source_line: usize,
    /// Logical indent level (rendered as leading spaces by the widget).
    pub indent: u16,
    /// Clickable link ranges for this rendered line (byte offsets in concatenated span text).
    pub links: Vec<FormattedLink>,
}

impl FormattedLine {
    /// Mark a byte range of the concatenated span text as an image label
    /// with a clickable destination. Custom formatters can use this in both passes.
    pub fn image_link(mut self, range: std::ops::Range<usize>, url: impl Into<Arc<str>>) -> Self {
        self.links.push(FormattedLink {
            start: range.start,
            end: range.end,
            url: url.into(),
            is_image: true,
        });
        self
    }
}

/// Clickable link range within a formatted line.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FormattedLink {
    pub(crate) is_image: bool,
    /// Start byte offset (inclusive) in the rendered line text.
    pub start: usize,
    /// End byte offset (exclusive) in the rendered line text.
    pub end: usize,
    /// Link destination URL.
    pub url: Arc<str>,
}

/// Column alignment for table cells.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnAlign {
    /// Left-aligned (default).
    #[default]
    Left,
    /// Center-aligned.
    Center,
    /// Right-aligned.
    Right,
}

/// A formatted table block.
#[derive(Clone, Debug)]
pub struct FormattedTable {
    /// Header cells (one `Vec<Span>` per column).
    pub headers: Vec<Vec<Span>>,
    /// Data rows. Each row is a `Vec` of cells, each cell is `Vec<Span>`.
    pub rows: Vec<Vec<Vec<Span>>>,
    /// Per-column alignment.
    pub alignments: Vec<ColumnAlign>,
    /// Source line (0-indexed) where this table starts in the original text.
    pub source_line_start: usize,
}

/// A fenced code block.
#[derive(Clone, Debug)]
pub struct FormattedCodeBlock {
    /// Language hint (e.g. `"rust"`, `"python"`). `None` for plain code blocks.
    pub language: Option<Arc<str>>,
    /// Raw code text.
    pub code: Arc<str>,
    /// Source line (0-indexed) where this code block starts.
    pub source_line_start: usize,
}

/// A parsed diagram block with its original source text retained for copy/selection.
#[derive(Clone, Debug)]
pub struct FormattedDiagramBlock {
    /// Parsed diagram data.
    pub diagram: ParsedDiagram,
    /// Raw Mermaid source text.
    pub source_code: Arc<str>,
    /// Source line (0-indexed) where this fenced block starts.
    pub source_line_start: usize,
}

/// A blockquote container.
#[derive(Clone, Debug)]
pub struct FormattedBlockQuote {
    /// Nested blocks within the quote.
    pub blocks: Vec<FormattedBlock>,
    /// Nesting depth (1 = single `>`, 2 = `>> `, etc.).
    pub depth: u16,
    /// Source line (0-indexed) where this blockquote starts.
    pub source_line_start: usize,
}

/// An ordered or unordered list.
#[derive(Clone, Debug)]
pub struct FormattedList {
    /// Whether this is an ordered (numbered) list.
    pub ordered: bool,
    /// Start number for ordered lists (typically 1).
    pub start: usize,
    /// List items.
    pub items: Vec<FormattedListItem>,
    /// Source line (0-indexed) where this list starts.
    pub source_line_start: usize,
}

/// A single list item (can contain nested blocks).
#[derive(Clone, Debug)]
pub struct FormattedListItem {
    /// Content blocks within this item.
    pub content: Vec<FormattedBlock>,
    /// Source line (0-indexed) in the original text.
    pub source_line: usize,
}

// ─── Plain formatter (default, no-dep) ──────────────────────────────────────

/// A no-op formatter that wraps each line as a plain unstyled span.
///
/// This is the default when no [`ContentFormatter`] is provided to
/// [`DocumentView`](super::DocumentView).
#[derive(Clone, Debug, Default)]
pub struct PlainFormatter;

impl ContentFormatter for PlainFormatter {
    fn clone_box(&self) -> Box<dyn ContentFormatter> {
        Box::new(self.clone())
    }

    fn format(&self, input: FormatInput<'_>) -> FormattedDocument {
        let lines: Vec<FormattedLine> = if input.value.is_empty() {
            vec![FormattedLine {
                spans: vec![Span::new("")],
                source_line: 0,
                indent: 0,
                links: Vec::new(),
            }]
        } else {
            let line_count = crate::text::line_index::count_lines(input.value);
            let mut lines = Vec::with_capacity(line_count);
            for (i, line) in input.value.split('\n').enumerate() {
                lines.push(FormattedLine {
                    spans: vec![Span::new(line)],
                    source_line: i,
                    indent: 0,
                    links: Vec::new(),
                });
            }
            lines
        };

        FormattedDocument {
            blocks: vec![FormattedBlock::Lines(lines)],
        }
    }

    fn measure_cache_key(&self) -> u64 {
        0
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

// ─── Format cache ───────────────────────────────────────────────────────────

/// Cache key combining hashes of all formatter inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FormatCacheKey {
    pub value_hash: u64,
    formatter_type: TypeId,
    formatter_hash: u64,
    content_type_hash: u64,
    document_styles_hash: u64,
}

impl FormatCacheKey {
    pub(super) fn new(
        formatter: &dyn ContentFormatter,
        value: &str,
        content_type: Option<&str>,
        styles: &DocumentStyles,
    ) -> Self {
        Self::with_value_hash(formatter, hash_str(value), content_type, styles)
    }

    pub(super) fn with_value_hash(
        formatter: &dyn ContentFormatter,
        value_hash: u64,
        content_type: Option<&str>,
        styles: &DocumentStyles,
    ) -> Self {
        Self {
            value_hash,
            formatter_type: formatter.type_id(),
            formatter_hash: formatter.cache_key(),
            content_type_hash: content_type.map(hash_str).unwrap_or(0),
            document_styles_hash: hash_document_styles(styles),
        }
    }

    /// Only these formatters use the same representation for measurement and display.
    pub(super) fn shareable(formatter: &dyn ContentFormatter) -> bool {
        #[cfg(feature = "markdown")]
        if formatter.type_id() == TypeId::of::<super::MarkdownFormatter>() {
            return true;
        }
        formatter.type_id() == TypeId::of::<PlainFormatter>()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SharedFormatKey {
    Display(FormatCacheKey),
    Measure(u64),
    #[cfg(feature = "markdown")]
    MarkdownPrefix(FormatCacheKey),
}

/// Keep the source and checkpoint alive only as long as a consumer holds
/// the formatted blocks. The shared cache itself owns only weak references.
pub(crate) struct SharedDocument {
    document: FormattedDocument,
    #[cfg(feature = "markdown")]
    resume: Option<Box<(Arc<str>, super::format_markdown_stream::StreamCheckpoint)>>,
}

impl SharedDocument {
    fn new(document: FormattedDocument) -> Self {
        Self {
            document,
            #[cfg(feature = "markdown")]
            resume: None,
        }
    }
}

impl std::ops::Deref for SharedDocument {
    type Target = FormattedDocument;

    fn deref(&self) -> &Self::Target {
        &self.document
    }
}

type SharedFormats = crate::utils::gen_cache::GenerationalCache<
    SharedFormatKey,
    Weak<SharedDocument>,
    rustc_hash::FxBuildHasher,
>;

thread_local! {
    // Index live documents without retaining a history of streamed revisions.
    static SHARED_FORMATS: RefCell<SharedFormats> = RefCell::new(SharedFormats::new(64));
}

pub(super) fn shared_format(
    key: SharedFormatKey,
    formatter: &dyn ContentFormatter,
    value: &Arc<str>,
    content_type: Option<&str>,
    styles: Option<&DocumentStyles>,
) -> Rc<SharedDocument> {
    SHARED_FORMATS.with(|cache| {
        if let Some(doc) = cache.borrow().get(&key).and_then(Weak::upgrade) {
            return doc;
        }
        let input = FormatInput {
            value,
            content_type,
            document_styles: styles,
        };

        #[cfg(feature = "markdown")]
        if let SharedFormatKey::Display(mut prefix_key) = key
            && formatter.type_id() == TypeId::of::<super::MarkdownFormatter>()
            && let Some(markdown) = formatter
                .as_any()
                .downcast_ref::<super::MarkdownFormatter>()
            && let Some(start) = value.as_bytes().get(..512)
        {
            // The first bytes only identify a candidate. Check the entire
            // previous source before reusing its formatted prefix.
            prefix_key.value_hash = rustc_hash::FxBuildHasher.hash_one(start);
            let stream = SharedFormatKey::MarkdownPrefix(prefix_key);
            let previous = cache.borrow().get(&stream).and_then(Weak::upgrade);
            let prefix = previous.as_ref().and_then(|doc| {
                let (old, point) = doc.resume.as_deref()?;
                value
                    .starts_with(old.as_ref())
                    .then_some((&doc.document, point))
            });
            let (document, next) = markdown.format_stream(input, prefix);
            let doc = Rc::new(SharedDocument {
                document,
                resume: next.map(|point| Box::new((Arc::clone(value), point))),
            });
            if doc.resume.is_some() {
                cache.borrow_mut().insert(stream, Rc::downgrade(&doc));
            }
            cache.borrow_mut().insert(key, Rc::downgrade(&doc));
            return doc;
        }

        let document = if matches!(key, SharedFormatKey::Measure(_)) {
            formatter.measure_format(input)
        } else {
            formatter.format(input)
        };
        let doc = Rc::new(SharedDocument::new(document));
        cache.borrow_mut().insert(key, Rc::downgrade(&doc));
        doc
    })
}

#[derive(Clone)]
struct FormatCacheFastRefs {
    value: Arc<str>,
    content_type: Option<Arc<str>>,
    styles: Rc<DocumentStyles>,
    formatter: Option<Rc<dyn ContentFormatter>>,
}

#[derive(Clone)]
struct FormatCacheEntry {
    key: FormatCacheKey,
    doc: Rc<SharedDocument>,
    /// Pointer-identity fast-path refs, populated only for built-in formatters
    /// that cannot mutate through a shared `Rc`.
    fast: Option<FormatCacheFastRefs>,
}

/// Caches the last formatting result to avoid re-parsing on every frame.
#[derive(Clone, Default)]
pub(crate) struct FormatCache(Option<FormatCacheEntry>);

impl std::fmt::Debug for FormatCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("FormatCache")
            .field(&self.0.as_ref().map(|entry| entry.key))
            .finish()
    }
}

impl FormatCache {
    /// Resolve the current document using shared `Arc`/`Rc` handles, hitting in
    /// O(1) via pointer equality when inputs are unchanged for built-in formatters.
    pub fn resolve_shared(
        &mut self,
        formatter: Option<&Rc<dyn ContentFormatter>>,
        value: &Arc<str>,
        value_hash_hint: Option<u64>,
        content_type: Option<&Arc<str>>,
        document_styles: &Rc<DocumentStyles>,
    ) -> (FormatCacheKey, Rc<SharedDocument>) {
        #[cfg(feature = "profiling-tracing")]
        let _span = trace_span!("document_view.format_cache_update").entered();
        let formatter_ref: &dyn ContentFormatter = formatter
            .map(|f| f.as_ref())
            .unwrap_or(&PlainFormatter as &dyn ContentFormatter);
        let shareable = FormatCacheKey::shareable(formatter_ref);

        if shareable
            && let Some(entry) = &self.0
            && let Some(fast) = &entry.fast
            && Arc::ptr_eq(&fast.value, value)
            && Rc::ptr_eq(&fast.styles, document_styles)
            && match (&fast.content_type, content_type) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
            && match (&fast.formatter, formatter) {
                (None, None) => true,
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                _ => false,
            }
        {
            #[cfg(feature = "profiling-tracing")]
            tracing::trace!(target: "tui_lipan::perf", cache_hit = true);
            return (entry.key, Rc::clone(&entry.doc));
        }

        let new_key = match value_hash_hint {
            Some(vh) => FormatCacheKey::with_value_hash(
                formatter_ref,
                vh,
                content_type.map(|ct| ct.as_ref()),
                document_styles.as_ref(),
            ),
            None => FormatCacheKey::new(
                formatter_ref,
                value.as_ref(),
                content_type.map(|ct| ct.as_ref()),
                document_styles.as_ref(),
            ),
        };

        let make_fast = || {
            shareable.then(|| FormatCacheFastRefs {
                value: Arc::clone(value),
                content_type: content_type.map(Arc::clone),
                styles: Rc::clone(document_styles),
                formatter: formatter.map(Rc::clone),
            })
        };

        if let Some(entry) = &mut self.0
            && entry.key == new_key
        {
            #[cfg(feature = "profiling-tracing")]
            tracing::trace!(target: "tui_lipan::perf", cache_hit = true);
            entry.fast = make_fast();
            return (new_key, Rc::clone(&entry.doc));
        }

        #[cfg(feature = "profiling-tracing")]
        let _format_span = trace_span!("document_view.format").entered();
        let doc = if shareable {
            shared_format(
                SharedFormatKey::Display(new_key),
                formatter_ref,
                value,
                content_type.map(AsRef::as_ref),
                Some(document_styles),
            )
        } else {
            Rc::new(SharedDocument::new(formatter_ref.format(FormatInput {
                value,
                content_type: content_type.map(AsRef::as_ref),
                document_styles: Some(document_styles),
            })))
        };
        #[cfg(feature = "profiling-tracing")]
        tracing::trace!(
            target: "tui_lipan::perf",
            cache_hit = false,
            bytes = value.len(),
            has_content_type = content_type.is_some()
        );
        self.0 = Some(FormatCacheEntry {
            key: new_key,
            doc: Rc::clone(&doc),
            fast: make_fast(),
        });
        (new_key, doc)
    }
}

fn hash_str(s: &str) -> u64 {
    let mut hasher = FxHasher::default();
    s.hash(&mut hasher);
    hasher.finish()
}

fn hash_document_styles(styles: &DocumentStyles) -> u64 {
    let mut hasher = FxHasher::default();
    styles.heading_styles.hash(&mut hasher);
    styles.code_inline_style.hash(&mut hasher);
    styles.code_block_style.hash(&mut hasher);
    styles.code_block_header_style.hash(&mut hasher);
    styles.emphasis_style.hash(&mut hasher);
    styles.strong_style.hash(&mut hasher);
    styles.strikethrough_style.hash(&mut hasher);
    styles.link_style.hash(&mut hasher);
    styles.blockquote_bar_style.hash(&mut hasher);
    styles.table_border_style.hash(&mut hasher);
    styles.table_header_style.hash(&mut hasher);
    styles.hr_style.hash(&mut hasher);
    styles.list_item_style.hash(&mut hasher);
    styles.list_enumeration_style.hash(&mut hasher);
    styles.diagram_node_fill_style.hash(&mut hasher);
    styles.diagram_node_border_style.hash(&mut hasher);
    styles.diagram_node_label_style.hash(&mut hasher);
    styles.diagram_edge_style.hash(&mut hasher);
    styles.diagram_muted_style.hash(&mut hasher);
    styles.diff_palette.hash(&mut hasher);
    styles.file_icons.hash(&mut hasher);
    hasher.finish()
}

// ─── Style defaults for formatted elements ──────────────────────────────────

/// Default styles for document elements, used by formatters and the renderer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocumentStyles {
    /// Heading styles (h1 through h6).
    pub heading_styles: [Style; 6],
    /// Inline code style (e.g. `` `code` ``).
    pub code_inline_style: Style,
    /// Code block background/text style.
    pub code_block_style: Style,
    /// Code block language header style.
    pub code_block_header_style: Style,
    /// *Emphasis* (italic) style.
    pub emphasis_style: Style,
    /// **Strong** (bold) style.
    pub strong_style: Style,
    /// ~~Strikethrough~~ style.
    pub strikethrough_style: Style,
    /// Link style (typically underlined + colored).
    pub link_style: Style,
    /// Blockquote left-bar decoration style.
    pub blockquote_bar_style: Style,
    /// Table border (box-drawing) style.
    pub table_border_style: Style,
    /// Table header text style.
    pub table_header_style: Style,
    /// Horizontal rule style.
    pub hr_style: Style,
    /// Unordered list bullet point style.
    pub list_item_style: Style,
    /// Ordered list enumeration number style.
    pub list_enumeration_style: Style,
    /// Diagram node fill style.
    pub diagram_node_fill_style: Style,
    /// Diagram node border style.
    pub diagram_node_border_style: Style,
    /// Diagram node label style.
    pub diagram_node_label_style: Style,
    /// Diagram edge style.
    pub diagram_edge_style: Style,
    /// Diagram muted style for auxiliary glyphs (sequence lifelines, etc.).
    pub diagram_muted_style: Style,
    /// Diff palette used to colorize fenced ` ```diff ` / ` ```patch ` code blocks.
    pub diff_palette: DiffPalette,
    /// File icon color palette used by code-block language headers.
    pub file_icons: crate::style::FileIconPalette,
}

impl DocumentStyles {
    pub(crate) fn from_theme(theme: &Theme) -> Self {
        Self {
            heading_styles: theme.document.heading_styles,
            code_inline_style: theme.document.code_inline,
            code_block_style: theme.document.code_block,
            code_block_header_style: theme.document.code_block_header,
            emphasis_style: theme.document.emphasis,
            strong_style: theme.document.strong,
            strikethrough_style: theme.document.strikethrough,
            link_style: theme.document.link,
            blockquote_bar_style: theme.document.blockquote_bar,
            table_border_style: theme.document.table_border,
            table_header_style: theme.document.table_header,
            hr_style: theme.document.hr,
            list_item_style: theme.document.list_item,
            list_enumeration_style: theme.document.list_enumeration,
            diagram_node_fill_style: theme.document.diagram_node_fill_style,
            diagram_node_border_style: theme.document.diagram_node_border_style,
            diagram_node_label_style: theme.document.diagram_node_label_style,
            diagram_edge_style: theme.document.diagram_edge_style,
            diagram_muted_style: theme.document.diagram_muted_style,
            diff_palette: theme.diff,
            file_icons: theme.file_icons,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    use crate::core::element::Element;
    use crate::style::apply_document_theme_carve_out;
    use crate::widgets::{DocumentView, ThemeProvider};

    fn as_lines(document: FormattedDocument) -> Vec<FormattedLine> {
        let mut blocks = document.blocks;
        assert_eq!(blocks.len(), 1);
        match blocks.remove(0) {
            FormattedBlock::Lines(lines) => lines,
            other => panic!("expected FormattedBlock::Lines, got {other:?}"),
        }
    }

    #[test]
    fn format_cache_reuses_unchanged_text_and_invalidates_on_change() {
        let mut cache = FormatCache::default();
        let styles = Rc::new(DocumentStyles::default());
        let hello = Arc::from("hello");
        let (_, first) = cache.resolve_shared(None, &hello, None, None, &styles);
        let (_, same) = cache.resolve_shared(None, &hello, None, None, &styles);
        assert!(Rc::ptr_eq(&first, &same));
        let (_, rebuilt) = cache.resolve_shared(None, &Arc::from("hello"), None, None, &styles);
        assert!(Rc::ptr_eq(&first, &rebuilt));
        let (_, changed) =
            cache.resolve_shared(None, &Arc::from("hello world"), None, None, &styles);
        assert_eq!(
            as_lines((*changed).clone())[0].spans[0].content.as_ref(),
            "hello world"
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_keeps_inherited_and_explicit_heading_styles_separate() {
        let inherited = DocumentStyles {
            heading_styles: [Style::new().bold(); 6],
            ..DocumentStyles::default()
        };
        let custom = DocumentStyles {
            list_item_style: Style::new().underline(),
            ..DocumentStyles::default()
        };
        let mut cache = FormatCache::default();
        let inherited = Rc::new(inherited);
        let title = Arc::from("# Title");
        for styles in [DocumentStyles::default(), custom] {
            let formatter: Rc<dyn ContentFormatter> =
                Rc::new(crate::MarkdownFormatter::default().styles(styles));
            let (_, doc) = cache.resolve_shared(Some(&formatter), &title, None, None, &inherited);
            let expected = formatter.format(FormatInput {
                value: "# Title",
                content_type: None,
                document_styles: Some(&inherited),
            });
            assert_eq!(
                as_lines((*doc).clone())[0].spans,
                as_lines(expected)[0].spans
            );
        }
    }

    #[derive(Clone)]
    struct RecordingFormatter {
        flag: Arc<AtomicBool>,
    }

    impl ContentFormatter for RecordingFormatter {
        fn clone_box(&self) -> Box<dyn ContentFormatter> {
            Box::new(self.clone())
        }

        fn format(&self, input: FormatInput<'_>) -> FormattedDocument {
            PlainFormatter.format(input)
        }

        fn set_app_theme_if_absent(&mut self, _theme: &Theme) {
            self.flag.store(true, Ordering::SeqCst);
        }

        fn as_any(&self) -> &dyn Any {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn Any {
            self
        }
    }

    #[test]
    fn theme_provider_invokes_formatter_set_app_theme_when_rc_unique() {
        let flag = Arc::new(AtomicBool::new(false));
        let el: Element = ThemeProvider::new(Theme::default())
            .child(DocumentView::new("hello").formatter(RecordingFormatter { flag: flag.clone() }))
            .into();
        let _ = apply_document_theme_carve_out(&Theme::default(), el);
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn theme_provider_invokes_formatter_set_app_theme_when_formatter_rc_shared() {
        let flag = Arc::new(AtomicBool::new(false));
        let dv = DocumentView::new("hello").formatter(RecordingFormatter { flag: flag.clone() });
        // Second strong ref to the formatter Rc: theme path must clone_box then set_app_theme.
        let _share = dv.clone();
        let el: Element = ThemeProvider::new(Theme::default()).child(dv).into();
        let _ = apply_document_theme_carve_out(&Theme::default(), el);
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn theme_provider_preserves_theme_document_styles_when_code_block_style_overridden() {
        let custom_bg = crate::style::Color::hex_u24(0x161B26);
        let theme = Theme::one_dark();
        let dv = DocumentView::new("# Heading\n\n```rust\nlet x = 1;\n```")
            .code_block_style(Style::new().bg(custom_bg));
        let el: Element = ThemeProvider::new(theme.clone()).child(dv).into();
        let baked = apply_document_theme_carve_out(&theme, el);
        let crate::core::element::ElementKind::ThemeProvider(tp) = baked.kind else {
            panic!("expected ThemeProvider");
        };
        let crate::core::element::ElementKind::DocumentView(dv) = tp.child.kind else {
            panic!("expected DocumentView");
        };

        let styles = dv.doc_styles.into_styles();
        assert_eq!(styles.code_block_style.bg, Some(custom_bg.into()));
        assert_eq!(styles.heading_styles, theme.document.heading_styles);
        assert_eq!(
            styles.code_block_header_style,
            theme.document.code_block_header
        );
        assert_eq!(styles.file_icons, theme.file_icons);
    }

    #[test]
    fn inherited_document_styles_resolve_transforms_within_each_theme_scope() {
        fn code_style(el: &Element) -> Style {
            let crate::core::element::ElementKind::DocumentView(dv) = &el.kind else {
                panic!("expected DocumentView");
            };
            dv.doc_styles.clone().into_styles().code_block_style
        }

        let mut outer = Theme::one_dark();
        outer.document.code_block = Style::new()
            .bg(crate::style::Color::rgb(10, 20, 30))
            .lighten_by(0.5);
        let mut inner = outer.clone();
        inner.document.code_block = Style::new().bold();
        let doc = DocumentView::new("example");
        let el = crate::widgets::VStack::new()
            .child(doc.clone())
            .child(ThemeProvider::new(inner).child(doc.clone()))
            .child(doc);
        let baked = apply_document_theme_carve_out(&outer, el.into());
        let children = baked.kind.children();
        let expected = outer.document.code_block.patch(Style::new());
        assert_eq!(code_style(children[0]), expected);
        assert_eq!(
            code_style(children[1].kind.children()[0]),
            Style::new().bold()
        );
        assert_eq!(code_style(children[2]), expected);
    }

    #[test]
    fn theme_provider_keeps_explicit_doc_styles_exactly() {
        let theme = Theme::one_dark();
        let custom = DocumentStyles {
            code_block_style: Style::new().bg(crate::style::Color::hex_u24(0x161B26)),
            ..DocumentStyles::default()
        };
        let dv = DocumentView::new("*hi*").doc_styles(custom.clone());
        let el: Element = ThemeProvider::new(theme.clone()).child(dv).into();
        let baked = apply_document_theme_carve_out(&theme, el);
        let crate::core::element::ElementKind::ThemeProvider(tp) = baked.kind else {
            panic!("expected ThemeProvider");
        };
        let crate::core::element::ElementKind::DocumentView(dv) = tp.child.kind else {
            panic!("expected DocumentView");
        };

        assert_eq!(*dv.doc_styles.into_styles(), custom);
    }

    #[test]
    fn plain_formatter_empty_input_produces_single_empty_line() {
        let formatter = PlainFormatter;
        let lines = as_lines(formatter.format(FormatInput {
            value: "",
            content_type: None,
            document_styles: None,
        }));

        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].source_line, 0);
        assert_eq!(lines[0].spans.len(), 1);
        assert_eq!(lines[0].spans[0].content.as_ref(), "");
    }

    #[test]
    fn plain_formatter_splits_lines_and_keeps_empty_middle_lines() {
        let formatter = PlainFormatter;
        let lines = as_lines(formatter.format(FormatInput {
            value: "alpha\n\nbeta",
            content_type: None,
            document_styles: None,
        }));

        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0].spans[0].content.as_ref(), "alpha");
        assert_eq!(lines[1].spans[0].content.as_ref(), "");
        assert_eq!(lines[2].spans[0].content.as_ref(), "beta");
        assert_eq!(lines[0].source_line, 0);
        assert_eq!(lines[1].source_line, 1);
        assert_eq!(lines[2].source_line, 2);
    }

    #[test]
    fn plain_formatter_preserves_trailing_newline_as_empty_last_line() {
        let formatter = PlainFormatter;
        let lines = as_lines(formatter.format(FormatInput {
            value: "alpha\n",
            content_type: None,
            document_styles: None,
        }));

        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].spans[0].content.as_ref(), "alpha");
        assert_eq!(lines[1].spans[0].content.as_ref(), "");
        assert_eq!(lines[1].source_line, 1);
    }
}
