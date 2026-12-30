use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::core::element::{Element, ElementKind, Key};
use crate::core::node::{NodeId, NodeKind, NodeTree};
use crate::layout::hash::{element_layout_hash, layout_hasher};
use crate::layout::stack::ScrollRect;
use crate::layout::stack::{
    ScrollContentLayout, ScrollVirtualLayoutParams, VIRTUAL_THRESHOLD, layout_scroll_content,
    layout_scroll_content_virtual, make_scroll_content_layout, scroll_rect_gaps_after,
    sync_virtual_cache_entry_widths,
};
use crate::widgets::scroll_view::node::SingleDocSelection;
use crate::widgets::{
    CachedChildWidth, HeightCacheItem, ScrollTarget, ScrollViewLayoutCache, VirtualHeightCache,
};

use super::recompute_from_height_cache;
pub(crate) static SCROLL_LAYOUT_CACHE_CALLS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_SPLIT_WRAP_CALLS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_EXACT_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_SPLIT_WRAP_EXACT_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_EXACT_MISSES: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_UNHASHABLE: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_HEIGHT_HITS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_VIRTUAL_RUNS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_FULL_LAYOUTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_SPLIT_WRAP_FULL_LAYOUTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_SYNC_DRIFTS: AtomicU64 = AtomicU64::new(0);
pub(crate) static SCROLL_LAYOUT_CACHE_INVALIDATIONS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn maybe_log_scroll_layout_cache_stats() {
    use std::sync::OnceLock;

    static ENABLED: OnceLock<bool> = OnceLock::new();
    let enabled = *ENABLED.get_or_init(|| std::env::var_os("TUI_LIPAN_CACHE_STATS").is_some());
    if !enabled {
        return;
    }

    let calls = SCROLL_LAYOUT_CACHE_CALLS.load(Ordering::Relaxed);
    if calls == 0 || !calls.is_multiple_of(500) {
        return;
    }

    let split_calls = SCROLL_LAYOUT_CACHE_SPLIT_WRAP_CALLS.load(Ordering::Relaxed);
    let exact_hits = SCROLL_LAYOUT_CACHE_EXACT_HITS.load(Ordering::Relaxed);
    let split_exact_hits = SCROLL_LAYOUT_CACHE_SPLIT_WRAP_EXACT_HITS.load(Ordering::Relaxed);
    let exact_misses = SCROLL_LAYOUT_CACHE_EXACT_MISSES.load(Ordering::Relaxed);
    let unhashable = SCROLL_LAYOUT_CACHE_UNHASHABLE.load(Ordering::Relaxed);
    let height_hits = SCROLL_LAYOUT_CACHE_HEIGHT_HITS.load(Ordering::Relaxed);
    let virtual_runs = SCROLL_LAYOUT_CACHE_VIRTUAL_RUNS.load(Ordering::Relaxed);
    let full_layouts = SCROLL_LAYOUT_CACHE_FULL_LAYOUTS.load(Ordering::Relaxed);
    let split_full_layouts = SCROLL_LAYOUT_CACHE_SPLIT_WRAP_FULL_LAYOUTS.load(Ordering::Relaxed);
    let sync_drifts = SCROLL_LAYOUT_CACHE_SYNC_DRIFTS.load(Ordering::Relaxed);
    let invalidations = SCROLL_LAYOUT_CACHE_INVALIDATIONS.load(Ordering::Relaxed);
    let exact_attempts = exact_hits + exact_misses;
    let exact_hit_rate = if exact_attempts > 0 {
        (exact_hits as f64 / exact_attempts as f64) * 100.0
    } else {
        0.0
    };

    eprintln!(
        "[tui-lipan scroll_layout_cache] calls={calls} split_calls={split_calls} exact_hits={exact_hits} split_exact_hits={split_exact_hits} exact_misses={exact_misses} unhashable={unhashable} height_hits={height_hits} virtual_runs={virtual_runs} full_layouts={full_layouts} split_full_layouts={split_full_layouts} sync_drifts={sync_drifts} invalidations={invalidations} exact_hit_rate={exact_hit_rate:.1}%"
    );
}
/// Walk a node's subtree depth-first and collect ALL `DocumentView` selections
/// (preserving order so they can be matched back on restore).
pub(crate) fn collect_doc_selections_in_subtree(
    tree: &mut NodeTree,
    node_id: NodeId,
    out: &mut Vec<SingleDocSelection>,
) {
    if !tree.is_valid(node_id) {
        return;
    }
    if matches!(tree.node(node_id).kind, NodeKind::DocumentView(_)) {
        let NodeKind::DocumentView(doc) = &mut tree.node_mut(node_id).kind else {
            return;
        };
        let format_cache = std::mem::take(&mut doc.format_cache);
        let visual_cache = std::mem::take(&mut doc.visual_cache);
        let flat_text = visual_cache.flat_text.clone();
        out.push(SingleDocSelection {
            copy_excluded_source_lines: doc.copy_excluded_source_lines.clone(),
            selection_cursor: doc.selection_cursor,
            selection_anchor: doc.selection_anchor,
            table_rect_selection: doc.table_rect_selection.take(),
            format_cache,
            visual_cache,
            flat_text,
            shared_selection_id: doc.shared_selection_id.clone(),
        });
        return; // DocumentViews don't nest
    }
    let children = tree.node(node_id).children.clone();
    for child_id in &children {
        collect_doc_selections_in_subtree(tree, *child_id, out);
    }
}

