//! Diff view widget.

mod algorithm;
mod formatter;
mod render;
mod strategy;
mod types;
pub(crate) mod wrap_sync;

pub(crate) use formatter::*;
pub(crate) use render::*;
pub(crate) use strategy::*;
pub use types::*;
pub(crate) use wrap_sync::*;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

use crate::callback::Callback;
use crate::core::element::Element;
use crate::style::{Color, DiffPalette, Length, Style, StyleSlot};
use crate::widgets::{
    Divider, DocumentView, Frame, HStack, ScrollEvent, ScrollView, TextArea, VStack,
};
use rustc_hash::FxHasher;
use std::rc::Rc;
use std::sync::Arc;

// ── DiffData cache ───────────────────────────────────────────────────────────

const PANE_DATA_CACHE_LIMIT: usize = 2048;
const DIFF_GUTTER_SPANS_CACHE_LIMIT: usize = 4096;
/// Bound for the content- and pointer-keyed `DiffData` caches. The live working
/// set is the currently visible diffs (small), so a long session that scrolls
/// through many distinct files would otherwise grow these unbounded. Clear-on-
/// overflow (matching `PANE_DATA_CACHE`) caps memory; the only cost on overflow
/// is re-parsing a diff on next view, which happens off the resize hot path.
const DIFF_DATA_CACHE_LIMIT: usize = 2048;

// Global cache for `DiffData` results.  Keyed on source contents + config so
// repeated element rebuilds (e.g. during scroll/viewport metadata updates) skip
// expensive diff/patch parsing without risking stale collision hits.
thread_local! {
    static DIFF_DATA_CACHE: RefCell<HashMap<u64, Arc<DiffData>>> =
        RefCell::new(HashMap::new());
    static PATCH_DIFF_DATA_PTR_CACHE: RefCell<HashMap<PatchDiffDataPtrKey, Arc<DiffData>>> =
        RefCell::new(HashMap::new());
    static PANE_DATA_CACHE: RefCell<HashMap<(PaneCacheKey, u64), PaneCacheEntry>> =
        RefCell::new(HashMap::new());
}

fn diff_data_cache_key(before: &str, after: &str, config: &DiffDataConfig) -> u64 {
    let mut h = FxHasher::default();
    0u8.hash(&mut h);
    before.hash(&mut h);
    after.hash(&mut h);
    config.hash(&mut h);
    h.finish()
}

fn patch_diff_data_cache_key(patch: &str, config: &DiffDataConfig) -> u64 {
    let mut h = FxHasher::default();
    1u8.hash(&mut h);
    patch.hash(&mut h);
    config.hash(&mut h);
    h.finish()
}

#[derive(Clone)]
struct PatchDiffDataPtrKey {
    patch: Arc<str>,
    config: DiffDataConfig,
}

impl PartialEq for PatchDiffDataPtrKey {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.patch, &other.patch) && self.config == other.config
    }
}

impl Eq for PatchDiffDataPtrKey {}

impl Hash for PatchDiffDataPtrKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.patch.as_ptr().hash(state);
        self.patch.len().hash(state);
        self.config.hash(state);
    }
}

fn cached_diff_data(before: &str, after: &str, config: DiffDataConfig) -> Arc<DiffData> {
    let key = diff_data_cache_key(before, after, &config);
    DIFF_DATA_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(data) = map.get(&key) {
            return Arc::clone(data);
        }
        let data = Arc::new(DiffData::with_config(before, after, config));
        if map.len() >= DIFF_DATA_CACHE_LIMIT {
            map.clear();
        }
        map.insert(key, Arc::clone(&data));
        data
    })
}

pub(crate) fn cached_patch_diff_data(patch: Arc<str>, config: DiffDataConfig) -> Arc<DiffData> {
    let ptr_key = PatchDiffDataPtrKey {
        patch: Arc::clone(&patch),
        config: config.clone(),
    };
    if let Some(data) =
        PATCH_DIFF_DATA_PTR_CACHE.with(|cache| cache.borrow().get(&ptr_key).cloned())
    {
        return data;
    }

    let content_key = patch_diff_data_cache_key(patch.as_ref(), &config);
    let data = DIFF_DATA_CACHE.with(|cache| {
        let mut map = cache.borrow_mut();
        if let Some(data) = map.get(&content_key) {
            return Arc::clone(data);
        }
        let data = Arc::new(DiffData::from_patch_with_config(patch.as_ref(), config));
        if map.len() >= DIFF_DATA_CACHE_LIMIT {
            map.clear();
        }
        map.insert(content_key, Arc::clone(&data));
        data
    });
    PATCH_DIFF_DATA_PTR_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.len() >= DIFF_DATA_CACHE_LIMIT && !cache.contains_key(&ptr_key) {
            cache.clear();
        }
        cache.insert(ptr_key, Arc::clone(&data));
    });
    data
}

#[cfg(feature = "syntax-syntect")]
use crate::widgets::SyntectStrategy;
use crate::widgets::TextAreaColorStrategy;

/// Cache key for per-pane derived data (numbered render, gutter, excluded lines).
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct PaneCacheKey {
    diff_hash: u64,
    mode: DiffViewMode,
    pane: DiffPane,
    line_numbers: bool,
    min_digits: usize,
}

/// Cached per-pane data to avoid recomputing on every frame.
#[derive(Clone)]
pub(crate) struct PaneCacheEntry {
    key: PaneCacheKey,
    gutter_style_hash: u64,
    numbered_render: DiffRender,
    gutter_spans: DiffGutterSpans,
    gutter_col_width: u16,
    excluded_source_lines: Arc<Vec<usize>>,
    excluded_bytes: Arc<Vec<(usize, usize)>>,
    /// Which source lines the pane adds or removes, in words.
    changes: Arc<str>,
}

#[derive(Clone, Copy)]
pub(crate) struct PaneRenderOptions {
    mode: DiffViewMode,
    line_numbers: bool,
    min_digits: usize,
    style: DiffPalette,
    gutter_style_hash: u64,
}

/// A diff view widget with selectable rendering backends.
#[derive(Clone)]
pub struct DiffView {
    before: Arc<str>,
    after: Arc<str>,
    patch: Option<Arc<str>>,
    mode: DiffViewMode,
    backend: DiffViewBackend,
    backend_explicit: bool,
    width_override: Option<Length>,
    height_override: Option<Length>,
    editable: bool,
    wrap_override: Option<bool>,
    line_numbers_override: Option<bool>,
    min_line_number_width_override: Option<u8>,
    gutter_inset_override: Option<u16>,
    scrollbar_override: Option<bool>,
    h_scrollbar_override: Option<bool>,
    focusable_override: Option<bool>,
    outer_border: bool,
    pane_border: bool,
    highlight_full_width: bool,
    change_bar: bool,
    single_scrollbar: bool,
    join_frame: bool,
    vertical_separator: bool,
    vertical_separator_char: char,
    vertical_separator_style: Style,
    scroll_offset: Option<usize>,
    scroll_to_hunk: Option<usize>,
    scroll_to_anchor: Option<DiffLineAnchor>,
    on_scroll: Option<Callback<DiffScrollEvent>>,
    on_line_click: Option<Callback<DiffLineClickEvent>>,
    on_context_menu: Option<Callback<(DiffLineClickEvent, crate::core::event::MouseEvent)>>,
    on_line_range_select: Option<Callback<DiffLineRangeEvent>>,
    line_range_style: StyleSlot,
    on_context_separator_click: Option<Callback<DiffContextSeparatorEvent>>,
    context_separator_hover_style: Option<Style>,
    text_area: TextArea,
    document_view: DocumentView,
    diff_style: DiffPalette,
    prefixes: DiffPrefixes,
    show_prefixes: bool,
    word_diff: bool,
    trim_common_indent: bool,
    shared_selection_id: Option<Arc<str>>,
    language: Option<Arc<str>>,
    theme: Option<Arc<str>>,
    base_color_strategy: Option<Rc<dyn TextAreaColorStrategy>>,
    diff_data: Option<Arc<DiffData>>,
    context_lines: Option<usize>,
    show_context_separator: bool,
    context_separator_text: Arc<str>,
    context_separator_min_lines: usize,
    context_expand_lines: usize,
    expanded_contexts: Vec<DiffContextExpansion>,
    inline_blocks: Vec<DiffInlineBlock>,
    /// Per-pane data cache (avoids recomputing numbered render, gutter, excluded
    /// lines every frame). Keyed by (diff_hash, mode, pane, line_numbers, min_digits, style).
    pane_cache: RefCell<Vec<PaneCacheEntry>>,
}

