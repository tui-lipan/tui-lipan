//! Layout measurement for [`DocumentView`](super::DocumentView).

use std::any::TypeId;
use std::cell::RefCell;
use std::hash::{BuildHasher, Hash, Hasher};
use std::rc::Rc;

use rustc_hash::FxHasher;

use super::DocumentView;
use super::format::{
    DocumentStyles, FormatCacheKey, PlainFormatter, SharedFormatKey, shared_format,
};
use super::planner::{auto_height_for_visual_plan, build_document_visual_metrics};
use crate::style::{Padding, ScrollbarVariant};

/// Cross-instance cache for the expensive wrap-aware measure path.
///
/// `view()` rebuilds fresh [`DocumentView`] values each frame; the per-widget
/// `measure_cache` is always cold. Keys use [`document_measure_cache_key`] so
/// theme-only palette updates (not represented in that key) still hit here.
type DocumentGeometrySharedKey = (u64, u16);
type DocumentGeometrySharedCache = crate::utils::gen_cache::GenerationalCache<
    DocumentGeometrySharedKey,
    (u16, u16),
    rustc_hash::FxBuildHasher,
>;

thread_local! {
    static DOCUMENT_GEOMETRY_SHARED_CACHE: RefCell<DocumentGeometrySharedCache> =
        RefCell::new(DocumentGeometrySharedCache::new(DOCUMENT_GEOMETRY_SHARED_CACHE_CAP));
}

/// Per-generation cap. Large enough for wide scroll timelines × scrollbar width
/// probes without constant eviction; the generational cache (see
/// [`crate::utils::gen_cache`]) keeps a second generation so resize sweeps keep
/// hitting instead of thrashing.
const DOCUMENT_GEOMETRY_SHARED_CACHE_CAP: usize = 16_384;

fn document_geometry_shared_lookup(key: u64, mw: u16) -> Option<(u16, u16)> {
    DOCUMENT_GEOMETRY_SHARED_CACHE.with(|c| c.borrow().get(&(key, mw)).copied())
}

fn document_geometry_shared_store(key: u64, mw: u16, size: (u16, u16)) {
    DOCUMENT_GEOMETRY_SHARED_CACHE.with(|c| c.borrow_mut().insert((key, mw), size));
}

/// Integrated-scrollbar chrome contributed by the first ancestor `Frame`.
///
/// A borderless `DocumentView` draws its integrated scrollbars on that frame's
/// edges, which costs no content column or row. Reconcile resolves this from the
/// node tree; the element measure pass has no tree and passes
/// [`ParentIntegrated::NONE`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct ParentIntegrated {
    pub v: bool,
    pub h: bool,
}

impl ParentIntegrated {
    /// No ancestor frame edge is available (or none has been resolved yet).
    pub(crate) const NONE: Self = Self { v: false, h: false };