pub(crate) fn scroll_offset_for_key(
    children: &[Element],
    rects: &[ScrollRect],
    target: &Key,
) -> Option<usize> {
    children
        .iter()
        .zip(rects.iter())
        .find_map(|(child, rect)| element_subtree_contains_key(child, target).then_some(rect.y))
}

pub(crate) struct ScrollTargetLayout {
    pub max_offset: usize,
    pub current_offset: usize,
    pub viewport_height: usize,
    pub content_height: usize,
    pub show_indicators: bool,
    pub reveal_target: bool,
    pub reveal_margin: usize,
}

pub(crate) fn scroll_offset_for_target(
    children: &[Element],
    rects: &[ScrollRect],
    target: &ScrollTarget,
    layout: ScrollTargetLayout,
) -> Option<usize> {
    let max_offset = layout.max_offset;
    match target {
        ScrollTarget::Top => Some(0),
        ScrollTarget::Bottom => Some(max_offset),
        ScrollTarget::Key(key) if layout.reveal_target => {
            children.iter().zip(rects).find_map(|(child, rect)| {
                element_subtree_contains_key(child, key).then(|| reveal_offset(*rect, &layout))
            })
        }
        ScrollTarget::Key(key) => scroll_offset_for_key(children, rects, key),
        ScrollTarget::KeyOffset { key, offset } => scroll_offset_for_key(children, rects, key)
            .map(|base| base.saturating_add(*offset).min(max_offset)),
    }
}

pub(super) fn reveal_offset(rect: ScrollRect, layout: &ScrollTargetLayout) -> usize {
    let current = layout.current_offset.min(layout.max_offset);
    if layout.viewport_height == 0 {
        return current;
    }
    let start = rect.y;
    let end = start.saturating_add(usize::from(rect.h));
    // The margin is best effort: shrink it until the child and its context fit an actual window,
    // whose indicator rows can leave less room than the viewport height suggests.
    let margin = layout
        .reveal_margin
        .min(crate::widgets::scroll::cursor_margin(
            layout.viewport_height,
        ));
    (0..=margin)
        .rev()
        .find_map(|margin| {
            let end = end
                .saturating_add(margin)
                .min(layout.content_height.max(end));
            fitting_offset(start.saturating_sub(margin), end, current, layout)
        })
        .unwrap_or_else(|| start.min(layout.max_offset))
}

/// The offset nearest `current` whose window shows all of `start..end`, if any does.
fn fitting_offset(
    start: usize,
    end: usize,
    current: usize,
    layout: &ScrollTargetLayout,
) -> Option<usize> {
    // A window reserves zero, one, or two indicator rows. Its first offset
    // that can contain the child's bottom is end - (height - reserved).
    // Check each candidate's actual window, since its indicators may differ.
    (0..=2)
        .map(|reserved| {
            end.saturating_sub(layout.viewport_height.saturating_sub(reserved))
                .min(layout.max_offset)
        })
        .chain([current, start.min(layout.max_offset)])
        .filter(|&offset| child_fits_window(start, end, offset, layout))
        .min_by_key(|&offset| offset.abs_diff(current))
}