impl DiffView {
    /// Create a new, empty diff view.
    pub fn new() -> Self {
        Self::new_internal("".into(), "".into(), None)
    }

    /// Set the "before" content of the diff.
    pub fn before(mut self, before: impl Into<Arc<str>>) -> Self {
        self.before = before.into();
        self
    }

    /// Set the "after" content of the diff.
    pub fn after(mut self, after: impl Into<Arc<str>>) -> Self {
        self.after = after.into();
        self
    }

    /// Set the diff content from a raw unified diff (patch) string.
    pub fn patch(mut self, patch: impl Into<Arc<str>>) -> Self {
        let patch = patch.into();
        self.text_area = self.text_area.value("");
        self.document_view = self.document_view.value("");
        self.before = "".into();
        self.after = "".into();
        self.diff_data = None;
        self.patch = Some(patch);
        self
    }

    /// Create a diff view for the given before/after text.
    pub fn with_content(before: impl Into<Arc<str>>, after: impl Into<Arc<str>>) -> Self {
        Self::new_internal(before.into(), after.into(), None)
    }

    /// Create a diff view from a raw unified diff (patch) string.
    ///
    /// This constructor is useful when you have a pre-computed patch (e.g. from
    /// git or an API) and want to display it with `DiffView` colors and
    /// formatting.
    pub fn from_patch(patch: impl Into<Arc<str>>) -> Self {
        Self::new().patch(patch)
    }

    fn new_internal(before: Arc<str>, after: Arc<str>, diff_data: Option<DiffData>) -> Self {
        let text_area = TextArea::new("")
            .read_only(true)
            .line_numbers(true)
            .wrap(false)
            .scrollbar(true)
            .h_scrollbar(true);
        let document_view = DocumentView::new("")
            .line_numbers(true)
            .wrap(false)
            .scrollbar(true)
            .h_scrollbar(true);
        Self {
            before,
            after,
            patch: None,
            mode: DiffViewMode::Split,
            backend: DiffViewBackend::TextArea,
            backend_explicit: false,
            width_override: None,
            height_override: None,
            editable: false,
            wrap_override: None,
            line_numbers_override: None,
            min_line_number_width_override: None,
            gutter_inset_override: None,
            scrollbar_override: None,
            h_scrollbar_override: None,
            focusable_override: None,
            outer_border: false,
            pane_border: true,
            highlight_full_width: false,
            change_bar: false,
            single_scrollbar: false,
            join_frame: false,
            vertical_separator: false,
            vertical_separator_char: '│',
            vertical_separator_style: Style::default(),
            scroll_offset: None,
            scroll_to_hunk: None,
            scroll_to_anchor: None,
            on_scroll: None,
            on_line_click: None,
            on_context_menu: None,
            on_line_range_select: None,
            line_range_style: StyleSlot::Inherit,
            on_context_separator_click: None,
            context_separator_hover_style: None,
            text_area,
            document_view,
            diff_style: DiffPalette::default(),
            prefixes: DiffPrefixes::default(),
            show_prefixes: true,
            word_diff: true,
            trim_common_indent: true,
            shared_selection_id: None,
            language: None,
            theme: None,
            base_color_strategy: None,
            diff_data: diff_data.map(Arc::new),
            context_lines: None,
            show_context_separator: true,
            context_separator_text: default_context_separator_text(),
            context_separator_min_lines: default_context_separator_min_lines(),
            context_expand_lines: default_context_expand_lines(),
            expanded_contexts: Vec::new(),
            inline_blocks: Vec::new(),
            pane_cache: RefCell::new(Vec::new()),
        }
    }

    /// Set rendering backend explicitly.
    ///
    /// Not required in most cases: calling [`Self::text_area`] or
    /// [`Self::document_view`] also infers backend when this isn't set.
    pub fn backend(mut self, backend: DiffViewBackend) -> Self {
        self.backend = backend;
        self.backend_explicit = true;
        self
    }

    /// Enable/disable editing when using the `TextArea` backend.
    ///
    /// This flag is ignored by the `DocumentView` backend.
    pub fn editable(mut self, editable: bool) -> Self {
        self.editable = editable;
        self
    }

    /// Set controlled vertical scroll offset for rendered pane(s).
    pub fn scroll_offset(mut self, offset: usize) -> Self {
        self.scroll_offset = Some(offset);
        self
    }

    /// Scroll rendered pane(s) to the first visible row for a parsed patch hunk.
    ///
    /// `index` is zero-based patch order. The target is resolved after
    /// indentation trimming and context collapse, then delegated to the active
    /// backend so soft wrapping maps to the final visual row during layout.
    /// A controlled [`Self::scroll_offset`] takes precedence if both are set.
    pub fn scroll_to_hunk(mut self, index: usize) -> Self {
        self.scroll_to_hunk = Some(index);
        self
    }

    /// Scroll rendered pane(s) to the row for a source line, typically
    /// [`DiffScrollEvent::anchor`].
    ///
    /// The anchor identifies the line in either mode, so it restores a reading
    /// position after a mode or width change. A line the view no longer shows
    /// resolves to the next shown line of its hunk. Takes precedence over
    /// [`Self::scroll_to_hunk`]; a controlled [`Self::scroll_offset`] takes
    /// precedence over both.
    pub fn scroll_to_anchor(mut self, anchor: DiffLineAnchor) -> Self {
        self.scroll_to_anchor = Some(anchor);
        self
    }

    /// Receive pane-aware scroll events from rendered pane(s).
    pub fn on_scroll(mut self, cb: Callback<DiffScrollEvent>) -> Self {
        self.on_scroll = Some(cb);
        self
    }

    /// Handle a right-button press on a source row, preserving selection and focus.
    /// Reports the pane and source anchor with the popup's mouse coordinates.
    pub fn on_context_menu(
        mut self,
        cb: Callback<(DiffLineClickEvent, crate::core::event::MouseEvent)>,
    ) -> Self {
        self.on_context_menu = Some(cb);
        self
    }

    /// Set the callback fired when a rendered source row is clicked.
    ///
    /// Patch metadata and collapsed-context separator rows do not emit this callback.
    /// In split mode the event reports the clicked pane and an anchor shared by the
    /// aligned left/right row.
    pub fn on_line_click(mut self, cb: Callback<DiffLineClickEvent>) -> Self {
        self.on_line_click = Some(cb);
        self
    }

    /// Set the callback fired after dragging across source rows in a pane gutter.
    pub fn on_line_range_select(mut self, cb: Callback<DiffLineRangeEvent>) -> Self {
        self.on_line_range_select = Some(cb);
        self
    }

    /// Set the style for inline-block source ranges and live gutter-drag previews.
    ///
    /// This replaces the active theme's selection role.
    pub fn line_range_style(mut self, style: Style) -> Self {
        self.line_range_style = StyleSlot::Replace(style);
        self
    }

    /// Extend the active theme's selection role for source ranges.
    pub fn extend_line_range_style(mut self, style: Style) -> Self {
        self.line_range_style = StyleSlot::Extend(style);
        self
    }

    /// Inherit the active theme's selection role for source ranges.
    pub fn inherit_line_range_style(mut self) -> Self {
        self.line_range_style = StyleSlot::Inherit;
        self
    }

    /// Set the source-range style slot directly.
    pub fn line_range_style_slot(mut self, slot: StyleSlot) -> Self {
        self.line_range_style = slot;
        self
    }