    fn is_none(self) -> bool {
        !self.v && !self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DocumentMeasureCacheEntry {
    pub key: u64,
    pub max_w: Option<u16>,
    pub size: (u16, u16),
}

pub(crate) fn gutter_total_width(base_width: u16, gap: u16) -> u16 {
    base_width.saturating_add(if base_width > 0 { gap } else { 0 })
}

pub(crate) fn resolved_gutter_base_width(
    total_lines: usize,
    line_numbers: bool,
    min_line_number_width: u8,
    line_number_separator: bool,
    line_number_content_gap: u16,
    gutter_col_width: u16,
) -> u16 {
    if gutter_col_width > 0 {
        gutter_col_width
    } else if line_numbers {
        gutter_width(
            total_lines,
            min_line_number_width,
            line_number_separator,
            line_number_content_gap,
        )
    } else {
        0
    }
}

/// Columns a *standalone* vertical scrollbar takes out of the content area.
///
/// `integrated_track` is true when an `Integrated` scrollbar has chrome to draw
/// on: the DocumentView's own border, or the first ancestor `Frame` that
/// exposes an edge for it. Drawing over existing chrome costs no column.
pub(crate) fn standalone_scrollbar_cols(
    enabled: bool,
    variant: ScrollbarVariant,
    gap: u16,
    integrated_track: bool,
) -> u16 {
    let integrated = enabled && matches!(variant, ScrollbarVariant::Integrated) && integrated_track;
    if enabled && !integrated {
        1u16.saturating_add(gap)
    } else {
        0
    }
}

pub(crate) fn content_width_from_inner(
    inner_w: u16,
    gutter_total: u16,
    scrollbar_cols: u16,
) -> u16 {
    inner_w
        .saturating_sub(gutter_total)
        .saturating_sub(scrollbar_cols)
}

/// Whether the horizontal scrollbar is drawn *on* chrome instead of taking a
/// content row. See [`standalone_scrollbar_cols`] for `integrated_track`.
pub(crate) fn h_scrollbar_over_border(
    h_scrollbar: bool,
    h_scrollbar_variant: ScrollbarVariant,
    integrated_track: bool,
) -> bool {
    h_scrollbar && matches!(h_scrollbar_variant, ScrollbarVariant::Integrated) && integrated_track
}

pub(crate) fn h_scrollbar_visible(
    h_scrollbar: bool,
    wrap: bool,
    max_line_width: usize,
    content_w: u16,
) -> bool {
    h_scrollbar && !wrap && max_line_width > content_w as usize
}

pub(crate) fn visual_height_with_chrome(
    total_visual_lines: usize,
    padding: Padding,
    border: bool,
    h_scrollbar_visible: bool,
    h_scrollbar_over_border: bool,
) -> u16 {
    let mut visual_h = total_visual_lines.min(u16::MAX as usize) as u16;
    if h_scrollbar_visible && !h_scrollbar_over_border {
        visual_h = visual_h.saturating_add(1);
    }
    visual_h = visual_h.saturating_add(padding.vertical());
    if border {
        visual_h = visual_h.saturating_add(2);
    }
    visual_h
}

/// Measure the natural (unconstrained) size of a `DocumentView`.
///
/// The element measure pass has no node tree, so it cannot see an ancestor
/// `Frame` that would host an integrated scrollbar. Reconcile does, and calls
/// [`measure_document_view_with`] with the resolved edges.
pub fn measure_document_view(dv: &DocumentView) -> (u16, u16) {
    measure_document_view_with(dv, ParentIntegrated::NONE)
}

/// [`measure_document_view`], told which ancestor-frame edges host integrated
/// scrollbars for this widget.
pub(crate) fn measure_document_view_with(
    dv: &DocumentView,
    parent: ParentIntegrated,
) -> (u16, u16) {
    if dv.image_resolver.is_some() && matches!(dv.width, crate::style::Length::Auto) {
        return measure_formatted_unconstrained(dv, parent);
    }
    let line_count = crate::text::line_index::count_lines(&dv.value);
    let max_line_w = dv
        .value
        .split('\n')
        .map(|l| unicode_width::UnicodeWidthStr::width(l) as u16)
        .max()
        .unwrap_or(0);
    let gutter = resolved_gutter_base_width(
        line_count,
        dv.line_numbers,
        dv.min_line_number_width,
        dv.line_number_separator,
        dv.line_number_content_gap,
        dv.gutter_col_width,
    );
    let border_w: u16 = if dv.border { 2 } else { 0 };
    let scrollbar_cols = standalone_scrollbar_cols(
        dv.scrollbar,
        dv.scrollbar_config.variant,
        dv.scrollbar_config.gap,
        dv.border || parent.v,
    );
    let w = max_line_w
        .saturating_add(gutter_total_width(gutter, dv.gutter_gap))
        .saturating_add(border_w)
        .saturating_add(dv.padding.horizontal())
        .saturating_add(scrollbar_cols);
    let h = line_count as u16;
    (w, h)
}

/// Measure with a width constraint, computing wrap-aware visual-line height.
///
/// When `height = Length::Auto`, this calls [`flatten_blocks`] with the actual
/// content width so the VStack measure pass allocates the correct number of
/// rows instead of the raw source-line count. This also accounts for a visible
/// standalone horizontal scrollbar when wrapping is disabled.
pub fn measure_document_view_constrained(dv: &DocumentView, max_w: Option<u16>) -> (u16, u16) {
    measure_document_view_constrained_with(dv, max_w, ParentIntegrated::NONE)
}

/// [`measure_document_view_constrained`], told which ancestor-frame edges host
/// integrated scrollbars for this widget. `parent` participates in the measure
/// cache key, so the tree-aware and tree-blind results never alias.
pub(crate) fn measure_document_view_constrained_with(
    dv: &DocumentView,
    max_w: Option<u16>,
    parent: ParentIntegrated,
) -> (u16, u16) {
    let cache_key = document_measure_cache_key(dv, parent);
    for entry in dv.measure_cache.borrow().iter().flatten() {
        if entry.key == cache_key && entry.max_w == max_w {
            return entry.size;
        }
    }

    let is_auto_height = matches!(dv.resolved_height(), crate::style::Length::Auto);

    // Shared geometry cache: keyed by (cache_key, mw).  For the unconstrained
    // (`max_w = None`) and zero-width paths we use `mw = 0` as a sentinel -
    // both produce the natural size without any wrapping.
    if is_auto_height {
        let shared_mw = max_w.unwrap_or(0);
        if let Some(size) = document_geometry_shared_lookup(cache_key, shared_mw) {
            cache_measured_size(dv, cache_key, max_w, size);
            return size;
        }
    }

    if !is_auto_height {
        let size = measure_document_view_with(dv, parent);
        cache_measured_size(dv, cache_key, max_w, size);
        return size;
    }

    let Some(mw) = max_w.filter(|&w| w > 0) else {
        let size = if dv.formatter.is_some() {
            measure_formatted_unconstrained(dv, parent)
        } else {
            let (nat_w, nat_h) = measure_document_view_with(dv, parent);
            (
                nat_w,
                visual_height_with_chrome(nat_h as usize, dv.padding, dv.border, false, false),
            )
        };
        document_geometry_shared_store(cache_key, 0, size);
        cache_measured_size(dv, cache_key, max_w, size);
        return size;
    };

    // Only auto width depends on the widest source line. Other widths get
    // their height from the visual plan, except when no content fits.
    let natural = matches!(dv.width, crate::style::Length::Auto)
        .then(|| measure_document_view_with(dv, parent));

    // Determine the effective outer width (mirrors reconcile logic).
    let border_w: u16 = if dv.border { 2 } else { 0 };
    let scrollbar_cols = standalone_scrollbar_cols(
        dv.scrollbar,
        dv.scrollbar_config.variant,
        dv.scrollbar_config.gap,
        dv.border || parent.v,
    );
    let layout_w = dv.width.resolve(mw, natural.map_or(0, |(w, _)| w)).min(mw);

    let inner_w = layout_w
        .saturating_sub(border_w)
        .saturating_sub(dv.padding.horizontal());

    let mut dv_node = super::node::DocumentViewNode::from(dv.clone());
    // `auto_height_for_visual_plan` reserves a row for a standalone horizontal
    // scrollbar; tell the node which edges the ancestor frame already provides.
    dv_node.parent_integrated_v = parent.v;
    dv_node.parent_integrated_h = parent.h;

    // Keep measure path fully deterministic: no visual cache shortcuts while
    // we are converging reconcile/measure geometry behavior.
    dv_node.visual_cache.key = None;

    let doc = format_document_for_measure(dv, &dv_node.doc_styles);

    let (content_w, visual_line_count, max_line_width) =
        build_document_visual_metrics(&dv_node, &doc, inner_w, scrollbar_cols);

    if content_w == 0 {
        let (_, nat_h) = natural.unwrap_or_else(|| measure_document_view_with(dv, parent));
        let size = (layout_w, nat_h);
        document_geometry_shared_store(cache_key, mw, size);
        cache_measured_size(dv, cache_key, max_w, size);
        return size;
    }

    let visual_h =
        auto_height_for_visual_plan(&dv_node, visual_line_count, max_line_width, content_w);

    let size = (layout_w, visual_h);
    document_geometry_shared_store(cache_key, mw, size);
    cache_measured_size(dv, cache_key, max_w, size);
    size
}

/// Built-in formatters can prepare the final styled document during measurement.
/// Custom formatters may return geometry-only blocks, which must never reach paint.
fn format_document_for_measure(
    dv: &DocumentView,
    styles: &DocumentStyles,
) -> Rc<super::format::SharedDocument> {
    let formatter = dv.formatter.as_deref().unwrap_or(&PlainFormatter);
    let shareable = FormatCacheKey::shareable(formatter);
    let format_key = if shareable {
        SharedFormatKey::Display(FormatCacheKey::with_value_hash(
            formatter,
            dv.layout_content_fingerprint(),
            dv.content_type.as_deref(),
            styles,
        ))
    } else {
        SharedFormatKey::Measure(document_measure_format_cache_key(dv))
    };

    let local_key = rustc_hash::FxBuildHasher.hash_one(format_key);
    if let Some((cached, doc)) = &*dv.measure_format_cache.borrow()
        && *cached == local_key
    {
        return Rc::clone(doc);
    }

    let doc = shared_format(
        format_key,
        formatter,
        &dv.value,
        dv.content_type.as_deref(),
        shareable.then_some(styles),
    );
    *dv.measure_format_cache.borrow_mut() = Some((local_key, Rc::clone(&doc)));
    doc
}

/// Measure an auto-height formatted `DocumentView` without a width constraint,
/// honoring formatter transformations (such as markdown spacing) while sizing
/// tables and code blocks from their natural content.
fn measure_formatted_unconstrained(dv: &DocumentView, parent: ParentIntegrated) -> (u16, u16) {
    let border_w: u16 = if dv.border { 2 } else { 0 };
    let scrollbar_cols = standalone_scrollbar_cols(
        dv.scrollbar,
        dv.scrollbar_config.variant,
        dv.scrollbar_config.gap,
        dv.border || parent.v,
    );

    let mut dv_node = super::node::DocumentViewNode::from(dv.clone());
    dv_node.parent_integrated_v = parent.v;
    dv_node.parent_integrated_h = parent.h;
    dv_node.visual_cache.key = None;
    dv_node.wrap = false;
    dv_node.table_wrap = false;
    dv_node.table_width_mode = super::DocumentTableWidthMode::Content;
    if !matches!(dv_node.code_block_width, crate::style::Length::Px(_)) {
        dv_node.code_block_width = crate::style::Length::Auto;
    }

    let doc = format_document_for_measure(dv, &dv_node.doc_styles);
    let (_, visual_line_count, max_line_width) =
        build_document_visual_metrics(&dv_node, &doc, u16::MAX, scrollbar_cols);

    let line_count_for_gutter = if dv.line_numbers
        && matches!(dv.line_number_mode, super::DocumentLineNumberMode::Visual)
    {
        visual_line_count.max(1)
    } else {
        crate::text::line_index::count_lines(&dv.value)
    };
    let gutter = resolved_gutter_base_width(
        line_count_for_gutter,
        dv.line_numbers,
        dv.min_line_number_width,
        dv.line_number_separator,
        dv.line_number_content_gap,
        dv.gutter_col_width,
    );
    let w = max_line_width
        .saturating_add(gutter_total_width(gutter, dv.gutter_gap))
        .saturating_add(border_w)
        .saturating_add(dv.padding.horizontal())
        .saturating_add(scrollbar_cols);
    let h = visual_height_with_chrome(visual_line_count, dv.padding, dv.border, false, false);
    (w, h)
}

fn cache_measured_size(dv: &DocumentView, key: u64, max_w: Option<u16>, size: (u16, u16)) {
    let new_entry = Some(DocumentMeasureCacheEntry { key, max_w, size });
    let mut slots = dv.measure_cache.borrow_mut();
    if slots[0] == new_entry {
        return;
    }
    slots[1] = slots[0];
    slots[0] = new_entry;
}

/// Hash that covers only the inputs to geometry-only formatting during
/// measurement. Width is excluded because the formatted document is
/// width-independent, and themed document styles are excluded because they do
/// not affect measured geometry.
fn document_measure_format_cache_key(dv: &DocumentView) -> u64 {
    let mut h = FxHasher::default();
    dv.layout_content_fingerprint().hash(&mut h);
    dv.content_type.hash(&mut h);
    dv.formatter
        .as_ref()
        .map(|f| f.as_any().type_id())
        .unwrap_or(TypeId::of::<PlainFormatter>())
        .hash(&mut h);
    dv.formatter
        .as_ref()
        .map(|f| f.measure_cache_key())
        .hash(&mut h);
    h.finish()
}

/// Base portion of the document measure cache key - all geometry fields except
/// the mutable split-wrap sync state.
///
/// Recomputed on every call: the fields are public and builders can change them
/// on a clone of an already measured view, so caching on content alone goes stale.
/// The expensive part, the content fingerprint, is cached separately.
fn document_measure_base_key(dv: &DocumentView) -> u64 {
    let mut h = FxHasher::default();

    dv.layout_content_fingerprint().hash(&mut h);
    dv.content_type.hash(&mut h);
    dv.formatter
        .as_ref()
        .map(|f| f.measure_cache_key())
        .hash(&mut h);

    dv.image_resolver.as_ref().map(|r| r.id).hash(&mut h);
    dv.width.hash(&mut h);
    dv.resolved_height().hash(&mut h);
    dv.wrap.hash(&mut h);
    dv.border.hash(&mut h);
    dv.padding.hash(&mut h);

    dv.scrollbar.hash(&mut h);
    dv.scrollbar_config.variant.hash(&mut h);
    dv.scrollbar_config.gap.hash(&mut h);
    dv.h_scrollbar.hash(&mut h);
    dv.focusable.hash(&mut h);
    dv.h_scrollbar_variant.hash(&mut h);

    dv.line_numbers.hash(&mut h);
    dv.line_number_mode.hash(&mut h);
    dv.min_line_number_width.hash(&mut h);
    dv.line_number_separator.hash(&mut h);
    dv.line_number_content_gap.hash(&mut h);
    dv.gutter_col_width.hash(&mut h);
    dv.gutter_gap.hash(&mut h);
    dv.peer_source_content_fingerprint().hash(&mut h);

    dv.table_wrap.hash(&mut h);
    dv.table_width_mode.hash(&mut h);
    dv.table_outer_frame.hash(&mut h);
    dv.table_column_separators.hash(&mut h);
    dv.table_row_separators.hash(&mut h);
    dv.table_cell_padding.hash(&mut h);
    dv.table_border_variant.hash(&mut h);
    dv.code_block_width.hash(&mut h);
    dv.code_block_padding.hash(&mut h);
    dv.code_block_header.hash(&mut h);
    dv.code_block_inset.hash(&mut h);
    #[cfg(all(feature = "markdown", feature = "diff-view"))]
    (dv.diff_block_mode, dv.diff_block_line_numbers).hash(&mut h);

    h.finish()
}

fn document_measure_cache_key(dv: &DocumentView, parent: ParentIntegrated) -> u64 {
    let key = document_measure_content_key(dv);
    if parent.is_none() {
        return key;
    }
    let mut h = FxHasher::default();
    key.hash(&mut h);
    parent.hash(&mut h);
    h.finish()
}

fn document_measure_content_key(dv: &DocumentView) -> u64 {
    let base = document_measure_base_key(dv);

    #[cfg(feature = "diff-view")]
    if dv.split_wrap_sync.is_some() {
        let mut h = FxHasher::default();
        base.hash(&mut h);
        let pane_width_hint =
            if let (Some(sync), Some(side)) = (&dv.split_wrap_sync, dv.split_wrap_side) {
                crate::widgets::diff_view::split_wrap_pane_widths(sync, side)
            } else {
                None
            };
        pane_width_hint.hash(&mut h);
        let split_wrap_sb = dv
            .split_wrap_sync
            .as_ref()
            .map(crate::widgets::diff_view::split_wrap_scrollbar_cols_pair);
        split_wrap_sb.hash(&mut h);
        let split_wrap_lp = dv
            .split_wrap_sync
            .as_ref()
            .map(crate::widgets::diff_view::split_wrap_layout_pass)
            .unwrap_or(0);
        split_wrap_lp.hash(&mut h);
        return h.finish();
    }

    base
}

/// Calculate the gutter width for line numbers.
pub(crate) fn gutter_width(
    total_lines: usize,
    min_digits: u8,
    show_separator: bool,
    content_gap: u16,
) -> u16 {
    // "NNN │ " when separator is enabled; digits only when disabled.
    let digits = if total_lines == 0 {
        1
    } else {
        (total_lines as f64).log10().floor() as u16 + 1
    }
    .max(min_digits as u16);
    digits
        .saturating_add(if show_separator { 2 } else { 0 })
        .saturating_add(content_gap)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use super::*;
    use crate::style::{Color, Length, ScrollbarConfig, Style};
    #[cfg(feature = "markdown")]
    use crate::widgets::document_view::node::{DocumentFlattenCtx, flatten_blocks};
    use crate::widgets::{
        ContentFormatter, DocumentView, FormatInput, FormattedBlock, FormattedDocument,
        FormattedLine,
    };

    fn integrated_doc(value: &str) -> DocumentView {
        DocumentView::new(value.to_string())
            .border(false)
            .scrollbar(true)
            .scrollbar_config(
                ScrollbarConfig::new().variant(crate::style::ScrollbarVariant::Integrated),
            )
    }

    const PARENT_V_EDGE: ParentIntegrated = ParentIntegrated { v: true, h: false };

    #[test]
    fn ancestor_frame_edge_drops_the_standalone_column_from_the_natural_width() {
        let dv = integrated_doc("a short line");

        let (blind_w, _) = measure_document_view_with(&dv, ParentIntegrated::NONE);
        let (framed_w, _) = measure_document_view_with(&dv, PARENT_V_EDGE);

        assert_eq!(
            blind_w,
            framed_w + 1,
            "an integrated bar hosted by an ancestor frame costs no content column"
        );
    }

    #[test]
    fn parent_frame_edge_participates_in_the_measure_cache_key() {
        // The same DocumentView is measured by the tree-blind element pass and
        // again by reconcile, which knows about the frame. The two results must
        // not alias through the measure cache, in either order.
        // `Auto` width so the measured size reflects the content, not the
        // 40-column bound: `Flex` would clamp both results to `max_w` and hide
        // any aliasing.
        let dv = integrated_doc("a short line")
            .width(Length::Auto)
            .height(Length::Auto);

        let blind = measure_document_view_constrained_with(&dv, Some(40), ParentIntegrated::NONE);
        let framed = measure_document_view_constrained_with(&dv, Some(40), PARENT_V_EDGE);
        // The second call must not be served the first one's cache entry: the
        // frame-aware measure is exactly one column narrower.
        assert_eq!(
            blind.0,
            framed.0 + 1,
            "frame-aware measure aliased the tree-blind cache entry"
        );
        // And the reverse order is served correctly too.
        assert_eq!(
            measure_document_view_constrained_with(&dv, Some(40), PARENT_V_EDGE),
            framed
        );
        assert_eq!(
            measure_document_view_constrained_with(&dv, Some(40), ParentIntegrated::NONE),
            blind
        );
    }

    #[test]
    fn constrained_measure_resolves_percent_width_from_max_width() {
        let dv = DocumentView::new("a short line")
            .width(Length::Percent(50))
            .height(Length::Auto)
            .wrap(true)
            .border(false);

        let (w, _) = measure_document_view_constrained(&dv, Some(60));
        assert_eq!(w, 30);
    }

    #[test]
    fn constrained_measure_preserves_source_height_when_border_consumes_width() {
        let dv = DocumentView::new("界\na\u{301}\n")
            .width(Length::Px(2))
            .height(Length::Auto)
            .wrap(true)
            .border(true);

        assert_eq!(measure_document_view_constrained(&dv, Some(40)), (2, 3));
    }

    #[test]
    fn constrained_measure_percent_width_without_max_uses_natural_size() {
        let dv = DocumentView::new("hello")
            .width(Length::Percent(50))
            .height(Length::Auto)
            .wrap(true)
            .border(false);

        let natural = measure_document_view(&dv);
        let measured = measure_document_view_constrained(&dv, None);
        assert_eq!(measured, natural);
    }

    #[test]
    fn constrained_measure_auto_width_includes_scrollbar_chrome() {
        let dv = DocumentView::new("hello")
            .width(Length::Auto)
            .height(Length::Auto)
            .border(false)
            .scrollbar_config(ScrollbarConfig::new().gap(2));

        let measured = measure_document_view_constrained(&dv, Some(60));

        assert_eq!(measured, (8, 1));
    }

    #[test]
    fn gutter_width_respects_min_digits() {
        assert_eq!(gutter_width(9, 0, true, 0), 3);
        assert_eq!(gutter_width(9, 4, true, 0), 6);
    }

    #[test]
    fn gutter_width_excludes_separator_when_disabled() {
        assert_eq!(gutter_width(9, 0, false, 0), 1);
        assert_eq!(gutter_width(120, 0, false, 0), 3);
    }

    #[test]
    fn gutter_width_includes_content_gap_and_separator_interaction() {
        assert_eq!(gutter_width(9, 0, false, 2), 3);
        assert_eq!(gutter_width(9, 0, true, 2), 5);
        assert_eq!(gutter_width(120, 0, true, 3), 8);
    }

    #[test]
    fn measure_respects_min_line_number_width() {
        let dv = DocumentView::new("x")
            .line_numbers(true)
            .min_line_number_width(4)
            .border(false)
            .scrollbar(false);
        let (w, h) = measure_document_view(&dv);
        assert_eq!(w, 7);
        assert_eq!(h, 1);
    }

    #[test]
    fn measure_line_numbers_shrinks_when_separator_disabled() {
        let with_separator = DocumentView::new("x")
            .line_numbers(true)
            .line_number_separator(true)
            .border(false);
        let without_separator = DocumentView::new("x")
            .line_numbers(true)
            .line_number_separator(false)
            .border(false);

        let (with_w, with_h) = measure_document_view(&with_separator);
        let (without_w, without_h) = measure_document_view(&without_separator);

        assert_eq!(with_h, without_h);
        assert_eq!(with_w, without_w.saturating_add(2));
    }

    #[test]
    fn measure_line_numbers_includes_content_gap() {
        let dv = DocumentView::new("x")
            .line_numbers(true)
            .line_number_separator(false)
            .line_number_content_gap(2)
            .border(false)
            .scrollbar(false);
        let (w, h) = measure_document_view(&dv);
        assert_eq!(w, 4);
        assert_eq!(h, 1);
    }

    #[test]
    fn auto_height_counts_standalone_horizontal_scrollbar_row() {
        let dv = DocumentView::new("123456789\nabc")
            .width(Length::Px(5))
            .height(Length::Auto)
            .wrap(false)
            .scrollbar(false)
            .h_scrollbar(true)
            .border(false);

        let (w, h) = measure_document_view_constrained(&dv, Some(5));
        assert_eq!(w, 5);
        assert_eq!(h, 3);
    }

    #[test]
    fn auto_height_with_custom_gutter_uses_gutter_width_for_overflow() {
        let dv = DocumentView::new("123456789\nabc")
            .width(Length::Px(10))
            .height(Length::Auto)
            .line_numbers(false)
            .gutter_lines(Arc::new(vec![vec![], vec![]]), 5)
            .wrap(false)
            .scrollbar(false)
            .h_scrollbar(true)
            .border(false);

        let (w, h) = measure_document_view_constrained(&dv, Some(10));
        assert_eq!(w, 10);
        assert_eq!(h, 3);
    }

    #[test]
    fn measure_includes_gutter_gap() {
        let dv = DocumentView::new("x")
            .line_numbers(true)
            .gutter_inset(1)
            .border(false)
            .scrollbar(false);
        let (w, h) = measure_document_view(&dv);
        assert_eq!(w, 5);
        assert_eq!(h, 1);
    }

    #[test]
    fn constrained_measure_cache_reuses_and_invalidates_by_value() {
        let dv = DocumentView::new("hello world")
            .width(Length::Px(10))
            .height(Length::Auto)
            .wrap(true)
            .border(false);

        let first = measure_document_view_constrained(&dv, Some(10));
        let second = measure_document_view_constrained(&dv, Some(10));
        assert_eq!(first, second);

        let mut changed = dv.clone();
        changed.value = "hello world\nsecond line".into();
        let third = measure_document_view_constrained(&changed, Some(10));
        assert_ne!(first, third);
    }

    #[test]
    fn measure_format_cache_key_ignores_themed_document_styles() {
        let base = DocumentView::new("hello world\nsecond line")
            .width(Length::Px(20))
            .height(Length::Auto)
            .wrap(true)
            .border(false);

        let mut styles = crate::widgets::DocumentStyles::default();
        styles.heading_styles[0] = Style::new().fg(Color::rgb(10, 20, 30)).bold();
        styles.list_item_style = Style::new().fg(Color::rgb(200, 100, 50));
        let themed = base.clone().doc_styles(styles);

        assert_eq!(
            document_measure_format_cache_key(&base),
            document_measure_format_cache_key(&themed)
        );
        assert_eq!(
            measure_document_view_constrained(&base, Some(20)),
            measure_document_view_constrained(&themed, Some(20))
        );
    }

    #[derive(Clone)]
    struct CountingMeasureFormatter {
        calls: Rc<Cell<usize>>,
        text: Arc<str>,
    }

    impl ContentFormatter for CountingMeasureFormatter {
        fn clone_box(&self) -> Box<dyn ContentFormatter> {
            Box::new(self.clone())
        }

        fn format(&self, input: FormatInput<'_>) -> FormattedDocument {
            self.measure_format(input)
        }

        fn measure_format(&self, input: FormatInput<'_>) -> FormattedDocument {
            assert_eq!(input.value, self.text.as_ref());
            assert!(input.document_styles.is_none());
            self.calls.set(self.calls.get() + 1);
            FormattedDocument {
                blocks: vec![FormattedBlock::Lines(vec![FormattedLine {
                    spans: vec![crate::style::Span::new(self.text.clone())],
                    source_line: 0,
                    indent: 0,
                    links: Vec::new(),
                }])],
            }
        }

        fn measure_cache_key(&self) -> u64 {
            7
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }

        fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
            self
        }
    }

    #[test]
    fn measurement_shares_live_documents_and_releases_obsolete_text() {
        let calls = Rc::new(Cell::new(0));
        let formatter = CountingMeasureFormatter {
            calls: calls.clone(),
            text: Arc::from("shared content"),
        };
        let text = Arc::downgrade(&formatter.text);

        let a = DocumentView::new("shared content")
            .formatter(formatter.clone())
            .width(Length::Px(20))
            .height(Length::Auto)
            .wrap(true)
            .border(false);
        let b = DocumentView::new("shared content")
            .formatter(formatter)
            .width(Length::Px(20))
            .height(Length::Auto)
            .wrap(true)
            .border(false);

        let _ = measure_document_view_constrained(&a, Some(20));
        let _ = measure_document_view_constrained(&b, Some(15));
        assert_eq!(calls.get(), 1);

        // A stream of revisions must not keep obsolete formatted text alive
        // after the views using it have gone away.
        drop(a);
        drop(b);
        assert!(text.upgrade().is_none());
    }

    #[test]
    fn inline_wrapped_default_flex_height_matches_explicit_auto_measurement() {
        let explicit_auto = DocumentView::new("hello _now_ms wrapped content")
            .width(Length::Px(10))
            .height(Length::Auto)
            .wrap(true)
            .scrollbar(false)
            .h_scrollbar(false)
            .focusable(false)
            .border(false);

        let implicit_auto = DocumentView::new("hello _now_ms wrapped content")
            .width(Length::Px(10))
            .wrap(true)
            .scrollbar(false)
            .h_scrollbar(false)
            .focusable(false)
            .border(false);

        assert_eq!(
            measure_document_view_constrained(&implicit_auto, Some(10)),
            measure_document_view_constrained(&explicit_auto, Some(10))
        );
    }

    #[test]
    fn focusable_wrapped_default_flex_does_not_implicitly_auto_height() {
        let dv = DocumentView::new("hello _now_ms wrapped content")
            .width(Length::Px(10))
            .wrap(true)
            .scrollbar(false)
            .h_scrollbar(false)
            .focusable(true)
            .border(false);

        let natural = measure_document_view(&dv);
        assert_eq!(measure_document_view_constrained(&dv, Some(10)), natural);
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_stream_reuses_complete_blocks_in_measure_and_display() {
        use crate::widgets::document_view::{FormatCache, MarkdownSpacing};

        let styles = Rc::new(DocumentStyles::default());
        let mut cache = FormatCache::default();
        for spacing in [
            MarkdownSpacing::BALANCED,
            MarkdownSpacing::LOOSE,
            MarkdownSpacing::COMPACT,
        ] {
            let mut source = format!("~~~txt\n{}~~~\n\nNext:\n", "fixed body 🌿\n".repeat(90));
            let mut original: Option<Arc<str>> = None;
            let chunks = [
                "",
                "\n- first\n",
                "\n  - nested\n",
                "    ```rs\n    a\n\n",
                "    b\n    ```",
                "\n- second\n\n",
                "> quote\n",
                ">\n> > inside\n\n",
                "a | b\n",
                "---",
                " | ---\n",
                "1 | **x",
                "**\n\n",
                "### Title\n---\n\n",
                "```rust\nlet a = 1;\n\n",
                "``",
                "`\n\n",
                "last [link",
                "](https://example.org)",
            ];
            for (step, chunk) in chunks.into_iter().enumerate() {
                source.push_str(chunk);
                let dv = DocumentView::new(source.clone()).markdown_spacing(spacing);
                let measure = || format_document_for_measure(&dv, &styles);
                let mut display = || {
                    cache
                        .resolve_shared(
                            dv.formatter.as_ref(),
                            &dv.value,
                            None,
                            dv.content_type.as_ref(),
                            &styles,
                        )
                        .1
                };
                let (a, b) = if step % 2 == 0 {
                    (measure(), display())
                } else {
                    (display(), measure())
                };
                assert!(Rc::ptr_eq(&a, &b));
                let cold = dv.formatter.as_ref().unwrap().format(FormatInput {
                    value: &source,
                    content_type: dv.content_type.as_deref(),
                    document_styles: Some(&styles),
                });
                // Compare nested spans, source positions and spacers as well as text.
                assert_eq!(
                    format!("{:?}", a.blocks),
                    format!("{:?}", cold.blocks),
                    "chunk {step}"
                );
                let FormattedBlock::CodeBlock(code) = &a.blocks[0] else {
                    panic!("missing fence")
                };
                // A fresh parse joins the fence lines into a new allocation.
                assert!(
                    Arc::ptr_eq(
                        original.get_or_insert_with(|| code.code.clone()),
                        &code.code
                    ),
                    "reparsed the prefix at chunk {step}"
                );
            }
            // Even when the lookup prefix matches, a middle edit must invalidate the block.
            let edit = source.rfind("fixed body").unwrap();
            source.replace_range(edit..edit + 1, "E");
            source.push_str(" extra");
            let dv = DocumentView::new(source).markdown_spacing(spacing);
            let fresh = format_document_for_measure(&dv, &styles);
            let FormattedBlock::CodeBlock(code) = &fresh.blocks[0] else {
                panic!("missing fence")
            };
            assert!(code.code.contains('E'));
        }
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_stream_renders_identically_to_cold_inside_growing_paragraph_list_and_fence() {
        use crate::TestBackend;
        use crate::core::component::{Component, Context, Update};
        use crate::core::element::Element;

        #[derive(Clone)]
        struct ColdMarkdown(crate::widgets::document_view::MarkdownFormatter);
        impl ContentFormatter for ColdMarkdown {
            fn format(&self, input: FormatInput<'_>) -> FormattedDocument {
                self.0.format(input)
            }
            fn cache_key(&self) -> u64 {
                self.0.cache_key()
            }
            fn measure_cache_key(&self) -> u64 {
                self.0.measure_cache_key()
            }
            fn as_any(&self) -> &dyn std::any::Any {
                self
            }
            fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
                self
            }
            fn clone_box(&self) -> Box<dyn ContentFormatter> {
                Box::new(self.clone())
            }
        }

        struct StreamHost {
            cold_only: bool,
        }
        #[derive(Default)]
        struct StreamState {
            value: Arc<str>,
        }
        impl Component for StreamHost {
            type Message = Arc<str>;
            type Properties = ();
            type State = StreamState;

            fn create_state(&self, _: &()) -> StreamState {
                StreamState::default()
            }

            fn update(&mut self, msg: Arc<str>, ctx: &mut Context<Self>) -> Update {
                ctx.state.value = msg;
                Update::full()
            }

            fn view(&self, ctx: &Context<Self>) -> Element {
                let base = DocumentView::new(ctx.state.value.clone())
                    .markdown()
                    .width(Length::Px(60))
                    .height(Length::Px(24))
                    .wrap(true)
                    .border(false)
                    .scrollbar(false);
                if self.cold_only {
                    base.formatter(ColdMarkdown(
                        crate::widgets::document_view::MarkdownFormatter::default(),
                    ))
                    .into()
                } else {
                    base.into()
                }
            }
        }

        let scenarios: [(&str, String, Vec<&str>); 4] = [
            (
                "long_paragraph",
                "Streaming prose with **bold**, `code`, and [link](https://example.org) and café 🌿. "
                    .repeat(12),
                vec![
                    "more *italic* ",
                    "and **strong** ",
                    "e\u{0301} 👨‍👩‍👧‍👦 ",
                    "final words.",
                ],
            ),
            (
                "tight_list",
                (0..30)
                    .map(|i| format!("- Item {i} with **bold{i}** and `code{i}`\n"))
                    .collect(),
                vec![
                    "- Item 30 start ",
                    "with [url](https://example.org)\n",
                    "  - nested item\n",
                    "- Item 31 end",
                ],
            ),
            (
                "growing_fence",
                format!(
                    "```rust\n{}",
                    "let value = compute(42);\n".repeat(30)
                ),
                vec![
                    "let next = 1;\n",
                    "``",
                    "`",
                    "rust\n",
                    "let reopened = 2;\n",
                    "```\nAfter fence.",
                ],
            ),
            (
                "table_absorbing_unterminated_rows",
                format!(
                    "{}\n\nName | Status\n--- | ---\nThe next service name",
                    "Leading report context line for table streaming. ".repeat(12)
                ),
                vec![
                    " | online\n",
                    "- second service name",
                    " | degraded\n",
                    "plain paragraph after table\n",
                ],
            ),
        ];

        let viewport = crate::style::Rect {
            x: 0,
            y: 0,
            w: 60,
            h: 24,
        };
        for (name, mut source, chunks) in scenarios {
            let mut live =
                TestBackend::new_with_viewport(StreamHost { cold_only: false }, viewport);
            live.dispatch(Arc::from(source.as_str())).unwrap();

            for (step, chunk) in chunks.into_iter().enumerate() {
                source.push_str(chunk);
                live.dispatch(Arc::from(source.as_str())).unwrap();
                let streamed_frame = live.capture_frame();

                let mut cold =
                    TestBackend::new_with_viewport(StreamHost { cold_only: true }, viewport);
                cold.dispatch(Arc::from(source.as_str())).unwrap();
                assert_eq!(
                    streamed_frame.cells,
                    cold.capture_frame().cells,
                    "rendered cells diverged from cold in {name} step {step}"
                );
            }

            // Middle edit with identical 512-byte prefix must invalidate and match cold.
            let edit_at = 540.min(source.len().saturating_sub(1));
            let edit_at = source.floor_char_boundary(edit_at);
            source.insert_str(edit_at, "EDITED ");
            live.dispatch(Arc::from(source.as_str())).unwrap();
            let mut cold = TestBackend::new_with_viewport(StreamHost { cold_only: true }, viewport);
            cold.dispatch(Arc::from(source.as_str())).unwrap();
            assert_eq!(
                live.capture_frame().cells,
                cold.capture_frame().cells,
                "middle edit failed to invalidate in {name}"
            );
        }
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_list_measure_matches_rendered_visual_line_count() {
        use crate::widgets::document_view::MarkdownFormatter;

        let dv = DocumentView::new(
            "1. I dug deeper and the remaining memory growth was not the keyed screen anymore - it was PTY transport/state being kept app-global and surviving session switches.",
        )
        .formatter(MarkdownFormatter::default())
        .content_type("markdown")
        .width(Length::Px(60))
        .height(Length::Auto)
        .wrap(true)
        .border(false)
        .scrollbar(false)
        .h_scrollbar(false);

        let measured = measure_document_view_constrained(&dv, Some(60));

        let formatter = dv.formatter.as_deref().expect("formatter should be set");
        let styles = dv.doc_styles.clone().into_styles();
        let doc = formatter.format(FormatInput {
            value: &dv.value,
            content_type: dv.content_type.as_deref(),
            document_styles: Some(&styles),
        });
        let (visual_lines, _) = super::super::node::flatten_blocks(
            &doc,
            60,
            super::super::node::DocumentFlattenCtx {
                wrap: dv.wrap,
                table_wrap: dv.table_wrap,
                table_width_mode: dv.table_width_mode,
                table_outer_frame: dv.table_outer_frame,
                table_column_separators: dv.table_column_separators,
                table_row_separators: dv.table_row_separators,
                table_cell_padding: dv.table_cell_padding,
                table_border_variant: dv.table_border_variant,
                code_block_width: dv.code_block_width,
                code_block_padding: dv.code_block_padding,
                code_block_header: dv.code_block_header,
                code_block_inset: dv.code_block_inset,
                #[cfg(all(feature = "markdown", feature = "diff-view"))]
                diff_blocks: None,
                doc_styles: &styles,
                #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
                code_strategy: None,
            },
        );

        assert_eq!(
            measured.1,
            visual_lines.len() as u16,
            "measure path should match render flattening for markdown lists"
        );
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_mixed_blocks_measure_matches_rendered_visual_line_count() {
        use crate::widgets::document_view::MarkdownFormatter;

        let dv = DocumentView::new(
            "This is a long introductory paragraph that should wrap when measured inside a narrow frame.\n\n> A quoted paragraph that also wraps and used to be easy to undercount when measurement drifted from reconcile.\n\n- First bullet with enough text to wrap across multiple rows.\n- Second bullet with another long sentence to keep the layout honest.",
        )
        .formatter(MarkdownFormatter::default())
        .content_type("markdown")
        .width(Length::Px(36))
        .height(Length::Auto)
        .wrap(true)
        .border(false)
        .scrollbar(false)
        .h_scrollbar(false);

        let measured = measure_document_view_constrained(&dv, Some(36));

        let formatter = dv.formatter.as_deref().expect("formatter should be set");
        let styles = dv.doc_styles.clone().into_styles();
        let doc = formatter.format(FormatInput {
            value: &dv.value,
            content_type: dv.content_type.as_deref(),
            document_styles: Some(&styles),
        });
        let (visual_lines, _) = flatten_blocks(
            &doc,
            36,
            DocumentFlattenCtx {
                wrap: dv.wrap,
                table_wrap: dv.table_wrap,
                table_width_mode: dv.table_width_mode,
                table_outer_frame: dv.table_outer_frame,
                table_column_separators: dv.table_column_separators,
                table_row_separators: dv.table_row_separators,
                table_cell_padding: dv.table_cell_padding,
                table_border_variant: dv.table_border_variant,
                code_block_width: dv.code_block_width,
                code_block_padding: dv.code_block_padding,
                code_block_header: dv.code_block_header,
                code_block_inset: dv.code_block_inset,
                #[cfg(all(feature = "markdown", feature = "diff-view"))]
                diff_blocks: None,
                doc_styles: &styles,
                #[cfg(any(feature = "syntax-syntect", feature = "syntax-lipan"))]
                code_strategy: None,
            },
        );

        assert_eq!(
            measured.1,
            visual_lines.len() as u16,
            "measure path should match render flattening for mixed markdown blocks"
        );
    }

    #[test]
    fn plain_lines_measure_matches_reconcile_across_widths() {
        // Exercises the Lines-only count fast path in `build_document_visual_metrics`
        // against the authoritative reconcile (which uses the full flatten). A
        // mismatch here means the count path drifted from `flatten_blocks`.
        let text = "a short line\n\
            this is a considerably longer line that will wrap several times at narrow widths\n\
            mixed 你好 width 世界 characters that also need to wrap correctly\n\
            \n\
            tab\tand  multiple   spaces   between   words";
        for width in 8..50u16 {
            let dv = DocumentView::new(text)
                .width(Length::Px(width))
                .height(Length::Auto)
                .wrap(true)
                .border(false)
                .scrollbar(false)
                .h_scrollbar(false);

            let (_, measured_h) = measure_document_view_constrained(&dv, Some(width));

            let root: crate::core::element::Element =
                crate::widgets::VStack::new().child(dv.clone()).into();
            let mut tree = crate::core::node::NodeTree::new();
            crate::layout::LayoutEngine::reconcile_with_focus(
                &mut tree,
                &root,
                crate::style::Rect {
                    x: 0,
                    y: 0,
                    w: width,
                    h: 400,
                },
                None,
            );
            let dv_id = tree.node(tree.root).children[0];
            let node = tree.node(dv_id);
            assert_eq!(
                measured_h, node.rect.h,
                "at width={width}: measured_h={measured_h} != reconciled_h={}",
                node.rect.h
            );
        }
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_code_block_measure_matches_reconcile_across_widths() {
        use crate::widgets::document_view::MarkdownFormatter;

        let md = "Hello\n\n```rust\nfn main() {\n    println!(\"hello\");\n}\n```\n\nWorld";
        for width in 20..60u16 {
            let dv = DocumentView::new(md)
                .formatter(MarkdownFormatter::default())
                .content_type("markdown")
                .width(Length::Px(width))
                .height(Length::Auto)
                .wrap(true)
                .border(false)
                .scrollbar(false)
                .h_scrollbar(false);

            let (_, measured_h) = measure_document_view_constrained(&dv, Some(width));

            let root: crate::core::element::Element =
                crate::widgets::VStack::new().child(dv.clone()).into();
            let mut tree = crate::core::node::NodeTree::new();
            crate::layout::LayoutEngine::reconcile_with_focus(
                &mut tree,
                &root,
                crate::style::Rect {
                    x: 0,
                    y: 0,
                    w: width,
                    h: 200,
                },
                None,
            );
            let dv_id = tree.node(tree.root).children[0];
            let node = tree.node(dv_id);
            assert_eq!(
                measured_h, node.rect.h,
                "at width={width}: measured_h={measured_h} != reconciled_h={}",
                node.rect.h
            );
        }
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn markdown_code_block_measure_includes_left_inset_width_for_hscroll() {
        use crate::widgets::document_view::MarkdownFormatter;

        let dv = DocumentView::new("```rust\n123456789\n```")
            .formatter(MarkdownFormatter::default())
            .content_type("markdown")
            .width(Length::Px(9))
            .height(Length::Auto)
            .wrap(false)
            .scrollbar(false)
            .h_scrollbar(true)
            .border(false);

        let (_, h) = measure_document_view_constrained(&dv, Some(9));

        // One code line (9 chars) plus the default 1-cell code inset forces
        // h-scroll at content width 9, so measured height includes scrollbar row.
        assert_eq!(h, 2);
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn code_block_chrome_measure_matches_reconcile_across_widths() {
        use crate::widgets::document_view::{CodeBlockHeader, CodeBlockPadding, MarkdownFormatter};

        let md = "Lead-in:\n\n```rust\nfn greet(name: &str) -> String {\n    format!(\"Hello, {name}!\")\n}\n```\n\n- Item:\n  ```sh\n  cargo test --workspace\n  ```";

        for (code_w, padding, header) in [
            (
                Length::Flex(1),
                CodeBlockPadding::HalfBlock,
                CodeBlockHeader::IconAndLabel,
            ),
            (Length::Auto, CodeBlockPadding::Full, CodeBlockHeader::Label),
            (
                Length::Px(24),
                CodeBlockPadding::HalfBlock,
                CodeBlockHeader::IconAndLabel,
            ),
            (
                Length::Percent(70),
                CodeBlockPadding::HalfBlock,
                CodeBlockHeader::Label,
            ),
            (
                Length::Auto,
                CodeBlockPadding::HalfBlock,
                CodeBlockHeader::Icon,
            ),
        ] {
            for width in [20_u16, 32, 60, 80] {
                let dv = DocumentView::new(md)
                    .formatter(MarkdownFormatter::default())
                    .content_type("markdown")
                    .code_block_width(code_w)
                    .code_block_padding(padding)
                    .code_block_header(header)
                    .width(Length::Px(width))
                    .height(Length::Auto)
                    .wrap(true)
                    .border(false)
                    .scrollbar(false)
                    .h_scrollbar(false);

                let (_, measured_h) = measure_document_view_constrained(&dv, Some(width));

                let root: crate::core::element::Element =
                    crate::widgets::VStack::new().child(dv.clone()).into();
                let mut tree = crate::core::node::NodeTree::new();
                crate::layout::LayoutEngine::reconcile_with_focus(
                    &mut tree,
                    &root,
                    crate::style::Rect {
                        x: 0,
                        y: 0,
                        w: width,
                        h: 200,
                    },
                    None,
                );
                let dv_id = tree.node(tree.root).children[0];
                let node = tree.node(dv_id);
                assert_eq!(
                    measured_h, node.rect.h,
                    "width={width} code_w={code_w:?} padding={padding:?} header={header:?}"
                );
            }
        }
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn code_block_options_differentiate_measure_key_and_layout_hash() {
        use crate::layout::hash::element_layout_hash;
        use crate::widgets::document_view::{CodeBlockHeader, CodeBlockPadding};

        let base = DocumentView::new("```rust\nlet x = 1;\n```").markdown();
        // Key the base first so the clones below start from a measured view.
        let k_base = super::document_measure_base_key(&base);
        let with_auto = base.clone().code_block_width(Length::Auto);
        let with_pad = base.clone().code_block_padding(CodeBlockPadding::HalfBlock);
        let with_hdr = base
            .clone()
            .code_block_header(CodeBlockHeader::IconAndLabel);

        assert_ne!(k_base, super::document_measure_base_key(&with_auto));
        assert_ne!(k_base, super::document_measure_base_key(&with_pad));
        assert_ne!(k_base, super::document_measure_base_key(&with_hdr));

        let h_base = element_layout_hash(&base.into());
        assert_ne!(h_base, element_layout_hash(&with_auto.into()));
        assert_ne!(h_base, element_layout_hash(&with_pad.into()));
        assert_ne!(h_base, element_layout_hash(&with_hdr.into()));
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn unconstrained_measure_of_formatted_markdown_uses_formatter_spacing() {
        use crate::widgets::document_view::{MarkdownSpacing, SourceSpacing};

        let spacing = MarkdownSpacing {
            heading_after: SourceSpacing::Never,
            ..MarkdownSpacing::BALANCED
        };
        let md = "# Heading One\n\nBody one.\n\n## Heading Two\n\nBody two.";

        // Raw text has 7 lines; `heading_after: Never` removes 2 blank lines -> 5 visual lines.
        let dv = DocumentView::new(md)
            .markdown_spacing(spacing)
            .wrap(false)
            .border(false)
            .scrollbar(false)
            .h_scrollbar(false)
            .focusable(false)
            .height(Length::Auto);

        let (_, unconstrained_h) = measure_document_view_constrained(&dv, None);
        let (_, constrained_h) = measure_document_view_constrained(&dv, Some(60));
        assert_eq!(constrained_h, 5);
        assert_eq!(
            unconstrained_h, constrained_h,
            "unconstrained measure must honor formatter spacing rather than raw source line count"
        );

        // A non-wrapping Auto-height VStack calls unconstrained measurement in `From<VStack>`:
        // it must not stamp the raw 7-line height as min_height.
        let inner: crate::core::element::Element = crate::widgets::VStack::new()
            .height(Length::Auto)
            .child(dv)
            .into();
        let root: crate::core::element::Element = crate::widgets::VStack::new().child(inner).into();
        let mut tree = crate::core::node::NodeTree::new();
        crate::layout::LayoutEngine::reconcile_with_focus(
            &mut tree,
            &root,
            crate::style::Rect {
                x: 0,
                y: 0,
                w: 60,
                h: 20,
            },
            None,
        );
        let inner_id = tree.node(tree.root).children[0];
        assert_eq!(tree.node(inner_id).rect.h, 5);
    }

    #[cfg(feature = "markdown")]
    #[test]
    fn line_number_mode_differentiates_global_measure_cache_and_layout_hash() {
        use crate::core::element::Element;
        use crate::layout::hash::element_layout_hash;
        use crate::layout::measure::min_size_constrained;
        use crate::widgets::document_view::{
            DocumentLineNumberMode, MarkdownSpacing, SourceSpacing,
        };

        let spacing = MarkdownSpacing {
            heading_after: SourceSpacing::Never,
            ..MarkdownSpacing::BALANCED
        };
        // 11 raw source lines (2-digit gutter in Source mode) format down to
        // 8 visual lines (1-digit gutter in Visual mode) with `heading_after: Never`.
        let md = "# H1\n\nP1\n\n# H2\n\nP2\n\n# H3\n\nP3";
        let base = DocumentView::new(md)
            .markdown_spacing(spacing)
            .line_numbers(true)
            .min_line_number_width(1)
            .border(false)
            .scrollbar(false)
            .h_scrollbar(false)
            .focusable(false)
            .height(Length::Auto);

        let source_el: Element = base
            .clone()
            .line_number_mode(DocumentLineNumberMode::Source)
            .into();
        let visual_el: Element = base.line_number_mode(DocumentLineNumberMode::Visual).into();

        assert_ne!(
            element_layout_hash(&source_el),
            element_layout_hash(&visual_el),
            "line_number_mode must participate in DocumentView::layout_hash"
        );

        let (source_w, source_h) = min_size_constrained(&source_el, None, None);
        let (visual_w, visual_h) = min_size_constrained(&visual_el, None, None);
        assert_eq!(source_h, 8);
        assert_eq!(visual_h, 8);
        assert_eq!(
            source_w,
            visual_w + 1,
            "Source mode (11 lines, 2 digits) must not alias Visual mode (8 lines, 1 digit) in GLOBAL_MEASURE_CACHE"
        );
    }
}