fn child_fits_window(start: usize, end: usize, offset: usize, layout: &ScrollTargetLayout) -> bool {
    let window = crate::widgets::scroll_view::utils::calc_scroll_view_window(
        offset,
        layout.content_height,
        layout.viewport_height,
        layout.show_indicators,
    );
    window.visible_rows > 0
        && start >= window.offset
        && end <= window.offset.saturating_add(window.visible_rows)
}

pub(super) fn element_subtree_contains_key(element: &Element, target: &Key) -> bool {
    if element.key.as_ref() == Some(target) {
        return true;
    }

    element
        .kind
        .children()
        .iter()
        .any(|child| element_subtree_contains_key(child, target))
}

pub(crate) struct ScrollLayoutCachedParams {
    pub virtualize: bool,
    pub viewport_w: u16,
    pub viewport_h: u16,
    pub scroll_offset: usize,
    pub estimated_child_height: u16,
    pub horizontal_overflow: bool,
}

pub(crate) fn layout_scroll_content_cached(
    props: &crate::widgets::internal::StackProps,
    children: &[crate::core::element::Element],
    cache: &mut ScrollViewLayoutCache,
    virtual_cache: &mut VirtualHeightCache,
    params: ScrollLayoutCachedParams,
) -> ScrollContentLayout {
    let ScrollLayoutCachedParams {
        virtualize,
        viewport_w,
        viewport_h,
        scroll_offset,
        estimated_child_height,
        horizontal_overflow,
    } = params;
    SCROLL_LAYOUT_CACHE_CALLS.fetch_add(1, Ordering::Relaxed);
    if !virtualize {
        return layout_scroll_content(props, children, viewport_w, viewport_h, horizontal_overflow);
    }

    let viewport_h_affects_layout = children
        .iter()
        .any(scroll_child_height_depends_on_scroll_viewport_h);
    #[cfg(feature = "diff-view")]
    let has_split_wrap_sync = children
        .iter()
        .any(crate::widgets::element_subtree_has_split_wrap_sync);
    #[cfg(not(feature = "diff-view"))]
    let has_split_wrap_sync = false;
    if has_split_wrap_sync {
        SCROLL_LAYOUT_CACHE_SPLIT_WRAP_CALLS.fetch_add(1, Ordering::Relaxed);
    }
    let hashes = scroll_content_hashes(
        props,
        children,
        viewport_w,
        viewport_h,
        viewport_h_affects_layout,
        has_split_wrap_sync,
    );
    // A hit with a warm virtual cache needs no width-sensitivity scan.
    let width_sensitive_children = || children.iter().any(scroll_child_height_depends_on_width);
    if hashes.is_none() {
        SCROLL_LAYOUT_CACHE_UNHASHABLE.fetch_add(1, Ordering::Relaxed);
    }
    cache.active_content_hash = hashes.as_ref().map(|hashes| hashes.content_hash_no_width);

    // Tier 1: exact cache hit (same viewport width + same content). This is
    // safe for split-wrap rows because the stored rects came from a full layout
    // at the same width; width-changing shortcuts below stay disabled for them.
    if let Some(hash) = hashes.as_ref().map(|hashes| hashes.layout_hash)
        && let Some((rects, content_height)) = cache.get(viewport_w, hash, children.len())
    {
        SCROLL_LAYOUT_CACHE_EXACT_HITS.fetch_add(1, Ordering::Relaxed);
        if has_split_wrap_sync {
            SCROLL_LAYOUT_CACHE_SPLIT_WRAP_EXACT_HITS.fetch_add(1, Ordering::Relaxed);
        }
        maybe_log_scroll_layout_cache_stats();
        // Keep viewport_w in sync so the anchor-correction logic on the
        // next frame sees the correct "old" width even when a probe pass
        // already populated the layout cache at this width.
        let layout = make_scroll_content_layout(rects, content_height);
        if should_seed_virtual_cache_from_exact(children.len(), virtual_cache) {
            populate_virtual_cache_from_layout(
                children,
                &layout,
                viewport_w,
                horizontal_overflow,
                width_sensitive_children(),
                virtual_cache,
            );
        } else {
            sync_virtual_cache_entry_widths(
                virtual_cache,
                viewport_w,
                props.align,
                horizontal_overflow,
            );
        }
        return layout;
    }
    if hashes.is_some() {
        SCROLL_LAYOUT_CACHE_EXACT_MISSES.fetch_add(1, Ordering::Relaxed);
    }

    // Tier 2: height cache hit (same content, different viewport width).
    // Avoids the expensive min_size_constrained calls when only width changes.
    let content_hash = hashes.as_ref().map(|hashes| hashes.content_hash_no_width);
    if !has_split_wrap_sync
        && let Some(ch) = content_hash
        && let Some(result) =
            recompute_from_height_cache(props, viewport_w, cache, ch, horizontal_overflow)
    {
        SCROLL_LAYOUT_CACHE_HEIGHT_HITS.fetch_add(1, Ordering::Relaxed);
        if let Some(hash) = hashes.as_ref().map(|hashes| hashes.layout_hash) {
            cache.insert(
                viewport_w,
                hash,
                result.rects.clone(),
                result.content_height,
            );
        }
        if should_seed_virtual_cache_from_exact(children.len(), virtual_cache) {
            populate_virtual_cache_from_layout(
                children,
                &result,
                viewport_w,
                horizontal_overflow,
                width_sensitive_children(),
                virtual_cache,
            );
        } else {
            sync_virtual_cache_entry_widths(
                virtual_cache,
                viewport_w,
                props.align,
                horizontal_overflow,
            );
        }
        maybe_log_scroll_layout_cache_stats();
        return result;
    }

    let width_sensitive_children = width_sensitive_children();

    // Width-sensitive resize detection: if the virtual cache was built at a
    // different width and the content is width-sensitive, reset the cache so
    // we fall through to a full layout pass that measures every child.
    if children.len() > VIRTUAL_THRESHOLD
        && virtual_cache.measured_count > 0
        && virtual_cache.viewport_w != viewport_w
        && !virtual_cache.entries.is_empty()
        && virtual_cache.width_sensitive
    {
        virtual_cache.reset();
    }

    // Virtual scrolling substitutes averages for unmeasured rows; split-wrapped
    // DiffView panes are height-unstable until both measure passes have run at
    // the final widths, so always use the full stack measure path instead.
    if children.len() > VIRTUAL_THRESHOLD
        && virtual_cache.measured_count > 0
        && !has_split_wrap_sync
    {
        SCROLL_LAYOUT_CACHE_VIRTUAL_RUNS.fetch_add(1, Ordering::Relaxed);
        let layout = layout_scroll_content_virtual(
            props,
            children,
            virtual_cache,
            ScrollVirtualLayoutParams {
                viewport_width: viewport_w,
                viewport_height: viewport_h,
                scroll_offset,
                estimated_child_height,
                horizontal_overflow,
            },
        );

        if virtual_cache.entries.len() == children.len()
            && virtual_cache
                .entries
                .iter()
                .all(|entry| entry.as_ref().is_some_and(|entry| !entry.stale))
        {
            if let Some(hash) = hashes.as_ref().map(|hashes| hashes.layout_hash) {
                cache.insert(
                    viewport_w,
                    hash,
                    layout.rects.clone(),
                    layout.content_height,
                );
            }
            if let Some(ch) = content_hash {
                let items =
                    build_height_cache_items(children, &layout, viewport_w, horizontal_overflow);
                cache.store_heights(ch, width_sensitive_children, items);
            }
        }

        maybe_log_scroll_layout_cache_stats();
        return layout;
    }

    // Full layout pass.
    SCROLL_LAYOUT_CACHE_FULL_LAYOUTS.fetch_add(1, Ordering::Relaxed);
    if has_split_wrap_sync {
        SCROLL_LAYOUT_CACHE_SPLIT_WRAP_FULL_LAYOUTS.fetch_add(1, Ordering::Relaxed);
    }
    let layout =
        layout_scroll_content(props, children, viewport_w, viewport_h, horizontal_overflow);
    if let Some(hash) = hashes.as_ref().map(|hashes| hashes.layout_hash) {
        cache.insert(
            viewport_w,
            hash,
            layout.rects.clone(),
            layout.content_height,
        );
    }

    // Populate height cache for future width-only changes.
    if let Some(ch) = content_hash {
        let items = build_height_cache_items(children, &layout, viewport_w, horizontal_overflow);
        cache.store_heights(ch, width_sensitive_children, items);
    }

    // Seed the virtual cache from the full layout so subsequent frames
    // can use the virtual (partial measurement) path.
    if children.len() > VIRTUAL_THRESHOLD {
        populate_virtual_cache_from_layout(
            children,
            &layout,
            viewport_w,
            horizontal_overflow,
            width_sensitive_children,
            virtual_cache,
        );
    }

    maybe_log_scroll_layout_cache_stats();
    layout
}