    /// Insert an arbitrary full-width element after a source row or range.
    pub fn inline_block(mut self, block: DiffInlineBlock) -> Self {
        self.inline_blocks.push(block);
        self
    }

    /// Set full-width elements inserted after anchored source rows.
    pub fn inline_blocks(mut self, blocks: impl IntoIterator<Item = DiffInlineBlock>) -> Self {
        self.inline_blocks = blocks.into_iter().collect();
        self
    }

    /// Set the callback fired when a visible context separator is clicked.
    ///
    /// Use [`Self::expanded_contexts`] with the clicked event's range on the
    /// next render to expand the hidden lines represented by that separator.
    pub fn on_context_separator_click(mut self, cb: Callback<DiffContextSeparatorEvent>) -> Self {
        self.on_context_separator_click = Some(cb);
        self
    }

    /// Set the style patched over a context separator while the pointer hovers it.
    pub fn context_separator_hover_style(mut self, style: Style) -> Self {
        self.context_separator_hover_style = Some(style);
        self
    }

    /// Set the diff presentation mode.
    pub fn mode(mut self, mode: DiffViewMode) -> Self {
        self.mode = mode;
        self
    }

    /// Override the outer diff view width.
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width_override = Some(width.into());
        self
    }

    /// Override the outer diff view height.
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height_override = Some(height.into());
        self
    }

    /// Provide a base `TextArea` configuration.
    ///
    /// When backend is not explicitly set, this also selects the `TextArea`
    /// backend.
    pub fn text_area(mut self, text_area: TextArea) -> Self {
        if self.base_color_strategy.is_none() {
            self.base_color_strategy = text_area.color_strategy.clone();
        }
        if self.language.is_none() {
            self.language = text_area.language.clone();
        }
        if self.theme.is_none() {
            self.theme = text_area.theme.clone();
        }
        self.text_area = text_area;
        if let Some(v) = self.wrap_override {
            self.text_area = self.text_area.wrap(v);
        }
        if let Some(v) = self.gutter_inset_override {
            self.text_area = self.text_area.gutter_inset(v);
        }
        if let Some(v) = self.scrollbar_override {
            self.text_area = self.text_area.scrollbar(v);
        }
        if let Some(v) = self.h_scrollbar_override {
            self.text_area = self.text_area.h_scrollbar(v);
        }
        if let Some(v) = self.focusable_override {
            self.text_area = self.text_area.focusable(v);
        }
        if !self.backend_explicit {
            self.backend = DiffViewBackend::TextArea;
        }
        self
    }

    /// Provide a base `DocumentView` configuration.
    ///
    /// When backend is not explicitly set, this also selects the
    /// `DocumentView` backend.
    pub fn document_view(mut self, document_view: DocumentView) -> Self {
        self.document_view = document_view;
        if let Some(v) = self.wrap_override {
            self.document_view = self.document_view.wrap(v);
        }
        if let Some(v) = self.gutter_inset_override {
            self.document_view = self.document_view.gutter_inset(v);
        }
        if let Some(v) = self.scrollbar_override {
            self.document_view = self.document_view.scrollbar(v);
        }
        if let Some(v) = self.h_scrollbar_override {
            self.document_view = self.document_view.h_scrollbar(v);
        }
        if let Some(v) = self.focusable_override {
            self.document_view = self.document_view.focusable(v);
        }
        if !self.backend_explicit {
            self.backend = DiffViewBackend::DocumentView;
        }
        self
    }

    /// Enable/disable wrapping in both backends.
    pub fn wrap(mut self, wrap: bool) -> Self {
        self.wrap_override = Some(wrap);
        self.text_area = self.text_area.wrap(wrap);
        self.document_view = self.document_view.wrap(wrap);
        self
    }

    /// Enable/disable line numbers in both backends.
    pub fn line_numbers(mut self, show: bool) -> Self {
        self.line_numbers_override = Some(show);
        self
    }

    /// Set minimum line-number digit width in both backends.
    pub fn min_line_number_width(mut self, width: u8) -> Self {
        self.min_line_number_width_override = Some(width);
        self
    }

    /// Show or hide an outer border around the whole `DiffView`.
    pub fn border(mut self, border: bool) -> Self {
        self.outer_border = border;
        self
    }

    /// Show or hide per-pane borders in split/unified pane wrappers.
    pub fn panels_border(mut self, border: bool) -> Self {
        self.pane_border = border;
        self
    }

    /// Highlight changed-line backgrounds to full row width.
    pub fn highlight_full_width(mut self, enabled: bool) -> Self {
        self.highlight_full_width = enabled;
        self
    }

    /// Mark added and removed lines on each pane's adjacent left edge, or in
    /// the gutter when space is available. Uses the diff palette marker colors.
    /// Off by default. This does not change content width or mouse targets.
    pub fn change_bar(mut self, enabled: bool) -> Self {
        self.change_bar = enabled;
        self
    }

    /// Show or hide vertical scrollbars in both backends.
    pub fn scrollbar(mut self, show: bool) -> Self {
        self.scrollbar_override = Some(show);
        self.text_area = self.text_area.scrollbar(show);
        self.document_view = self.document_view.scrollbar(show);
        self
    }

    /// Reserve empty cells before the gutter / line numbers in both backends.
    pub fn gutter_inset(mut self, inset: u16) -> Self {
        self.gutter_inset_override = Some(inset);
        self.text_area = self.text_area.gutter_inset(inset);
        self.document_view = self.document_view.gutter_inset(inset);
        self
    }

    /// Show or hide horizontal scrollbars in both backends.
    pub fn h_scrollbar(mut self, show: bool) -> Self {
        self.h_scrollbar_override = Some(show);
        self.text_area = self.text_area.h_scrollbar(show);
        self.document_view = self.document_view.h_scrollbar(show);
        self
    }

    /// Control focusability in both backends.
    pub fn focusable(mut self, focusable: bool) -> Self {
        self.focusable_override = Some(focusable);
        self.text_area = self.text_area.focusable(focusable);
        self.document_view = self.document_view.focusable(focusable);
        self
    }

    /// In split mode, render a single vertical scrollbar on the right pane only.
    pub fn single_scrollbar(mut self, enabled: bool) -> Self {
        self.single_scrollbar = enabled;
        self
    }

    /// Join pane frames when adjacent (uses `Frame::join_frame`).
    pub fn join_frame(mut self, join: bool) -> Self {
        self.join_frame = join;
        self
    }

    /// Show a vertical separator between split panes.
    pub fn vertical_separator(mut self, enabled: bool) -> Self {
        self.vertical_separator = enabled;
        self
    }

    /// Set the split-pane vertical separator character.
    pub fn vertical_separator_char(mut self, ch: char) -> Self {
        self.vertical_separator_char = ch;
        self
    }

    /// Set style for the split-pane vertical separator.
    pub fn vertical_separator_style(mut self, style: Style) -> Self {
        self.vertical_separator_style = style;
        self
    }

    /// Configure diff line and word styles.
    pub fn diff_style(mut self, style: DiffPalette) -> Self {
        self.diff_style = style;
        self
    }

    /// Set background color for unchanged/context lines.
    ///
    /// Note: split filler lines (`DiffLineKind::Empty`) are not affected.
    pub fn neutral_bg(mut self, color: Color) -> Self {
        self.diff_style.context = self.diff_style.context.bg(color);
        self
    }

    /// Enable cross-widget drag selection for this diff view's internal panels.
    ///
    /// In **unified** mode the id is used as-is on the single panel.
    /// In **split** mode the id is suffixed with `:left` and `:right` so that
    /// only same-side panels share selection across multiple `DiffView`s.
    ///
    /// Multiple `DiffView`s (and plain `DocumentView`s) under the same
    /// `ScrollView` that share the same id participate in unified drag
    /// selection and copy.
    pub fn shared_selection_id(mut self, id: impl Into<Arc<str>>) -> Self {
        self.shared_selection_id = Some(id.into());
        self
    }

    /// Configure diff prefixes.
    pub fn prefixes(mut self, prefixes: DiffPrefixes) -> Self {
        self.prefixes = prefixes;
        self
    }

    /// Toggle prefix rendering.
    pub fn show_prefixes(mut self, show: bool) -> Self {
        self.show_prefixes = show;
        self
    }

    /// Toggle word-level diff highlighting.
    pub fn word_diff(mut self, enabled: bool) -> Self {
        self.word_diff = enabled;
        self
    }

    /// Trim shared leading indentation from diff line content.
    ///
    /// When enabled (the default), `DiffView` computes the smallest common
    /// leading indent across visible non-empty diff lines and removes that many
    /// leading spaces/tabs from line content before rendering. In split mode,
    /// both panes share the same trim amount so rows stay aligned.
    pub fn trim_common_indent(mut self, enabled: bool) -> Self {
        self.trim_common_indent = enabled;
        self
    }

    /// Set the number of unchanged context lines to keep around each change.
    ///
    /// When set, unchanged regions farther than `n` lines from any change are
    /// collapsed into a single separator line.  The default (`None`) shows
    /// all lines.
    ///
    /// ```ignore
    /// DiffView::with_content(before, after).context_lines(4)
    /// ```
    pub fn context_lines(mut self, n: usize) -> Self {
        self.context_lines = Some(n);
        self
    }

    /// Show or hide placeholder separator lines for hidden lines.
    ///
    /// When `true` (the default) a separator line is rendered in place of each
    /// region collapsed by [`Self::context_lines`], and, for a diff built
    /// [`Self::from_patch`], between two hunks the patch does not join (the
    /// lines it leaves out). Patch-gap separators are not clickable: the patch
    /// does not contain the hidden lines. When `false` hidden lines are simply
    /// omitted without any visual placeholder.
    pub fn show_context_separator(mut self, show: bool) -> Self {
        self.show_context_separator = show;
        self
    }

    /// Set the template text used for context separators.
    ///
    /// Supported placeholders:
    /// - `{count}`: number of hidden lines
    /// - `{line_word}`: `line` or `lines`
    /// - `{direction}`: `above`, `below`, or `between`
    /// - `{arrow}`: `↑`, `↓`, or `↑↓`
    pub fn context_separator_text(mut self, text: impl Into<Arc<str>>) -> Self {
        self.context_separator_text = text.into();
        self
    }

    /// Minimum number of hidden lines required before a context separator is shown.
    ///
    /// Shorter collapsed runs render as normal context lines instead of a
    /// separator placeholder (default: `2`).
    pub fn context_separator_min_lines(mut self, min_lines: usize) -> Self {
        self.context_separator_min_lines = min_lines.max(1);
        self
    }

    /// Default number of hidden lines revealed per context-separator click.
    ///
    /// This value is included in [`DiffContextSeparatorEvent`] and used by
    /// [`DiffContextSeparatorEvent::next_expansion`] (default: `20`).
    pub fn context_expand_lines(mut self, lines: usize) -> Self {
        self.context_expand_lines = lines.max(1);
        self
    }

    /// Set collapsed context ranges that should render fully expanded.
    ///
    /// Pass ranges received from [`DiffContextSeparatorEvent::range`] to turn
    /// individual separators back into their hidden lines. This is controlled
    /// by the app so expansion state survives normal component rerenders.
    pub fn expanded_contexts(mut self, ranges: impl IntoIterator<Item = DiffContextRange>) -> Self {
        self.expanded_contexts = ranges.into_iter().map(DiffContextExpansion::full).collect();
        self
    }

    /// Set controlled partial or full context expansions.
    pub fn expanded_context_expansions(
        mut self,
        expansions: impl IntoIterator<Item = DiffContextExpansion>,
    ) -> Self {
        self.expanded_contexts = expansions.into_iter().collect();
        self
    }

    /// Expand one collapsed context range fully.
    pub fn expanded_context(mut self, range: DiffContextRange) -> Self {
        self.expanded_contexts
            .push(DiffContextExpansion::full(range));
        self
    }

    /// Expand one collapsed context range by a specific number of lines.
    pub fn expanded_context_lines(
        mut self,
        range: DiffContextRange,
        lines_revealed: usize,
    ) -> Self {
        self.expanded_contexts.push(DiffContextExpansion {
            range,
            lines_revealed,
        });
        self
    }

    /// Provide a base color strategy (syntax highlighting).
    ///
    /// Applied to both backends:
    /// - `TextArea` backend via `TextArea::color_strategy`
    /// - `DocumentView` backend via the internal diff formatter
    pub fn base_color_strategy(mut self, strategy: impl TextAreaColorStrategy + 'static) -> Self {
        self.base_color_strategy = Some(Rc::new(strategy));
        self
    }

    /// Set the language identifier for syntax strategies.
    pub fn language(mut self, language: impl Into<Arc<str>>) -> Self {
        let language = language.into();
        self.language = Some(language.clone());
        self.text_area = self.text_area.language(language);
        self
    }

    /// Set language identifier by resolving from a file path's extension or name.
    ///
    /// Uses the default syntect syntax definitions. If no syntax matches the
    /// path, the language remains unset (plain text fallback). TypeScript/TSX
    /// paths fall back to JavaScript/JSX-compatible syntaxes when the default
    /// set does not provide exact grammars.
    #[cfg(feature = "syntax-syntect")]
    pub fn language_from_path(self, path: impl AsRef<std::path::Path>) -> Self {
        if let Some(lang) = crate::widgets::language_from_path(path) {
            self.language(lang)
        } else {
            self
        }
    }

    /// Set the theme identifier for syntax strategies.
    pub fn theme(mut self, theme: impl Into<Arc<str>>) -> Self {
        let theme = theme.into();
        self.theme = Some(theme.clone());
        self.text_area = self.text_area.theme(theme);
        self
    }

    /// Enable syntect-based syntax highlighting.
    #[cfg(feature = "syntax-syntect")]
    pub fn with_syntax(self, language: impl Into<Arc<str>>, theme: impl Into<Arc<str>>) -> Self {
        self.base_color_strategy(SyntectStrategy::default())
            .language(language)
            .theme(theme)
    }

    /// Enable syntect-based syntax highlighting with background colors.
    #[cfg(feature = "syntax-syntect")]
    pub fn with_syntax_bg(self, language: impl Into<Arc<str>>, theme: impl Into<Arc<str>>) -> Self {
        self.base_color_strategy(SyntectStrategy::default().use_background(true))
            .language(language)
            .theme(theme)
    }

    /// Use precomputed diff data.
    pub fn with_diff(mut self, data: DiffData) -> Self {
        self.patch = None;
        self.diff_data = Some(Arc::new(data));
        self
    }

    /// Use shared precomputed diff data.
    pub fn with_shared_diff(mut self, data: Arc<DiffData>) -> Self {
        self.patch = None;
        self.diff_data = Some(data);
        self
    }

    fn resolved_width(&self) -> Length {
        self.width_override.unwrap_or(match self.backend {
            DiffViewBackend::TextArea => self.text_area.width,
            DiffViewBackend::DocumentView => self.document_view.width,
        })
    }

    fn effective_wrap(&self) -> bool {
        self.wrap_override.unwrap_or(match self.backend {
            DiffViewBackend::TextArea => self.text_area.wrap,
            DiffViewBackend::DocumentView => self.document_view.wrap,
        })
    }

    fn effective_scrollbar(&self) -> bool {
        self.scrollbar_override.unwrap_or(match self.backend {
            DiffViewBackend::TextArea => self.text_area.scrollbar,
            DiffViewBackend::DocumentView => self.document_view.scrollbar,
        })
    }

    fn backend_height(&self) -> Length {
        match self.backend {
            DiffViewBackend::TextArea => self.text_area.height,
            DiffViewBackend::DocumentView => self.document_view.height,
        }
    }

    fn should_use_implicit_auto_height(&self) -> bool {
        self.height_override.is_none()
            && self.effective_wrap()
            && !self.effective_scrollbar()
            && matches!(self.backend_height(), Length::Flex(1))
    }

    fn resolved_height(&self) -> Length {
        if !self.inline_blocks.is_empty() {
            Length::Auto
        } else {
            self.height_override.unwrap_or_else(|| {
                if self.should_use_implicit_auto_height() {
                    Length::Auto
                } else {
                    self.backend_height()
                }
            })
        }
    }
}