fn should_seed_virtual_cache_from_exact(
    children_len: usize,
    virtual_cache: &VirtualHeightCache,
) -> bool {
    children_len > VIRTUAL_THRESHOLD
        && (virtual_cache.entries.len() != children_len
            || virtual_cache
                .entries
                .iter()
                .any(|entry| entry.as_ref().is_none_or(|entry| entry.stale)))
}

pub(crate) struct ScrollContentHashes {
    pub(crate) layout_hash: u64,
    pub(crate) content_hash_no_width: u64,
}

pub(crate) fn scroll_content_hashes(
    props: &crate::widgets::internal::StackProps,
    children: &[crate::core::element::Element],
    viewport_w: u16,
    viewport_h: u16,
    viewport_h_affects_layout: bool,
    has_split_wrap_sync: bool,
) -> Option<ScrollContentHashes> {
    let mut layout_hash = layout_hasher();
    let mut content_hash_no_width = layout_hasher();

    viewport_w.hash(&mut layout_hash);
    if viewport_h_affects_layout {
        viewport_h.hash(&mut layout_hash);
        viewport_h.hash(&mut content_hash_no_width);
    }
    props.gap.hash(&mut layout_hash);
    props.gap.hash(&mut content_hash_no_width);
    props.align.hash(&mut layout_hash);
    props.align.hash(&mut content_hash_no_width);
    has_split_wrap_sync.hash(&mut layout_hash);
    has_split_wrap_sync.hash(&mut content_hash_no_width);

    for child in children {
        let child_hash = element_layout_hash(child)?;
        child_hash.hash(&mut layout_hash);
        child_hash.hash(&mut content_hash_no_width);
    }

    Some(ScrollContentHashes {
        layout_hash: layout_hash.finish(),
        content_hash_no_width: content_hash_no_width.finish(),
    })
}

/// Build height cache items from a freshly computed layout.
pub(crate) fn build_height_cache_items(
    children: &[crate::core::element::Element],
    layout: &ScrollContentLayout,
    viewport_w: u16,
    horizontal_overflow: bool,
) -> Vec<HeightCacheItem> {
    let gaps = scroll_rect_gaps_after(children, &layout.rects);
    let mut items = Vec::with_capacity(children.len());

    for (index, (child, rect)) in children.iter().zip(layout.rects.iter()).enumerate() {
        if matches!(child.kind, ElementKind::Portal(_)) {
            items.push(HeightCacheItem {
                width_spec: CachedChildWidth::default(),
                h: 0,
                gap_after: false,
                is_portal: true,
            });
            continue;
        }

        let gap_after = gaps.get(index).copied().unwrap_or(false);

        items.push(HeightCacheItem {
            width_spec: CachedChildWidth::from_element(
                child,
                rect.w,
                viewport_w,
                horizontal_overflow,
            ),
            h: rect.h,
            gap_after,
            is_portal: false,
        });
    }

    items
}

/// Seed the virtual cache from a full layout pass so that subsequent frames
/// can use the cheaper virtual (partial measurement) path.
pub(crate) fn populate_virtual_cache_from_layout(
    children: &[Element],
    layout: &ScrollContentLayout,
    viewport_w: u16,
    horizontal_overflow: bool,
    width_sensitive: bool,
    virtual_cache: &mut VirtualHeightCache,
) {
    use crate::layout::hash::element_layout_hash;
    use crate::widgets::VirtualChildEntry;

    virtual_cache.reset();
    virtual_cache.viewport_w = viewport_w;
    virtual_cache.width_sensitive = width_sensitive;

    let gaps = scroll_rect_gaps_after(children, &layout.rects);
    let mut entries = Vec::with_capacity(children.len());

    for (index, (child, rect)) in children.iter().zip(layout.rects.iter()).enumerate() {
        if matches!(child.kind, ElementKind::Portal(_)) {
            entries.push(Some(VirtualChildEntry {
                layout_hash: 0,
                key: child.key.clone(),
                h: 0,
                w: 0,
                x: 0,
                width_spec: CachedChildWidth::default(),
                gap_after: false,
                is_portal: true,
                stale: false,
            }));
            continue;
        }

        let gap_after = gaps.get(index).copied().unwrap_or(false);

        entries.push(Some(VirtualChildEntry {
            layout_hash: element_layout_hash(child).unwrap_or(0),
            key: child.key.clone(),
            h: rect.h,
            w: rect.w,
            x: rect.x,
            width_spec: CachedChildWidth::from_element(
                child,
                rect.w,
                viewport_w,
                horizontal_overflow,
            ),
            gap_after,
            is_portal: false,
            stale: false,
        }));
        virtual_cache.record_measurement(rect.h);
    }

    virtual_cache.entries = entries;
}