impl Default for DiffView {
    fn default() -> Self {
        Self::new()
    }
}

fn describe_pane(content: Element, pane: DiffPane, changes: Arc<str>) -> Element {
    content
        .semantic_default_name(match pane {
            DiffPane::Left => "Original",
            DiffPane::Right => "Modified",
            DiffPane::Unified => "Changes",
        })
        .semantic_description(changes)
}

fn separator_click_config(
    render: &DiffRender,
    pane: DiffPane,
    on_click: Option<Callback<DiffContextSeparatorEvent>>,
    hover_style: Option<Style>,
    expand_lines: usize,
) -> Option<DiffContextSeparatorClickConfig> {
    let has_interaction = on_click.is_some() || hover_style.is_some_and(|style| !style.is_empty());
    if !has_interaction {
        return None;
    }
    let events = render
        .lines
        .iter()
        .map(|line| {
            line.context_separator
                .as_ref()
                .map(|separator| separator.event(pane, expand_lines))
        })
        .collect::<Vec<_>>();
    events
        .iter()
        .any(Option::is_some)
        .then(|| DiffContextSeparatorClickConfig {
            events_by_source_line: events.into(),
            on_click,
            hover_style,
        })
}

fn diff_line_anchor(line: &DiffRenderLine) -> Option<DiffLineAnchor> {
    (!matches!(
        line.kind,
        DiffLineKind::PatchHeader | DiffLineKind::Separator | DiffLineKind::Empty
    ) && (line.old_line.is_some() || line.new_line.is_some()))
    .then(|| {
        let anchor = DiffLineAnchor::new(line.old_line, line.new_line);
        line.hunk
            .map(|hunk| anchor.with_hunk_index(hunk.index))
            .unwrap_or(anchor)
    })
}

fn unified_line_anchors(render: &DiffRender) -> Vec<Option<DiffLineAnchor>> {
    render.lines.iter().map(diff_line_anchor).collect()
}

fn source_line_digits(render: &DiffRender, pane: DiffPane) -> usize {
    render
        .lines
        .iter()
        .flat_map(|line| match pane {
            DiffPane::Left => [line.old_line, None],
            DiffPane::Right => [line.new_line, None],
            DiffPane::Unified => [line.old_line, line.new_line],
        })
        .flatten()
        .max()
        .map_or(1, |line| line.to_string().len())
}

fn split_line_anchor(left: &DiffRenderLine, right: &DiffRenderLine) -> Option<DiffLineAnchor> {
    let old_line = left.old_line.or(right.old_line);
    let new_line = right.new_line.or(left.new_line);
    (old_line.is_some() || new_line.is_some()).then(|| {
        let anchor = DiffLineAnchor::new(old_line, new_line);
        left.hunk
            .or(right.hunk)
            .map(|hunk| anchor.with_hunk_index(hunk.index))
            .unwrap_or(anchor)
    })
}

fn split_line_anchors(left: &DiffRender, right: &DiffRender) -> Vec<Option<DiffLineAnchor>> {
    left.lines
        .iter()
        .zip(right.lines.iter())
        .map(|(left, right)| split_line_anchor(left, right))
        .collect()
}

fn line_click_config(
    anchors: &[Option<DiffLineAnchor>],
    pane: DiffPane,
    logical_offset: usize,
    on_click: Option<Callback<DiffLineClickEvent>>,
    on_context_menu: Option<Callback<(DiffLineClickEvent, crate::core::event::MouseEvent)>>,
    on_range_select: Option<Callback<DiffLineRangeEvent>>,
    range_slot: StyleSlot,
) -> Option<DiffLineClickConfig> {
    if on_click.is_none() && on_range_select.is_none() && on_context_menu.is_none() {
        return None;
    }
    let events = anchors
        .iter()
        .enumerate()
        .map(|(index, anchor)| {
            anchor.map(|anchor| DiffLineClickEvent {
                pane,
                anchor: anchor.for_pane(pane),
                logical_line: logical_offset.saturating_add(index),
                mods: crate::core::event::KeyMods::NONE,
            })
        })
        .collect::<Vec<_>>();
    events
        .iter()
        .any(Option::is_some)
        .then(|| DiffLineClickConfig {
            events_by_source_line: events.into(),
            on_click,
            on_context_menu,
            on_range_select,
            range_overlay: range_slot.explicit_style().unwrap_or_default(),
        })
}

/// Anchor reported for a pane scrolled to `row`: the old side first, so a split
/// replacement restores to its removed row in unified mode.
fn scroll_anchor(anchors: &[Option<DiffLineAnchor>], row: usize) -> Option<DiffLineAnchor> {
    let anchor = anchors.get(row..)?.iter().copied().flatten().next()?;
    Some(if anchor.old_line.is_some() {
        anchor.with_preferred_side(DiffLineSide::Old)
    } else {
        anchor
    })
}

fn anchor_row(anchors: &[Option<DiffLineAnchor>], target: DiffLineAnchor) -> Option<usize> {
    let position = |matches: &dyn Fn(DiffLineAnchor) -> bool| {
        anchors
            .iter()
            .position(|anchor| anchor.is_some_and(matches))
    };
    position(&|row| target.matches_source_row(row.old_line, row.new_line, row.hunk_index)).or_else(
        || {
            let side = |anchor: DiffLineAnchor| match target.preferred_side {
                DiffLineSide::Old => anchor.old_line,
                DiffLineSide::New => anchor.new_line,
            };
            position(&|row| row.hunk_index == target.hunk_index && side(row) >= side(target))
        },
    )
}

fn line_range_bounds(
    anchors: &[Option<DiffLineAnchor>],
    range: DiffLineRange,
) -> Option<(usize, usize)> {
    if !range.is_valid() {
        return None;
    }
    let find = |target: DiffLineAnchor| {
        anchors.iter().position(|anchor| {
            anchor.is_some_and(|candidate| {
                target.matches_source_row(
                    candidate.old_line,
                    candidate.new_line,
                    candidate.hunk_index,
                )
            })
        })
    };
    let start = find(range.start)?;
    let end = find(range.end)?;
    Some((start.min(end), start.max(end)))
}

fn selected_line_rows(
    anchors: &[Option<DiffLineAnchor>],
    blocks: &[DiffInlineBlock],
) -> Arc<[bool]> {
    let mut selected = vec![false; anchors.len()];
    for block in blocks {
        if let Some((start, end)) = line_range_bounds(anchors, block.range) {
            selected[start..=end].fill(true);
        }
    }
    selected.into()
}

fn build_inline_content(
    anchors: &[Option<DiffLineAnchor>],
    blocks: &[DiffInlineBlock],
    mut build_segment: impl FnMut(usize, usize) -> Element,
) -> Option<Vec<Element>> {
    let mut blocks_by_row: BTreeMap<usize, Vec<Element>> = BTreeMap::new();
    for block in blocks {
        let Some((_, row)) = line_range_bounds(anchors, block.range) else {
            continue;
        };
        blocks_by_row
            .entry(row)
            .or_default()
            .push(block.content.clone());
    }
    if blocks_by_row.is_empty() {
        return None;
    }

    let mut children = Vec::new();
    let mut segment_start = 0usize;
    for (row, row_blocks) in blocks_by_row {
        let segment_end = row.saturating_add(1).min(anchors.len());
        if segment_start < segment_end {
            children.push(build_segment(segment_start, segment_end));
        }
        children.extend(row_blocks);
        segment_start = segment_end;
    }
    if segment_start < anchors.len() {
        children.push(build_segment(segment_start, anchors.len()));
    }

    Some(children)
}