pub(crate) fn scroll_child_height_depends_on_width(el: &Element) -> bool {
    use crate::style::Length;
    use crate::widgets::text::Overflow;

    // Handle types whose `dimensions()` returns `None` (Frame, Group,
    // MouseRegion, Popover) first - they need recursive delegation rather
    // than the generic Px/Percent short-circuit below.
    match &el.kind {
        ElementKind::Frame(frame) => {
            if matches!(frame.props.height, Length::Px(_)) {
                return false;
            }
            let child_sensitive = frame
                .child
                .as_deref()
                .is_some_and(scroll_child_height_depends_on_width);
            let header_sensitive = frame
                .header
                .as_deref()
                .is_some_and(scroll_child_height_depends_on_width);
            return child_sensitive || header_sensitive;
        }
        ElementKind::Group(group) => {
            return scroll_child_height_depends_on_width(group.child.as_ref());
        }
        ElementKind::EffectScope(scope) => {
            return scope
                .child
                .as_deref()
                .is_some_and(scroll_child_height_depends_on_width);
        }
        ElementKind::MouseRegion(region) => {
            return region
                .child
                .as_deref()
                .is_some_and(scroll_child_height_depends_on_width);
        }
        ElementKind::Popover(_) => return true,
        ElementKind::Portal(_) => return false,
        ElementKind::Grid(g) => {
            return g.auto_fit.is_some()
                || g.items
                    .iter()
                    .any(|i| scroll_child_height_depends_on_width(&i.element));
        }
        _ => {}
    }

    // For standard widgets, a fixed-pixel or percent height cannot change
    // when only the viewport width changes.
    if let Some((_, height)) = el.kind.dimensions()
        && matches!(height, Length::Px(_) | Length::Percent(_))
    {
        return false;
    }

    match &el.kind {
        ElementKind::CustomWidget(_) => true,
        #[cfg(feature = "big-text")]
        ElementKind::BigText(t) => t.plain_fallback,
        ElementKind::Text(text) => {
            matches!(text.presentation.overflow, Overflow::Wrap | Overflow::Auto)
        }
        ElementKind::DocumentView(doc) => {
            matches!(doc.resolved_height(), Length::Auto) && (doc.wrap || doc.h_scrollbar)
        }
        ElementKind::TextArea(area) => {
            matches!(area.height, Length::Auto) && (area.wrap || area.h_scrollbar)
        }
        // An auto-height picture that scales follows its width: narrower means fewer rows.
        #[cfg(feature = "image")]
        ElementKind::Image(image) => {
            matches!(image.height, Length::Auto)
                && !matches!(image.fit, crate::widgets::ImageFit::Crop)
        }
        ElementKind::ScrollView(_)
        | ElementKind::VStack(_)
        | ElementKind::HStack(_)
        | ElementKind::Grid(_)
        | ElementKind::Flow(_)
        | ElementKind::ZStack(_)
        | ElementKind::Center(_)
        | ElementKind::CenterPin(_)
        | ElementKind::Splitter(_) => true,
        _ => el
            .kind
            .children()
            .iter()
            .any(|child| scroll_child_height_depends_on_width(child)),
    }
}