impl From<DiffView> for Element {
    fn from(view: DiffView) -> Self {
        let frame = Frame::new()
            .border(view.outer_border)
            .width(view.resolved_width())
            .height(view.resolved_height())
            .padding(0);
        let mut children = view.build_content(false);
        let content = if children.len() == 1 {
            children.remove(0)
        } else {
            VStack::new()
                .height(Length::Auto)
                .align(crate::style::Align::Stretch)
                .children(children)
                .into()
        };
        frame.child(content).into()
    }
}

impl DiffView {
    /// Build one scrollable viewport with each inline block as a direct child.
    ///
    /// Give an inline block's content a key and use [`ScrollView::reveal_key`]
    /// to follow it across wrapping, resizing and edits to earlier blocks.
    /// The returned scroll view owns vertical scrolling even when no blocks
    /// match. Unwrapped panes keep their horizontal scrollbars so each can
    /// pan independently of other panes and inline blocks.
    /// The viewport inherits the diff's width, outer border and explicit height
    /// (default `Flex(1)`). Configure vertical scroll targets on the result.
    pub fn into_scroll_view(self) -> ScrollView {
        let scroll = ScrollView::new()
            .width(self.resolved_width())
            .height(self.height_override.unwrap_or(Length::Flex(1)))
            .border(self.outer_border)
            .align(crate::style::Align::Stretch);
        scroll.children(self.build_content(true))
    }

    fn build_content(self, parent_scroll: bool) -> Vec<Element> {
        let view = self;
        // Auto-height panes pass vertical wheel events up to the viewport.
        // Keep their own horizontal controls when the viewport only scrolls vertically.
        let keep_horizontal_scroll = parent_scroll && !view.effective_wrap();
        let use_auto_pane_height = matches!(view.resolved_height(), Length::Auto);
        let config = DiffDataConfig {
            prefixes: view.prefixes.clone(),
            show_prefixes: view.show_prefixes,
            word_diff: view.word_diff,
            context_lines: None,
            ..DiffDataConfig::default()
        };
        let diff_data = if let Some(data) = view.diff_data.clone() {
            data
        } else if let Some(patch) = view.patch.as_ref() {
            let patch_config = DiffDataConfig {
                show_context_separator: view.show_context_separator,
                context_separator_text: view.context_separator_text.clone(),
                ..config
            };
            cached_patch_diff_data(Arc::clone(patch), patch_config)
        } else {
            cached_diff_data(&view.before, &view.after, config)
        };
        let (left_render, right_render, unified_render) = if view.trim_common_indent {
            match view.mode {
                DiffViewMode::Split => {
                    let trim = common_indent_across_lines(
                        diff_data
                            .left
                            .lines
                            .iter()
                            .chain(diff_data.right.lines.iter()),
                    );
                    (
                        trim_render_common_indent(&diff_data.left, trim),
                        trim_render_common_indent(&diff_data.right, trim),
                        trim_render_common_indent(
                            &diff_data.unified,
                            common_indent_across_lines(diff_data.unified.lines.iter()),
                        ),
                    )
                }
                DiffViewMode::Unified => {
                    let trim = common_indent_across_lines(diff_data.unified.lines.iter());
                    (
                        trim_render_common_indent(&diff_data.left, trim),
                        trim_render_common_indent(&diff_data.right, trim),
                        trim_render_common_indent(&diff_data.unified, trim),
                    )
                }
            }
        } else {
            (
                diff_data.left.clone(),
                diff_data.right.clone(),
                diff_data.unified.clone(),
            )
        };

        let pinned_ranges = view
            .inline_blocks
            .iter()
            .map(|block| block.range)
            .collect::<Vec<_>>();
        let (left_render, right_render, unified_render) =
            apply_runtime_context_collapse_to_diff_renders(
                left_render,
                right_render,
                unified_render,
                view.context_lines,
                render::context_collapse_options(
                    view.show_context_separator,
                    view.context_separator_text.as_ref(),
                    view.context_separator_min_lines,
                    &view.expanded_contexts,
                )
                .pinned_ranges(&pinned_ranges),
            );
        let split_anchors = split_line_anchors(&left_render, &right_render);
        let unified_anchors = unified_line_anchors(&unified_render);
        let split_selected_rows = selected_line_rows(&split_anchors, &view.inline_blocks);
        let unified_selected_rows = selected_line_rows(&unified_anchors, &view.inline_blocks);

        // Keep the parsed rows shared. Wrapped rows and inline comment bands
        // use the source indices of their own pane, including in split mode.
        let change_bar = |render: &DiffRender| -> crate::widgets::internal::LineBar {
            let lines = Arc::clone(&render.lines);
            let added = view.diff_style.added_marker.fg;
            let removed = view.diff_style.removed_marker.fg;
            Rc::new(move |source, theme| {
                match lines.get(source)?.kind {
                    DiffLineKind::Added => added.or(theme.diff.added_marker.fg),
                    DiffLineKind::Removed => removed.or(theme.diff.removed_marker.fg),
                    _ => None,
                }
                .map(|paint| paint.color())
            })
        };

        let base_strategy = view
            .base_color_strategy
            .clone()
            .or_else(|| view.text_area.color_strategy.clone());

        let line_numbers_enabled = view.line_numbers_override.unwrap_or(match view.backend {
            DiffViewBackend::TextArea => view.text_area.line_numbers,
            DiffViewBackend::DocumentView => view.document_view.line_numbers,
        });
        let min_line_digits = view
            .min_line_number_width_override
            .map(usize::from)
            .unwrap_or(match view.backend {
                DiffViewBackend::TextArea => view.text_area.min_line_number_width as usize,
                DiffViewBackend::DocumentView => view.document_view.min_line_number_width as usize,
            });
        // A segment can contain just a context separator. Reserve the
        // change prefix as well as the number column from the whole pane,
        // once per pane, so adding a comment cannot move its neighbors.
        let metrics = |render: &DiffRender, pane| {
            use unicode_width::UnicodeWidthStr;
            let digits = min_line_digits.max(source_line_digits(render, pane));
            let prefix = if view.inline_blocks.is_empty() {
                0
            } else {
                render
                    .lines
                    .iter()
                    .map(|line| line.prefix.width())
                    .max()
                    .unwrap_or(0)
            };
            let width = prefix + if line_numbers_enabled { digits + 1 } else { 0 };
            (digits, width as u16)
        };
        let left_metrics = std::cell::LazyCell::new(|| metrics(&left_render, DiffPane::Left));
        let right_metrics = std::cell::LazyCell::new(|| metrics(&right_render, DiffPane::Right));
        let unified_metrics =
            std::cell::LazyCell::new(|| metrics(&unified_render, DiffPane::Unified));
        let pane_metrics = |pane| match pane {
            DiffPane::Left => *left_metrics,
            DiffPane::Right => *right_metrics,
            DiffPane::Unified => *unified_metrics,
        };

        let language = view.language.clone();
        let theme = view.theme.clone();
        let split_wrap_sync = matches!(view.mode, DiffViewMode::Split) && view.effective_wrap();
        let split_wrap_padding_gutter_style = split_wrap_sync.then_some(
            view.diff_style
                .empty
                .patch(view.diff_style.context_line_number),
        );
        let split_wrap_padding_style = split_wrap_sync.then_some(view.diff_style.empty);

        // Pre-compute per-pane shared selection ids.  Unified uses the id
        // as-is; split suffixes `:left` / `:right` so only same-side panels
        // share selection across multiple DiffViews.
        let pane_shared_selection_id = |pane: DiffPane| -> Option<Arc<str>> {
            let base = view.shared_selection_id.as_ref()?;
            Some(match (view.mode, pane) {
                (DiffViewMode::Unified, _) | (_, DiffPane::Unified) => Arc::clone(base),
                (DiffViewMode::Split, DiffPane::Left) => Arc::from(format!("{}:left", base)),
                (DiffViewMode::Split, DiffPane::Right) => Arc::from(format!("{}:right", base)),
            })
        };

        let gutter_style_hash = diff_style_hash(&view.diff_style);
        let pane_options = PaneRenderOptions {
            mode: view.mode,
            line_numbers: line_numbers_enabled,
            min_digits: min_line_digits,
            style: view.diff_style,
            gutter_style_hash,
        };

        let build_text_area = |render: &DiffRender,
                               pane: DiffPane,
                               line_anchors: &[Option<DiffLineAnchor>],
                               selected_rows: Arc<[bool]>,
                               logical_offset: usize,
                               peer_source_lines: Option<Arc<Vec<Arc<str>>>>,
                               split_wrap_state: Option<SharedSplitWrapSync>,
                               segmented: bool| {
            let (min_digits, min_gutter) = pane_metrics(pane);
            let pane_data = get_pane_data(
                &view.pane_cache,
                render,
                pane,
                PaneRenderOptions {
                    min_digits,
                    ..pane_options
                },
            );
            let render = pane_data.numbered_render;
            let gutter_spans = apply_diff_gutter_selection(
                &pane_data.gutter_spans,
                selected_rows.as_ref(),
                view.line_range_style.explicit_style().unwrap_or_default(),
            );
            let gutter_col_width = pane_data.gutter_col_width.max(min_gutter);
            let excluded_source_lines = pane_data.excluded_source_lines;
            let excluded_bytes = pane_data.excluded_bytes;
            let changes = pane_data.changes;
            let diff_strategy = DiffColorStrategy::new(
                render.clone(),
                base_strategy.clone(),
                view.diff_style,
                view.highlight_full_width,
                false,
            )
            .with_line_selection(Arc::clone(&selected_rows), view.line_range_style);
            let separator_click = separator_click_config(
                &render,
                pane,
                view.on_context_separator_click.clone(),
                view.context_separator_hover_style,
                view.context_expand_lines,
            );
            let scroll_to_line = view
                .scroll_to_anchor
                .and_then(|anchor| anchor_row(line_anchors, anchor))
                .or_else(|| hunk_logical_line(&render, view.scroll_to_hunk?));
            let mut area = view
                .text_area
                .clone()
                .value(render.raw_text.clone())
                .read_only(!view.editable)
                .color_strategy(diff_strategy)
                .gutter_lines(gutter_spans, gutter_col_width)
                .copy_excluded_bytes(excluded_bytes)
                .selection_excluded_lines(excluded_source_lines);

            area = area.line_numbers(false);

            if view.change_bar {
                area.line_bar = Some(change_bar(&render));
            }
            area.peer_source_lines = peer_source_lines;
            area.split_wrap_sync = split_wrap_state;
            area.split_wrap_side = match pane {
                DiffPane::Left => Some(SplitPaneSide::Left),
                DiffPane::Right => Some(SplitPaneSide::Right),
                DiffPane::Unified => None,
            };
            area.split_wrap_padding_gutter_style = split_wrap_padding_gutter_style;
            area.split_wrap_padding_style = split_wrap_padding_style;
            area.diff_context_separator_click = separator_click;
            area.diff_line_click = line_click_config(
                line_anchors,
                pane,
                logical_offset,
                view.on_line_click.clone(),
                view.on_context_menu.clone(),
                view.on_line_range_select.clone(),
                view.line_range_style,
            );

            if let Some(v) = view.wrap_override {
                area = area.wrap(v);
            }
            if let Some(v) = view.scrollbar_override {
                area = area.scrollbar(v);
            }
            if let Some(v) = view.h_scrollbar_override {
                area = area.h_scrollbar(v);
            }
            if let Some(v) = view.focusable_override {
                area = area.focusable(v);
            }

            if view.single_scrollbar && matches!(view.mode, DiffViewMode::Split) {
                let is_right = matches!(pane, DiffPane::Right);
                area = area.scrollbar(is_right);
                area.pin_scrollbar_focus_style = is_right;
            }
            if segmented {
                area = area.scrollbar(false);
                if !keep_horizontal_scroll {
                    area = area.h_scrollbar(false).scroll_wheel(false);
                }
                area.pin_scrollbar_focus_style = false;
            }

            // Border is handled by pane wrapper frames.
            area = area.border(false);

            if use_auto_pane_height || segmented {
                area = area.height(Length::Auto);
            }

            if !segmented {
                if let Some(offset) = view.scroll_offset {
                    area = area.scroll_offset(offset);
                } else if let Some(line) = scroll_to_line {
                    area = area.scroll_to_line(line);
                }
            }

            let existing_on_scroll = area.on_scroll.clone();
            let view_on_scroll = view.on_scroll.clone();
            if existing_on_scroll.is_some() || view_on_scroll.is_some() {
                let anchors: Rc<[_]> = Rc::from(line_anchors);
                area = area.on_scroll(Callback::new(move |event: ScrollEvent| {
                    if let Some(cb) = &existing_on_scroll {
                        cb.emit(event);
                    }
                    if let Some(cb) = &view_on_scroll {
                        cb.emit(DiffScrollEvent {
                            pane,
                            scroll: event,
                            anchor: event
                                .source_line
                                .and_then(|row| scroll_anchor(&anchors, row)),
                        });
                    }
                }));
            }

            describe_pane(area.into(), pane, changes)
        };

        let build_document_view = |render: &DiffRender,
                                   pane: DiffPane,
                                   line_anchors: &[Option<DiffLineAnchor>],
                                   selected_rows: Arc<[bool]>,
                                   logical_offset: usize,
                                   peer_source_lines: Option<Arc<Vec<Arc<str>>>>,
                                   split_wrap_state: Option<SharedSplitWrapSync>,
                                   segmented: bool| {
            let (min_digits, min_gutter) = pane_metrics(pane);
            let pane_data = get_pane_data(
                &view.pane_cache,
                render,
                pane,
                PaneRenderOptions {
                    min_digits,
                    ..pane_options
                },
            );
            let render = pane_data.numbered_render;
            let gutter_spans = apply_diff_gutter_selection(
                &pane_data.gutter_spans,
                selected_rows.as_ref(),
                view.line_range_style.explicit_style().unwrap_or_default(),
            );
            let gutter_col_width = pane_data.gutter_col_width.max(min_gutter);
            let excluded_source_lines = pane_data.excluded_source_lines;
            let changes = pane_data.changes;
            let formatter = DiffDocumentFormatter::new(
                render.clone(),
                base_strategy.clone(),
                view.diff_style,
                view.highlight_full_width,
                false,
                language.clone(),
                theme.clone(),
            )
            .with_line_selection(Arc::clone(&selected_rows), view.line_range_style);
            let separator_click = separator_click_config(
                &render,
                pane,
                view.on_context_separator_click.clone(),
                view.context_separator_hover_style,
                view.context_expand_lines,
            );
            let scroll_to_line = view
                .scroll_to_anchor
                .and_then(|anchor| anchor_row(line_anchors, anchor))
                .or_else(|| hunk_logical_line(&render, view.scroll_to_hunk?));
            let mut doc = view.document_view.clone();
            doc.value = render.raw_text.clone();
            doc.content_type = Some("diff".into());
            doc.formatter = Some(Rc::new(formatter));
            doc.highlight_full_width =
                view.highlight_full_width || selected_rows.iter().copied().any(|selected| selected);
            doc.gutter_lines = Some(gutter_spans);
            doc.gutter_col_width = gutter_col_width;
            doc.copy_excluded_source_lines = Some(excluded_source_lines);
            doc.shared_selection_id = pane_shared_selection_id(pane);
            if view.change_bar {
                doc.line_bar = Some(change_bar(&render));
            }
            doc.peer_source_lines = peer_source_lines;
            doc.split_wrap_sync = split_wrap_state;
            doc.split_wrap_side = match pane {
                DiffPane::Left => Some(SplitPaneSide::Left),
                DiffPane::Right => Some(SplitPaneSide::Right),
                DiffPane::Unified => None,
            };
            doc.diff_split_pane = if matches!(view.mode, DiffViewMode::Split) {
                Some(pane)
            } else {
                None
            };
            doc.split_wrap_padding_gutter_style = split_wrap_padding_gutter_style;
            doc.split_wrap_padding_style = split_wrap_padding_style;
            doc.diff_context_separator_click = separator_click;
            doc.diff_line_click = line_click_config(
                line_anchors,
                pane,
                logical_offset,
                view.on_line_click.clone(),
                view.on_context_menu.clone(),
                view.on_line_range_select.clone(),
                view.line_range_style,
            );

            doc = doc.line_numbers(false);

            if let Some(v) = view.wrap_override {
                doc = doc.wrap(v);
            }
            if let Some(v) = view.scrollbar_override {
                doc = doc.scrollbar(v);
            }
            if let Some(v) = view.h_scrollbar_override {
                doc = doc.h_scrollbar(v);
            }
            if let Some(v) = view.focusable_override {
                doc = doc.focusable(v);
            }

            if view.single_scrollbar && matches!(view.mode, DiffViewMode::Split) {
                let is_right = matches!(pane, DiffPane::Right);
                doc = doc.scrollbar(is_right);
                doc.pin_scrollbar_focus_style = is_right;
            }
            if segmented {
                doc = doc.scrollbar(false);
                if !keep_horizontal_scroll {
                    doc = doc.h_scrollbar(false).scroll_wheel(false);
                }
                doc.pin_scrollbar_focus_style = false;
            }

            // Border is handled by pane wrapper frames.
            doc = doc.border(false);

            if use_auto_pane_height || segmented {
                doc.height = Length::Auto;
            }

            if !segmented {
                if let Some(offset) = view.scroll_offset {
                    doc.scroll_offset = Some(offset);
                } else if let Some(line) = scroll_to_line {
                    doc = doc.scroll_to_source_line(line);
                }
            }

            let existing_on_scroll = doc.on_scroll.clone();
            let view_on_scroll = view.on_scroll.clone();
            if existing_on_scroll.is_some() || view_on_scroll.is_some() {
                let anchors: Rc<[_]> = Rc::from(line_anchors);
                doc.on_scroll = Some(Callback::new(move |event: ScrollEvent| {
                    if let Some(cb) = &existing_on_scroll {
                        cb.emit(event);
                    }
                    if let Some(cb) = &view_on_scroll {
                        cb.emit(DiffScrollEvent {
                            pane,
                            scroll: event,
                            anchor: event
                                .source_line
                                .and_then(|row| scroll_anchor(&anchors, row)),
                        });
                    }
                }));
            }

            describe_pane(doc.into(), pane, changes)
        };

        let build_pane = |render: &DiffRender,
                          pane: DiffPane,
                          is_left: bool,
                          line_anchors: &[Option<DiffLineAnchor>],
                          selected_rows: Arc<[bool]>,
                          logical_offset: usize,
                          peer_source_lines: Option<Arc<Vec<Arc<str>>>>,
                          split_wrap_state: Option<SharedSplitWrapSync>,
                          segmented: bool|
         -> Element {
            let inner: Element = match view.backend {
                DiffViewBackend::TextArea => build_text_area(
                    render,
                    pane,
                    line_anchors,
                    Arc::clone(&selected_rows),
                    logical_offset,
                    peer_source_lines,
                    split_wrap_state,
                    segmented,
                ),
                DiffViewBackend::DocumentView => build_document_view(
                    render,
                    pane,
                    line_anchors,
                    selected_rows,
                    logical_offset,
                    peer_source_lines,
                    split_wrap_state,
                    segmented,
                ),
            };

            let right_pad = if is_left && view.single_scrollbar && view.effective_scrollbar() {
                1
            } else {
                0
            };

            let mut pane = Frame::new()
                .border(view.pane_border)
                .join_frame(view.join_frame)
                .padding((0, right_pad, 0, 0))
                .child(inner);

            if use_auto_pane_height || segmented {
                pane = pane.height(Length::Auto);
            }

            pane.into()
        };

        let build_split_content = |left_render: &DiffRender,
                                   right_render: &DiffRender,
                                   anchors: &[Option<DiffLineAnchor>],
                                   selected_rows: Arc<[bool]>,
                                   logical_offset: usize,
                                   segmented: bool| {
            let split_wrap_state = split_wrap_sync.then(new_split_wrap_sync_state);
            if let Some(ref sync) = split_wrap_state {
                let (left_cols, right_cols) = if segmented {
                    (0, 0)
                } else {
                    (
                        split_pane_standalone_scrollbar_cols(&view, DiffPane::Left),
                        split_pane_standalone_scrollbar_cols(&view, DiffPane::Right),
                    )
                };
                wrap_sync::set_split_wrap_scrollbar_cols(sync, left_cols, right_cols);
            }
            let left_peer_source_lines = split_wrap_sync.then(|| {
                Arc::new(
                    right_render
                        .lines
                        .iter()
                        .map(|line| Arc::clone(&line.text))
                        .collect::<Vec<_>>(),
                )
            });
            let right_peer_source_lines = split_wrap_sync.then(|| {
                Arc::new(
                    left_render
                        .lines
                        .iter()
                        .map(|line| Arc::clone(&line.text))
                        .collect::<Vec<_>>(),
                )
            });
            let left = build_pane(
                left_render,
                DiffPane::Left,
                true,
                anchors,
                Arc::clone(&selected_rows),
                logical_offset,
                left_peer_source_lines,
                split_wrap_state.clone(),
                segmented,
            );
            let right = build_pane(
                right_render,
                DiffPane::Right,
                false,
                anchors,
                selected_rows,
                logical_offset,
                right_peer_source_lines,
                split_wrap_state,
                segmented,
            );

            let mut stack = HStack::new().even_flex(true).child(left);
            if view.vertical_separator {
                stack = stack.child(
                    Divider::vertical()
                        .ch(view.vertical_separator_char)
                        .style(view.vertical_separator_style)
                        .join_frame(view.join_frame),
                );
            }
            stack = stack.child(right);
            if segmented {
                stack = stack.height(Length::Auto);
            }
            let element: Element = stack.into();
            if segmented {
                element.key(format!("diff-inline-split-band-{logical_offset}"))
            } else {
                element
            }
        };

        let build_unified_content = |render: &DiffRender,
                                     anchors: &[Option<DiffLineAnchor>],
                                     selected_rows: Arc<[bool]>,
                                     logical_offset: usize,
                                     segmented: bool| {
            let element = build_pane(
                render,
                DiffPane::Unified,
                false,
                anchors,
                selected_rows,
                logical_offset,
                None,
                None,
                segmented,
            );
            if segmented {
                element.key(format!("diff-inline-unified-band-{logical_offset}"))
            } else {
                element
            }
        };

        match view.mode {
            DiffViewMode::Split => {
                build_inline_content(&split_anchors, &view.inline_blocks, |start, end| {
                    let left = DiffRender::new(left_render.lines[start..end].to_vec());
                    let right = DiffRender::new(right_render.lines[start..end].to_vec());
                    build_split_content(
                        &left,
                        &right,
                        &split_anchors[start..end],
                        Arc::from(&split_selected_rows[start..end]),
                        start,
                        true,
                    )
                })
                .unwrap_or_else(|| {
                    vec![build_split_content(
                        &left_render,
                        &right_render,
                        &split_anchors,
                        Arc::clone(&split_selected_rows),
                        0,
                        parent_scroll,
                    )]
                })
            }
            DiffViewMode::Unified => {
                build_inline_content(&unified_anchors, &view.inline_blocks, |start, end| {
                    let render = DiffRender::new(unified_render.lines[start..end].to_vec());
                    build_unified_content(
                        &render,
                        &unified_anchors[start..end],
                        Arc::from(&unified_selected_rows[start..end]),
                        start,
                        true,
                    )
                })
                .unwrap_or_else(|| {
                    vec![build_unified_content(
                        &unified_render,
                        &unified_anchors,
                        Arc::clone(&unified_selected_rows),
                        0,
                        parent_scroll,
                    )]
                })
            }
        }
    }
}

mod gutter;
pub(crate) use gutter::*;

#[cfg(test)]
mod tests;