/// Returns true if this scroll child's laid-out height can depend on the scroll
/// content viewport **height** (see [`layout_scroll_content`]: percent main-axis
/// height and percent `min_h` both use `viewport_height`).
///
/// When no child satisfies this, scroll layout cache keys can ignore
/// `viewport_h`, so vertical resize reuses Tier-1 / Tier-2 caches instead of
/// forcing a full `min_size_constrained` pass every frame.
pub(crate) fn scroll_child_height_depends_on_scroll_viewport_h(el: &Element) -> bool {
    use crate::layout::axis::{Axis, requested_main_axis};
    use crate::style::Length;

    // These wrappers pass through the child's requested height and merge
    // minimums. Check each local minimum once instead of resolving the whole
    // chain again at every level.
    let child = match &el.kind {
        ElementKind::Group(group) => Some(group.child.as_ref()),
        ElementKind::EffectScope(scope) => scope.child.as_deref(),
        ElementKind::MouseRegion(region) => region.child.as_deref(),
        _ => None,
    };
    if let Some(child) = child {
        return matches!(el.layout.min_h, Length::Percent(_))
            || scroll_child_height_depends_on_scroll_viewport_h(child);
    }

    if el.layout_constraints().min_h.has_percent() {
        return true;
    }
    if matches!(
        requested_main_axis(el, Axis::Vertical, None),
        Length::Percent(_)
    ) {
        return true;
    }

    match &el.kind {
        ElementKind::Frame(frame) => {
            if matches!(frame.props.height, Length::Px(_)) {
                return false;
            }
            frame
                .child
                .as_deref()
                .is_some_and(scroll_child_height_depends_on_scroll_viewport_h)
                || frame
                    .header
                    .as_deref()
                    .is_some_and(scroll_child_height_depends_on_scroll_viewport_h)
        }
        ElementKind::Popover(_) => true,
        _ => false,
    }
}

#[cfg(test)]
mod reveal_tests {
    use super::{ScrollTargetLayout, reveal_offset};
    use crate::layout::stack::ScrollRect;
    use crate::widgets::scroll_view::utils::calc_scroll_view_window;

    #[test]
    fn reveal_matches_nearest_visible_offset_for_small_windows() {
        for show_indicators in [false, true] {
            for content_height in 1..=12 {
                for viewport_height in 1..=8 {
                    let max_offset = calc_scroll_view_window(
                        0,
                        content_height,
                        viewport_height,
                        show_indicators,
                    )
                    .max_offset;
                    for current_offset in 0..=max_offset {
                        for start in 0..content_height {
                            for height in 1..=content_height - start {
                                let expected = (0..=max_offset)
                                    .filter(|&offset| {
                                        let window = calc_scroll_view_window(
                                            offset,
                                            content_height,
                                            viewport_height,
                                            show_indicators,
                                        );
                                        start >= window.offset
                                            && start + height <= window.offset + window.visible_rows
                                    })
                                    .min_by_key(|&offset| offset.abs_diff(current_offset))
                                    .unwrap_or(start.min(max_offset));
                                let layout = ScrollTargetLayout {
                                    max_offset,
                                    current_offset,
                                    viewport_height,
                                    content_height,
                                    show_indicators,
                                    reveal_target: true,
                                    reveal_margin: 0,
                                };
                                let rect = ScrollRect {
                                    x: 0,
                                    y: start,
                                    w: 1,
                                    h: height as u16,
                                };
                                assert_eq!(
                                    reveal_offset(rect, &layout),
                                    expected,
                                    "total={content_height} viewport={viewport_height} current={current_offset} start={start} height={height} indicators={show_indicators}"
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}
