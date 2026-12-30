use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rustc_hash::FxHasher;

use crate::core::node::{NodeKind, ScrollbarZone};
use crate::style::ScrollbarVariant;
use crate::utils::prepared_text::{
    PreparedText, SegmentKind, layout_lines, layout_lines_with_caret, prepare_text,
};
use crate::utils::text::{
    VirtualTextInsertion, display_units, str_visual_width_with_tabs, visual_col_with_virtual,
};
#[cfg(feature = "diff-view")]
use crate::widgets::diff_view::{
    compute_split_wrap_padding, compute_split_wrap_padding_from_heights, peer_pass1_source_heights,
    peer_simulated_content_width, record_pass1_source_heights, split_wrap_layout_pass,
    split_wrap_pane_widths, split_wrap_scrollbar_cols_pair,
};
use crate::widgets::text_area::TextArea;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextAreaVisualKey {
    pub value_hash: u64,
    pub peer_hash: u64,
    pub inner_w: u16,
    pub wrap: bool,
    pub line_numbers: bool,
    pub min_line_number_width: u8,
    /// Whether a standalone vertical scrollbar column is reserved.
    pub reserve_scrollbar_col: bool,
    /// Extra empty cells reserved before a standalone vertical scrollbar.
    pub reserve_scrollbar_gap: u16,
    pub read_only: bool,
    pub caret: Option<usize>,
    /// Tab stop used by tab-aware visual width and wrapping.
    pub tab_stop: u8,
    /// Placeholder width for inline image sentinels (0 when not in Inline mode or no images).
    pub sentinel_ph_width: usize,
    /// Number of inline images (0 when not applicable).
    pub sentinel_count: usize,
    /// Hash of custom sentinel widths (0 when no custom sentinels).
    pub custom_sentinel_hash: u64,
    /// Hash of virtual text content/anchors/styles.
    pub virtual_text_hash: u64,
    /// Custom gutter column width (0 = not set, use line_numbers-derived width).
    pub gutter_col_width: u16,
    /// Fixed empty cells between gutter and text content.
    pub gutter_gap: u16,
    #[cfg(feature = "diff-view")]
    pub split_wrap_pane_widths: Option<(u16, u16)>,
    #[cfg(feature = "diff-view")]
    pub split_wrap_scrollbar_cols: Option<(u16, u16)>,
    #[cfg(feature = "diff-view")]
    pub split_wrap_layout_pass: u8,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TextAreaGeometry {
    pub inner_w: u16,
    pub inner_h: u16,
    pub gutter_width: usize,
    pub content_width: usize,
    pub total_logical_lines: usize,
    pub total_visual_lines: usize,
    pub cursor_visual_line: usize,
    pub max_line_width: usize,
    pub viewport_height: u16,
    pub h_scrollbar_visible: bool,
    pub v_scrollbar_visible: bool,
    pub scrollbar_zones: Vec<ScrollbarZone>,
}

impl TextAreaGeometry {
    /// Content viewport height after accounting for a standalone horizontal scrollbar row.
    pub fn content_viewport_h(&self, h_scrollbar_over_border: bool) -> u16 {
        if self.viewport_height > 0 {
            self.viewport_height
        } else if self.h_scrollbar_visible && !h_scrollbar_over_border {
            self.inner_h.saturating_sub(1)
        } else {
            self.inner_h
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct TextAreaVisualCacheEntry {
    pub key: TextAreaVisualKey,
    pub geometry: TextAreaGeometry,
    pub lines: Arc<[TextAreaVisualLine]>,
    // Only plain layouts can reuse source lines independently across edits.
    plain_source: Option<Arc<str>>,
    /// Byte that reserved a caret cell, retained through cursor-only moves.
    adjusted_at: Option<usize>,
    #[cfg(feature = "diff-view")]
    pub own_source_heights: Option<Arc<Vec<u16>>>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct TextAreaVisualCache {
    folds: super::folds::Folds,
    secondary: Vec<usize>,
    entries: Vec<TextAreaVisualCacheEntry>,
    prepared_entries: Vec<TextAreaPreparedCacheEntry>,
    #[cfg(test)]
    unwrapped_width_measurements: usize,
    #[cfg(test)]
    wrapped_line_measurements: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct TextAreaPreparedKey {
    value_hash: u64,
    sentinel_ph_width: usize,
    sentinel_count: usize,
    custom_sentinel_hash: u64,
    tab_stop: u8,
}

#[derive(Clone, Debug)]
struct TextAreaPreparedCacheEntry {
    key: TextAreaPreparedKey,
    prepared: Arc<PreparedText>,
    max_line_width: usize,
}

impl TextAreaVisualCache {
    pub(crate) fn has_folds(&self) -> bool {
        !self.folds.is_empty()
    }

    fn entry(&self, key: &TextAreaVisualKey) -> Option<&TextAreaVisualCacheEntry> {
        self.entries.iter().find(|entry| entry.key == *key)
    }

    /// The entry that drawing and mouse input use for `key`.
    ///
    /// A split diff pane is laid out in passes, and only the last one has the blank rows that
    /// keep it level with its peer. `key` cannot name that pass once layout is over.
    fn laid_out(&self, key: &TextAreaVisualKey) -> Option<&TextAreaVisualCacheEntry> {
        self.entries
            .last()
            .filter(|entry| entry.key.matches_without_split_wrap(key))
            .or_else(|| self.entry(key))
    }

    pub(crate) fn get_lines(&self, key: &TextAreaVisualKey) -> Option<&[TextAreaVisualLine]> {
        self.laid_out(key).map(|entry| entry.lines.as_ref())
    }

    pub(crate) fn get_lines_cloned(
        &self,
        key: &TextAreaVisualKey,
    ) -> Option<Arc<[TextAreaVisualLine]>> {
        self.laid_out(key).map(|entry| entry.lines.clone())
    }

    fn get_caret_adjusted_entry(
        &self,
        key: &TextAreaVisualKey,
    ) -> Option<&TextAreaVisualCacheEntry> {
        // Keep an edit-time wrap decision stable when only the cursor key changes.
        self.entries
            .iter()
            .rev()
            .find(|entry| entry.adjusted_at.is_some() && entry.key.matches_without_caret(key))
    }

    pub(crate) fn insert_with_lines(
        &mut self,
        key: TextAreaVisualKey,
        geometry: TextAreaGeometry,
        lines: impl Into<Arc<[TextAreaVisualLine]>>,
        plain_source: Option<Arc<str>>,
        adjusted_at: Option<usize>,
        #[cfg(feature = "diff-view")] own_source_heights: Option<Arc<Vec<u16>>>,
    ) {
        self.insert(TextAreaVisualCacheEntry {
            key,
            geometry,
            lines: lines.into(),
            plain_source,
            adjusted_at,
            #[cfg(feature = "diff-view")]
            own_source_heights,
        });
    }

    fn insert(&mut self, entry: TextAreaVisualCacheEntry) {
        self.entries.retain(|old| {
            // Once the caret has reflowed a row, revisiting an earlier cursor
            // position must not restore the unadjusted break for this layout.
            let superseded = entry.adjusted_at.is_some()
                && old.adjusted_at.is_none()
                && old.key.matches_without_caret(&entry.key);
            old.key != entry.key && !superseded
        });
        self.entries.push(entry);
        if self.entries.len() > 2 {
            self.entries.remove(0);
        }
    }

    /// Update a plain, unwrapped row without changing its allocation. Prepared
    /// widths drive wrapping, while the visual end is measured in graphemes.
    /// Both need room for the caret, including on an auto-height editor.
    pub(super) fn edit_single_row(
        &mut self,
        value: &str,
        cursor: usize,
        hash: u64,
    ) -> Option<usize> {
        let entry = self.entries.last()?;
        let [line] = entry.lines.as_ref() else {
            return None;
        };
        let width = entry.geometry.content_width;
        if entry.adjusted_at.is_some()
            || line.visual_end_col >= width
            || entry.geometry.max_line_width >= width
        {
            return None;
        }

        let mut next = entry.clone();
        next.key.value_hash = hash;
        next.key.caret = Some(cursor);
        let tab_stop = next.key.tab_stop;
        let (_, columns) = self.prepared_text(next.key.prepared_key(), value, None, tab_stop);
        let visual_end = if value.is_ascii() {
            columns
        } else {
            str_visual_width_with_tabs(value, None, 0, usize::from(tab_stop))
        };
        if columns >= width || visual_end >= width {
            return None;
        }

        let row = Arc::make_mut(&mut next.lines).first_mut()?;
        row.end = value.len();
        row.visual_end_col = visual_end;
        next.geometry.max_line_width = columns;
        self.insert(next);
        Some(columns)
    }

    /// Reuse a hard line end only when the ordinary layout would leave
    /// room for the caret. Match the prepared widths used by the wrapper,
    /// since displayed columns can differ for tabs and combined glyphs.
    fn has_caret_space(&self, entry: &TextAreaVisualCacheEntry, caret: usize) -> bool {
        let index = entry.lines.partition_point(|row| row.end < caret);
        let Some(row) = entry.lines.get(index).filter(|row| row.end == caret) else {
            return false;
        };
        if entry.plain_source.is_some() {
            return row.visual_end_col - row.visual_start_col < entry.geometry.content_width;
        }
        let key = entry.key.prepared_key();
        self.prepared_entries
            .iter()
            .find(|p| p.key == key)
            .is_some_and(|p| {
                p.prepared.row_width(row.start, row.end) < entry.geometry.content_width
            })
    }

    /// Find the entry for `key` and make it the latest one.
    fn promote(
        &mut self,
        key: &TextAreaVisualKey,
        area: &TextArea,
    ) -> Option<&TextAreaVisualCacheEntry> {
        // Returning to a previous value (for example via undo) is a text
        // change. A break kept only for a prior cursor move no longer applies.
        if self
            .entries
            .last()
            .is_some_and(|last| last.key.value_hash != key.value_hash)
        {
            self.entries.retain(|entry| {
                entry.key.value_hash != key.value_hash
                    || entry.adjusted_at.is_none()
                    || entry.adjusted_at == key.caret
            });
        }
        if let Some(idx) = self.entries.iter().position(|entry| entry.key == *key) {
            self.entries[idx..].rotate_left(1);
        } else {
            // Only a hard line end can reserve a new caret cell. A soft wrap
            // already has a following row starting at the same byte. Preserve
            // a previously adjusted wrap just as the full layout path does.
            let caret = key.caret?;
            let entry = self.get_caret_adjusted_entry(key).or_else(|| {
                self.entries
                    .iter()
                    .rev()
                    .find(|entry| entry.key.matches_without_caret(key))
            })?;
            if matches!(area.value.as_bytes().get(caret), None | Some(b'\n' | b'\r'))
                && (!area.virtual_texts.is_empty() || !self.has_caret_space(entry, caret))
            {
                return None;
            }
            let mut reused = entry.clone();
            reused.key.caret = Some(caret);
            self.insert(reused);
        }
        self.entries.last()
    }

    /// Lines from the most recent layout pass, whether computed or cached.
    ///
    /// Unlike [`Self::get_lines`], this ignores the cache key, so the returned
    /// byte offsets may belong to an older value of the text (e.g. right after
    /// undo/delete, before the next layout pass). Callers slicing the current
    /// text with these offsets must clamp them to char boundaries first (see
    /// `crate::utils::text::clamp_cursor` / `next_char_boundary`), or they can
    /// panic inside multi-byte characters.
    pub(crate) fn latest_lines(&self) -> Option<&[TextAreaVisualLine]> {
        self.entries.last().map(|e| e.lines.as_ref())
    }

    /// Share the latest rows across keyboard dispatch without copying a large file.
    pub(crate) fn latest_lines_cloned(&self) -> Option<Arc<[TextAreaVisualLine]>> {
        self.entries.last().map(|e| Arc::clone(&e.lines))
    }

    pub(super) fn fold_header(&self, line: usize) -> usize {
        self.folds.header(line).unwrap_or(line)
    }

    /// Zero-based source line shown on visual row `row`.
    pub(crate) fn source_line_at(&self, row: usize) -> Option<usize> {
        // `TextAreaVisualLine::line_num` is one-based.
        Some(self.latest_lines()?.get(row)?.line_num.saturating_sub(1))
    }

    fn prepared_text(
        &mut self,
        key: TextAreaPreparedKey,
        value: &str,
        sentinel: Option<&crate::utils::text::SentinelInfo>,
        tab_stop: u8,
    ) -> (Arc<PreparedText>, usize) {
        if let Some((idx, _)) = self
            .prepared_entries
            .iter()
            .enumerate()
            .find(|(_, entry)| entry.key == key)
        {
            let entry = self.prepared_entries.remove(idx);
            let result = (entry.prepared.clone(), entry.max_line_width);
            self.prepared_entries.push(entry);
            return result;
        }

        let prepared = Arc::new(prepare_text(value, sentinel, tab_stop as usize));
        let max_line_width = max_logical_line_width(&prepared);
        self.prepared_entries.push(TextAreaPreparedCacheEntry {
            key,
            prepared: prepared.clone(),
            max_line_width,
        });
        if self.prepared_entries.len() > 2 {
            self.prepared_entries.remove(0);
        }
        (prepared, max_line_width)
    }
}

impl TextAreaVisualKey {
    fn prepared_key(&self) -> TextAreaPreparedKey {
        TextAreaPreparedKey {
            value_hash: self.value_hash,
            sentinel_ph_width: self.sentinel_ph_width,
            sentinel_count: self.sentinel_count,
            custom_sentinel_hash: self.custom_sentinel_hash,
            tab_stop: self.tab_stop,
        }
    }

    fn matches_without_caret(&self, other: &Self) -> bool {
        let mut key = self.clone();
        key.caret = None;
        let mut other = other.clone();
        other.caret = None;
        key == other
    }

    #[cfg_attr(not(feature = "diff-view"), allow(unused_mut))]
    fn matches_without_split_wrap(&self, other: &Self) -> bool {
        let mut other = other.clone();
        #[cfg(feature = "diff-view")]
        {
            other.split_wrap_pane_widths = self.split_wrap_pane_widths;
            other.split_wrap_scrollbar_cols = self.split_wrap_scrollbar_cols;
            other.split_wrap_layout_pass = self.split_wrap_layout_pass;
        }
        *self == other
    }
}

pub(crate) fn hash_text(value: &str) -> u64 {
    let mut hasher = FxHasher::default();
    value.hash(&mut hasher);
    hasher.finish()
}

pub(crate) fn hash_peer_source_lines(peer_source_lines: Option<&Arc<Vec<Arc<str>>>>) -> u64 {
    let mut hasher = FxHasher::default();
    if let Some(lines) = peer_source_lines {
        lines.len().hash(&mut hasher);
        for line in lines.iter() {
            line.as_ref().hash(&mut hasher);
        }
    } else {
        0usize.hash(&mut hasher);
    }
    hasher.finish()
}

pub(crate) fn logical_line_count(value: &str) -> usize {
    if value.is_empty() {
        1
    } else {
        value.as_bytes().iter().filter(|&&b| b == b'\n').count() + 1
    }
}

/// The column to draw the caret in. Read-only text reserves no cell past its longest line, so the
/// caret after a full row sits on that row's last cell.
pub(crate) fn text_area_caret_col(col: usize, content_width: usize, read_only: bool) -> usize {
    if read_only {
        col.min(content_width.saturating_sub(1))
    } else {
        col
    }
}

pub(crate) fn text_area_cursor_reserve(wrap: bool, read_only: bool) -> u16 {
    u16::from(!wrap && !read_only)
}

pub(crate) struct TextAreaVisualKeyArgs {
    pub inner_w: u16,
    pub wrap: bool,
    pub line_numbers: bool,
    pub min_line_number_width: u8,
    pub scrollbar: bool,
    pub scrollbar_over_border: bool,
    pub scrollbar_gap: u16,
    pub read_only: bool,
    pub cursor: usize,
    pub tab_stop: u8,
    pub sentinel_ph_width: usize,
    pub sentinel_count: usize,
    pub custom_sentinel_hash: u64,
    pub virtual_text_hash: u64,
    pub gutter_col_width: u16,
    pub gutter_gap: u16,
    #[cfg(feature = "diff-view")]
    pub split_wrap_pane_widths: Option<(u16, u16)>,
    #[cfg(feature = "diff-view")]
    pub split_wrap_scrollbar_cols: Option<(u16, u16)>,
    #[cfg(feature = "diff-view")]
    pub split_wrap_layout_pass: u8,
}

pub(crate) fn make_text_area_visual_key(
    value_hash: u64,
    peer_hash: u64,
    args: TextAreaVisualKeyArgs,
) -> TextAreaVisualKey {
    let TextAreaVisualKeyArgs {
        inner_w,
        wrap,
        line_numbers,
        min_line_number_width,
        scrollbar,
        scrollbar_over_border,
        scrollbar_gap,
        read_only,
        cursor,
        tab_stop,
        sentinel_ph_width,
        sentinel_count,
        custom_sentinel_hash,
        virtual_text_hash,
        gutter_col_width,
        gutter_gap,
        #[cfg(feature = "diff-view")]
        split_wrap_pane_widths,
        #[cfg(feature = "diff-view")]
        split_wrap_scrollbar_cols,
        #[cfg(feature = "diff-view")]
        split_wrap_layout_pass,
    } = args;
    TextAreaVisualKey {
        value_hash,
        peer_hash,
        inner_w,
        wrap,
        line_numbers,
        min_line_number_width,
        reserve_scrollbar_col: scrollbar && !scrollbar_over_border,
        reserve_scrollbar_gap: if scrollbar && !scrollbar_over_border {
            scrollbar_gap
        } else {
            0
        },
        read_only,
        caret: (wrap && !read_only).then_some(cursor),
        tab_stop,
        sentinel_ph_width,
        sentinel_count,
        custom_sentinel_hash,
        virtual_text_hash,
        gutter_col_width,
        gutter_gap,
        #[cfg(feature = "diff-view")]
        split_wrap_pane_widths,
        #[cfg(feature = "diff-view")]
        split_wrap_scrollbar_cols,
        #[cfg(feature = "diff-view")]
        split_wrap_layout_pass,
    }
}

pub(crate) fn text_area_gutter_width(
    logical_lines_count: usize,
    line_numbers: bool,
    min_line_number_width: u8,
    gutter_col_width: u16,
) -> u16 {
    if gutter_col_width > 0 {
        gutter_col_width
    } else if line_numbers {
        logical_lines_count
            .to_string()
            .len()
            .max(min_line_number_width as usize) as u16
            + 2
    } else {
        0
    }
}

pub(crate) fn text_area_total_gutter_width(
    logical_lines_count: usize,
    line_numbers: bool,
    min_line_number_width: u8,
    gutter_col_width: u16,
    gutter_gap: u16,
) -> u16 {
    let gutter_width = text_area_gutter_width(
        logical_lines_count,
        line_numbers,
        min_line_number_width,
        gutter_col_width,
    );
    gutter_width.saturating_add(if gutter_width > 0 { gutter_gap } else { 0 })
}

pub(crate) fn text_area_visual_line_for_cursor(
    lines: &[TextAreaVisualLine],
    cursor: usize,
) -> usize {
    // Row ends are ordered. At a shared boundary the first continuation
    // owns the caret, even when several empty rows cover the same byte.
    let idx = lines.partition_point(|line| line.end < cursor);
    let Some(line) = lines.get(idx).filter(|line| line.start <= cursor) else {
        return lines.len().saturating_sub(1);
    };
    if cursor == line.end
        && !(cursor == line.start && line.continuation)
        && lines.get(idx + 1).is_some_and(|next| {
            next.line_num == line.line_num
                && next.continuation
                && next.start == cursor
                && !next.is_wrap_padding()
        })
    {
        return idx + 1;
    }
    idx
}

fn cursor_visual_line_for_cursor(lines: &[TextAreaVisualLine], cursor: usize) -> usize {
    text_area_visual_line_for_cursor(lines, cursor)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TextAreaVisualLine {
    pub line_num: usize,
    pub continuation: bool,
    pub start: usize,
    pub end: usize,
    /// Visual column at the left edge within the logical line.
    pub visual_start_col: usize,
    /// Visual column just after this row's rendered content within the logical line.
    pub visual_end_col: usize,
    /// Whether inline virtual text anchored at `start` belongs to this row.
    pub starts_with_virtual_text: bool,
    /// Whether inline virtual text anchored at `end` belongs to this row.
    pub ends_with_virtual_text: bool,
}

impl TextAreaVisualLine {
    /// Whether this blank row only keeps a split diff pane level with its peer. The caret never
    /// rests on one. An editable caret row past a full line starts at that line's width instead.
    pub(crate) fn is_wrap_padding(&self) -> bool {
        self.continuation && self.start == self.end && self.visual_start_col == 0
    }
}

impl TextAreaVisualCacheEntry {
    /// Reuse complete logical lines, including a shifted tail after a split
    /// or join. Row byte offsets and line numbers are document-relative, but
    /// tab stops and columns restart after each LF.
    fn reflow_edits(
        &self,
        old: &str,
        value: &str,
        sources: &[std::ops::Range<usize>],
        caret: Option<usize>,
        out: &mut Vec<TextAreaVisualLine>,
    ) -> (usize, bool, usize) {
        let mut starts = Vec::with_capacity(self.geometry.total_logical_lines + 1);
        for (i, row) in self.lines.iter().enumerate() {
            if !row.continuation {
                starts.push(i);
            }
        }
        let old_count = starts.len();
        starts.push(self.lines.len());
        let width = self.geometry.content_width;
        let mut widest = 0;
        let mut adjusted = false;
        let mut measured = 0;
        for (i, source) in sources.iter().enumerate() {
            // Include the delimiter so a CRLF stays one hard break, and
            // an overwide glyph before LF behaves exactly as in full layout.
            let end = (source.end + 1).min(value.len());
            let text = &value[source.start..end];
            let line_caret = caret
                .filter(|&c| source.contains(&c) || c == source.end)
                .map(|c| c - source.start);
            let matching = |idx: usize| {
                let rows = self.lines.get(*starts.get(idx)?..*starts.get(idx + 1)?)?;
                let start = rows.first()?.start;
                let end = self
                    .lines
                    .get(starts[idx + 1])
                    .map_or(old.len(), |row| row.start);
                // A text change releases any earlier edit-time reservation.
                if self
                    .adjusted_at
                    .is_some_and(|c| (start..end).contains(&c) || (c == end && end == old.len()))
                    || old.get(start..end)? != text
                {
                    return None;
                }
                let last = rows.last()?;
                if line_caret == Some(last.end - start)
                    && last.visual_end_col - last.visual_start_col == width
                {
                    return None;
                }
                Some((start, rows))
            };
            let reused = matching(i).or_else(|| {
                if old_count == sources.len() {
                    return None;
                }
                matching(old_count.checked_sub(sources.len() - i)?)
            });
            if let Some((start, rows)) = reused {
                out.extend(rows.iter().map(|row| TextAreaVisualLine {
                    line_num: i + 1,
                    start: source.start + (row.start - start),
                    end: source.start + (row.end - start),
                    ..row.clone()
                }));
            } else {
                measured += 1;
                let prepared = prepare_text(text, None, self.key.tab_stop as usize);
                let mut ranges = if let Some(caret) = line_caret {
                    let (ranges, changed) = layout_lines_with_caret(&prepared, width, caret);
                    adjusted |= changed;
                    ranges
                } else {
                    layout_lines(&prepared, width)
                };
                if text.ends_with('\n') {
                    ranges.pop(); // The next source owns the trailing empty row.
                }
                let mut col = 0;
                for (j, row) in ranges.into_iter().enumerate() {
                    out.push(TextAreaVisualLine {
                        line_num: i + 1,
                        continuation: j > 0,
                        start: source.start + row.start,
                        end: source.start + row.end,
                        visual_start_col: col,
                        visual_end_col: col + row.columns,
                        starts_with_virtual_text: false,
                        ends_with_virtual_text: false,
                    });
                    col += row.columns;
                }
            }
            if let Some(last) = out.last() {
                widest = widest.max(last.visual_end_col);
            }
        }
        (widest, adjusted, measured)
    }

    /// Compare complete source lines at the same index and at the same distance
    /// from EOF so insertions and deletions can also reuse the unchanged tail.
    fn plain_width(&self, line: &str, index: usize, total: usize) -> Option<usize> {
        let source = self.plain_source.as_ref()?;
        let matching = |i: usize| {
            let row = self.lines.get(i)?;
            (source.get(row.start..row.end)? == line).then_some(row.visual_end_col)
        };
        matching(index).or_else(|| {
            if total == self.lines.len() {
                return None;
            }
            matching(self.lines.len().checked_sub(total - index)?)
        })
    }
}

fn max_logical_line_width(prepared: &PreparedText) -> usize {
    let mut max_line_width = 0usize;
    let mut current_line_width = 0usize;
    for (seg, width) in prepared.segments.iter().zip(prepared.widths.iter()) {
        if seg.kind == SegmentKind::HardBreak {
            max_line_width = max_line_width.max(current_line_width);
            current_line_width = 0;
        } else {
            current_line_width = current_line_width.saturating_add(*width);
        }
    }
    max_line_width.max(current_line_width)
}

struct VirtualLayoutLineArgs {
    line_num: usize,
    continuation: bool,
    line_start_abs: usize,
    start: usize,
    end: usize,
    visual_start_col: usize,
    visual_end_col: usize,
    starts_with_virtual_text: bool,
    ends_with_virtual_text: bool,
}

fn push_virtual_layout_line(out: &mut Vec<TextAreaVisualLine>, args: VirtualLayoutLineArgs) {
    let VirtualLayoutLineArgs {
        line_num,
        continuation,
        line_start_abs,
        start,
        end,
        visual_start_col,
        visual_end_col,
        starts_with_virtual_text,
        ends_with_virtual_text,
    } = args;
    out.push(TextAreaVisualLine {
        line_num,
        continuation,
        start: line_start_abs.saturating_add(start),
        end: line_start_abs.saturating_add(end),
        visual_start_col,
        visual_end_col,
        starts_with_virtual_text,
        ends_with_virtual_text,
    });
}

pub(crate) struct VirtualTextLayoutCtx<'a> {
    pub line_start_abs: usize,
    pub line_num: usize,
    pub wrap: bool,
    pub content_width: usize,
    pub caret: Option<usize>,
    pub sentinel: Option<&'a crate::utils::text::SentinelInfo>,
    pub tab_stop: usize,
    pub insertions: &'a [VirtualTextInsertion],
}

pub(crate) fn layout_line_with_inline_virtual_text(
    line: &str,
    ctx: VirtualTextLayoutCtx<'_>,
    out: &mut Vec<TextAreaVisualLine>,
) -> (usize, bool) {
    let VirtualTextLayoutCtx {
        line_start_abs,
        line_num,
        wrap,
        content_width,
        caret,
        sentinel,
        tab_stop,
        insertions,
    } = ctx;
    let max_line_width = visual_col_with_virtual(line, 0, tab_stop, sentinel, insertions);
    let wrap_width = if wrap
        && content_width > 1
        && caret == Some(line_start_abs.saturating_add(line.len()))
        && max_line_width == content_width
    {
        content_width - 1
    } else {
        content_width.max(1)
    };
    let caret_adjusted = wrap_width < content_width.max(1);
    if !wrap || max_line_width <= wrap_width {
        push_virtual_layout_line(
            out,
            VirtualLayoutLineArgs {
                line_num,
                continuation: false,
                line_start_abs,
                start: 0,
                end: line.len(),
                visual_start_col: 0,
                visual_end_col: max_line_width,
                starts_with_virtual_text: insertions.iter().any(|insertion| insertion.anchor == 0),
                ends_with_virtual_text: insertions
                    .iter()
                    .any(|insertion| insertion.anchor == line.len()),
            },
        );
        return (max_line_width, caret_adjusted);
    }

    let mut insertion_idx = 0usize;
    let mut row_start = 0usize;
    let mut row_end = 0usize;
    let mut row_start_col = 0usize;
    let mut row_width = 0usize;
    let mut row_has_content = false;
    let mut row_starts_with_virtual = false;
    let mut row_ends_with_virtual = false;
    let mut is_first_row = true;

    let add_unit = |unit_start: usize,
                    unit_end: usize,
                    unit_width: usize,
                    is_virtual: bool,
                    out: &mut Vec<TextAreaVisualLine>,
                    row_start: &mut usize,
                    row_end: &mut usize,
                    row_start_col: &mut usize,
                    row_width: &mut usize,
                    row_has_content: &mut bool,
                    row_starts_with_virtual: &mut bool,
                    row_ends_with_virtual: &mut bool,
                    is_first_row: &mut bool| {
        if *row_has_content && (*row_width).saturating_add(unit_width) > wrap_width {
            push_virtual_layout_line(
                out,
                VirtualLayoutLineArgs {
                    line_num,
                    continuation: !*is_first_row,
                    line_start_abs,
                    start: *row_start,
                    end: *row_end,
                    visual_start_col: *row_start_col,
                    visual_end_col: (*row_start_col).saturating_add(*row_width),
                    starts_with_virtual_text: *row_starts_with_virtual,
                    ends_with_virtual_text: *row_ends_with_virtual,
                },
            );
            *row_start_col = (*row_start_col).saturating_add(*row_width);
            *row_start = unit_start;
            *row_end = unit_start;
            *row_width = 0;
            *row_has_content = false;
            *row_starts_with_virtual = false;
            *row_ends_with_virtual = false;
            *is_first_row = false;
        }

        if !*row_has_content {
            *row_start = unit_start;
            *row_end = unit_start;
            *row_starts_with_virtual = is_virtual;
        }
        *row_width = (*row_width).saturating_add(unit_width);
        *row_end = unit_end;
        *row_has_content = true;
        *row_ends_with_virtual = is_virtual;
    };

    // Row starts must use the same columns as vertical movement and hit testing.
    for (idx, unit, width) in display_units(line, sentinel) {
        while let Some(insertion) = insertions.get(insertion_idx) {
            if insertion.anchor != idx {
                break;
            }
            add_unit(
                idx,
                idx,
                insertion.width,
                true,
                out,
                &mut row_start,
                &mut row_end,
                &mut row_start_col,
                &mut row_width,
                &mut row_has_content,
                &mut row_starts_with_virtual,
                &mut row_ends_with_virtual,
                &mut is_first_row,
            );
            insertion_idx = insertion_idx.saturating_add(1);
        }
        let unit_width = if unit == "\t" && tab_stop > 0 {
            let logical_col = row_start_col.saturating_add(row_width);
            tab_stop - (logical_col % tab_stop)
        } else {
            width
        };
        add_unit(
            idx,
            idx.saturating_add(unit.len()),
            unit_width,
            false,
            out,
            &mut row_start,
            &mut row_end,
            &mut row_start_col,
            &mut row_width,
            &mut row_has_content,
            &mut row_starts_with_virtual,
            &mut row_ends_with_virtual,
            &mut is_first_row,
        );
    }

    while let Some(insertion) = insertions.get(insertion_idx) {
        if insertion.anchor > line.len() {
            break;
        }
        add_unit(
            line.len(),
            line.len(),
            insertion.width,
            true,
            out,
            &mut row_start,
            &mut row_end,
            &mut row_start_col,
            &mut row_width,
            &mut row_has_content,
            &mut row_starts_with_virtual,
            &mut row_ends_with_virtual,
            &mut is_first_row,
        );
        insertion_idx = insertion_idx.saturating_add(1);
    }

    if row_has_content {
        push_virtual_layout_line(
            out,
            VirtualLayoutLineArgs {
                line_num,
                continuation: !is_first_row,
                line_start_abs,
                start: row_start,
                end: row_end,
                visual_start_col: row_start_col,
                visual_end_col: row_start_col.saturating_add(row_width),
                starts_with_virtual_text: row_starts_with_virtual,
                ends_with_virtual_text: row_ends_with_virtual,
            },
        );
    } else {
        push_virtual_layout_line(
            out,
            VirtualLayoutLineArgs {
                line_num,
                continuation: false,
                line_start_abs,
                start: 0,
                end: 0,
                visual_start_col: 0,
                visual_end_col: 0,
                starts_with_virtual_text: false,
                ends_with_virtual_text: false,
            },
        );
    }

    (max_line_width, caret_adjusted)
}

// A cursor past the last cell of a hard line needs a real continuation
// row. Merge the sorted insertion points with the projected rows once, so
// even a cursor on every line does not require repeated vector insertions.
fn reserve_secondary_caret_rows(
    lines: &mut Vec<TextAreaVisualLine>,
    mut secondary: &[usize],
    width: usize,
) {
    let mut result = Vec::new();
    let mut copied = 0;
    for (i, row) in lines.iter().enumerate() {
        while secondary.first().is_some_and(|&byte| byte < row.end) {
            secondary = &secondary[1..];
        }
        if secondary.is_empty() {
            break;
        }
        if secondary[0] != row.end
            || row.visual_end_col.saturating_sub(row.visual_start_col) != width
            || lines
                .get(i + 1)
                .is_some_and(|next| next.line_num == row.line_num)
        {
            continue;
        }
        result.extend_from_slice(&lines[copied..=i]);
        copied = i + 1;
        result.push(TextAreaVisualLine {
            line_num: row.line_num,
            continuation: true,
            start: row.end,
            end: row.end,
            visual_start_col: row.visual_end_col,
            visual_end_col: row.visual_end_col,
            starts_with_virtual_text: false,
            ends_with_virtual_text: false,
        });
    }
    if copied != 0 {
        result.extend_from_slice(&lines[copied..]);
        *lines = result;
    }
}

fn cursor_visual_line_for_wrapped_lines(lines: &[TextAreaVisualLine], cursor: usize) -> usize {
    text_area_visual_line_for_cursor(lines, cursor)
}

pub fn measure_text_area(text_area: &TextArea) -> (u16, u16) {
    let value = text_area.value.as_ref();
    let sentinel = text_area.sentinel_info();
    let mut w = 0usize;
    let mut h = 0usize;

    let tab_stop = text_area.tab_display_width as usize;
    let folds = text_area.active_folds();
    for (idx, line) in value.lines().enumerate() {
        if folds.hides(idx) {
            continue;
        }
        w = w.max(str_visual_width_with_tabs(
            line,
            sentinel.as_ref(),
            0,
            tab_stop,
        ));
        h = h.saturating_add(1);
    }
    if h == 0 {
        h = 1;
    }

    if !text_area.read_only {
        w = w.saturating_add(1);
    }

    let lines_count = logical_line_count(value);
    w = w.saturating_add(text_area_total_gutter_width(
        lines_count,
        text_area.line_numbers,
        text_area.min_line_number_width,
        text_area.gutter_col_width,
        text_area.gutter_gap,
    ) as usize);

    w = w.saturating_add(text_area.padding.horizontal() as usize);
    let mut final_h = h.saturating_add(text_area.padding.vertical() as usize);

    if text_area.border {
        w = w.saturating_add(2);
        final_h = final_h.saturating_add(2);
    }

    let w = w.min(u16::MAX as usize) as u16;
    let h = final_h.min(u16::MAX as usize) as u16;
    (w, h)
}

pub fn measure_text_area_constrained(text_area: &TextArea, max_width: Option<u16>) -> (u16, u16) {
    let (natural_w, natural_h) = measure_text_area(text_area);

    let effective_max_w = match (text_area.width, max_width) {
        (crate::style::Length::Px(px), Some(mw)) => Some(mw.min(px)),
        (crate::style::Length::Px(px), None) => Some(px),
        (crate::style::Length::Percent(percent), Some(mw)) => {
            Some(crate::style::Length::Percent(percent).resolve(mw, mw))
        }
        (crate::style::Length::Percent(_), None) => None,
        (crate::style::Length::Flex(_) | crate::style::Length::Auto, _) => max_width,
    };

    let Some(max_w) = effective_max_w else {
        return (natural_w, natural_h);
    };

    let is_fixed_width = matches!(
        text_area.width,
        crate::style::Length::Px(_) | crate::style::Length::Percent(_)
    );

    if !text_area.wrap {
        let w = if is_fixed_width {
            max_w
        } else {
            natural_w.min(max_w)
        };

        let mut h = natural_h;
        if matches!(text_area.height, crate::style::Length::Auto) {
            let border_w: u16 = if text_area.border { 2 } else { 0 };
            let inner_w = w
                .saturating_sub(border_w)
                .saturating_sub(text_area.padding.horizontal());
            let value_hash = hash_text(text_area.value.as_ref());
            let geo =
                calculate_text_area_visual_metrics(text_area, inner_w, true, value_hash, None);
            let h_scrollbar_over_border = text_area.h_scrollbar
                && matches!(text_area.h_scrollbar_variant, ScrollbarVariant::Integrated)
                && text_area.border;
            let h_scrollbar_visible =
                text_area.h_scrollbar && !text_area.wrap && geo.max_line_width > geo.content_width;
            if h_scrollbar_visible && !h_scrollbar_over_border {
                h = h.saturating_add(1);
            }
        }

        return (w, h);
    }

    // For wrapping calculations, use the width that will actually be available.
    // If width is Flex or Auto, the TextArea will expand to fill available space,
    // so we should use max_w for wrapping calculations to ensure consistency
    // with reconcile_text_area which uses the actual allocated rect.
    let layout_w = text_area.width.resolve(max_w, max_w).min(max_w);
    let clamped_w = if is_fixed_width {
        layout_w
    } else {
        natural_w.min(layout_w)
    };

    let border_w: u16 = if text_area.border { 2 } else { 0 };
    let padding_h = text_area.padding.horizontal();
    // Use layout_w (not clamped_w) for inner_w to match actual rendering width
    let inner_w = layout_w.saturating_sub(border_w).saturating_sub(padding_h);

    let mut visual_h = if matches!(text_area.height, crate::style::Length::Auto) {
        stable_wrapped_auto_height_lines(text_area, inner_w)
    } else {
        let value_hash = hash_text(text_area.value.as_ref());
        calculate_text_area_visual_metrics(text_area, inner_w, false, value_hash, None)
            .total_visual_lines
    };
    visual_h = visual_h.saturating_add(text_area.padding.vertical() as usize);
    if text_area.border {
        visual_h = visual_h.saturating_add(2);
    }

    (clamped_w, visual_h as u16)
}

pub(crate) fn text_area_pending_vim_search_row(
    text_area: &TextArea,
    node_kind: Option<&NodeKind>,
) -> bool {
    matches!(
        node_kind,
        Some(NodeKind::TextArea(node))
            if text_area.vim_motions
                && !text_area.read_only
                && text_area.on_change.is_some()
                && node.vim_search_feedback.as_ref().is_some_and(|feedback| feedback.pending)
    )
}

pub(crate) fn text_area_auto_height_for_width(
    text_area: &TextArea,
    width: u16,
    pending_vim_search_row: bool,
    parent_h_edge: bool,
) -> u16 {
    let (natural_w, natural_h) = measure_text_area(text_area);
    let resolved_w = if matches!(text_area.width, crate::style::Length::Auto) {
        natural_w.min(width)
    } else {
        width
    };
    let inner_w = resolved_w
        .saturating_sub(if text_area.border { 2 } else { 0 })
        .saturating_sub(text_area.padding.horizontal());
    if text_area.wrap {
        let mut visual_h = stable_wrapped_auto_height_lines(text_area, inner_w)
            .saturating_add(usize::from(pending_vim_search_row));
        visual_h = visual_h.saturating_add(text_area.padding.vertical() as usize);
        if text_area.border {
            visual_h = visual_h.saturating_add(2);
        }
        return visual_h.min(u16::MAX as usize) as u16;
    }

    let value_hash = hash_text(text_area.value.as_ref());
    let geo = calculate_text_area_visual_metrics(text_area, inner_w, true, value_hash, None);
    let h_scrollbar_over_border = text_area.h_scrollbar
        && matches!(text_area.h_scrollbar_variant, ScrollbarVariant::Integrated)
        && (text_area.border || parent_h_edge);
    let h_scrollbar_visible =
        text_area.h_scrollbar && geo.max_line_width > geo.content_width && !pending_vim_search_row;
    let mut height = natural_h.saturating_add(u16::from(pending_vim_search_row));
    if h_scrollbar_visible && !h_scrollbar_over_border {
        height = height.saturating_add(1);
    }
    height
}

fn stable_wrapped_auto_height_lines(text_area: &TextArea, inner_w: u16) -> usize {
    if !text_area.read_only && !text_area.secondary_cursors().is_empty() {
        // Several independent full rows can need a continuation at once.
        return calculate_text_area_visual_metrics(
            text_area,
            inner_w,
            true,
            hash_text(&text_area.value),
            None,
        )
        .total_visual_lines;
    }
    let mut normal_layout = text_area.clone();
    normal_layout.read_only = true;
    let mut cache = TextAreaVisualCache::default();
    let geometry = calculate_text_area_visual_metrics(
        &normal_layout,
        inner_w,
        true,
        hash_text(normal_layout.value.as_ref()),
        Some(&mut cache),
    );
    let needs_caret_row = !text_area.read_only
        && geometry.content_width > 0
        && cache.latest_lines().is_some_and(|lines| {
            lines.iter().enumerate().any(|(idx, line)| {
                let row_width = line.visual_end_col.saturating_sub(line.visual_start_col);
                let next_is_real_continuation = lines.get(idx + 1).is_some_and(|next| {
                    next.line_num == line.line_num
                        && next.continuation
                        && next.start == line.end
                        && next.start != next.end
                });
                row_width == geometry.content_width && !next_is_real_continuation
            })
        });
    geometry
        .total_visual_lines
        .saturating_add(usize::from(needs_caret_row))
}

pub(crate) fn calculate_text_area_visual_metrics(
    text_area: &TextArea,
    inner_w: u16,
    scrollbar_over_border: bool,
    value_hash: u64,
    mut cache: Option<&mut TextAreaVisualCache>,
) -> TextAreaGeometry {
    let value = text_area.value.as_ref();
    let wrap = text_area.wrap;
    let line_numbers = text_area.line_numbers;
    let min_line_number_width = text_area.min_line_number_width;
    let scrollbar = text_area.scrollbar;
    let cursor = text_area.cursor;
    let sentinel = text_area.sentinel_info();
    // Sentinel cache key: image placeholder width + image count + custom sentinel widths hash
    let (sentinel_ph_width, sentinel_count) = sentinel
        .as_ref()
        .and_then(|si| si.image.map(|(_, _, pw)| (pw, text_area.images.len())))
        .unwrap_or((0, 0));
    let custom_sentinel_widths_hash: u64 = {
        use std::hash::{Hash, Hasher};
        let mut h = rustc_hash::FxHasher::default();
        if let Some(si) = sentinel.as_ref()
            && let Some((_, _, ref widths, _)) = si.custom
        {
            widths.hash(&mut h);
        }
        h.finish()
    };
    let virtual_text_hash = super::text_area_virtual_text_hash(&text_area.virtual_texts);
    let cache_key = make_text_area_visual_key(
        value_hash,
        hash_peer_source_lines(text_area.peer_source_lines.as_ref()),
        TextAreaVisualKeyArgs {
            inner_w,
            wrap,
            line_numbers,
            min_line_number_width,
            scrollbar,
            scrollbar_over_border,
            scrollbar_gap: text_area.scrollbar_config.gap,
            read_only: text_area.read_only,
            cursor: text_area.cursor,
            tab_stop: text_area.tab_display_width,
            sentinel_ph_width,
            sentinel_count,
            custom_sentinel_hash: custom_sentinel_widths_hash,
            virtual_text_hash,
            gutter_col_width: text_area.gutter_col_width,
            gutter_gap: text_area.gutter_gap,
            #[cfg(feature = "diff-view")]
            split_wrap_pane_widths: if let (Some(sync), Some(side)) =
                (&text_area.split_wrap_sync, text_area.split_wrap_side)
            {
                split_wrap_pane_widths(sync, side)
            } else {
                None
            },
            #[cfg(feature = "diff-view")]
            split_wrap_scrollbar_cols: text_area
                .split_wrap_sync
                .as_ref()
                .map(split_wrap_scrollbar_cols_pair),
            #[cfg(feature = "diff-view")]
            split_wrap_layout_pass: text_area
                .split_wrap_sync
                .as_ref()
                .map(split_wrap_layout_pass)
                .unwrap_or(0),
        },
    );

    let folds = text_area.active_folds();
    // Drawing, selection and hit testing all use the same projected rows.
    // Prepared text is independent of which sections are currently visible.
    let secondary = if wrap && !text_area.read_only {
        text_area.secondary_cursors()
    } else {
        &[]
    };
    if let Some(cache) = cache.as_mut()
        && (cache.folds != folds || cache.secondary != secondary)
    {
        cache.entries.clear();
        cache.folds = folds.clone();
        cache.secondary.clear();
        cache.secondary.extend_from_slice(secondary);
    }
    if let Some(cache) = cache.as_mut()
        && let Some(entry) = cache.promote(&cache_key, text_area)
    {
        let mut geometry = entry.geometry.clone();
        geometry.cursor_visual_line = if text_area.wrap {
            cursor_visual_line_for_wrapped_lines(&entry.lines, text_area.cursor)
        } else {
            cursor_visual_line_for_cursor(&entry.lines, text_area.cursor)
        };

        #[cfg(feature = "diff-view")]
        if cache_key.split_wrap_layout_pass == 1
            && let (Some(sync), Some(side)) =
                (&text_area.split_wrap_sync, text_area.split_wrap_side)
            && let Some(heights) = &entry.own_source_heights
        {
            record_pass1_source_heights(sync, side, heights);
        }
        return geometry;
    }

    let logical_lines_count = logical_line_count(value);

    let gutter_width = text_area_total_gutter_width(
        logical_lines_count,
        line_numbers,
        min_line_number_width,
        text_area.gutter_col_width,
        text_area.gutter_gap,
    ) as usize;

    let scrollbar_cols: u16 = if cache_key.reserve_scrollbar_col {
        1u16.saturating_add(cache_key.reserve_scrollbar_gap)
    } else {
        0
    };

    let reserve_cursor = text_area_cursor_reserve(text_area.wrap, text_area.read_only);
    let content_width = inner_w
        .saturating_sub(gutter_width as u16)
        .saturating_sub(scrollbar_cols)
        .saturating_sub(reserve_cursor) as usize;

    if content_width == 0 {
        return TextAreaGeometry {
            inner_w: 0,
            inner_h: 0,
            gutter_width: 0,
            content_width: 0,
            total_logical_lines: logical_lines_count,
            total_visual_lines: 1,
            cursor_visual_line: 0,
            max_line_width: 0,
            viewport_height: 0,
            h_scrollbar_visible: false,
            v_scrollbar_visible: false,
            scrollbar_zones: Vec::new(),
        };
    }

    let mut source_lines = Vec::with_capacity(logical_lines_count);
    let mut start = 0;
    for line in value.split('\n') {
        let end = start + line.len();
        source_lines.push(start..end);
        start = end + 1;
    }
    let mut visual_lines = Vec::<TextAreaVisualLine>::with_capacity(if folds.is_empty() {
        logical_lines_count
    } else {
        0
    });

    let has_inline_virtual_text = text_area.virtual_texts.iter().any(|vt| {
        vt.placement == super::VirtualTextPlacement::Inline
            && super::virtual_text_content_width(vt) > 0
    });

    let mut caret_adjusted = false;
    let mut plain_source = None;
    // A bare CR breaks a prepared row but does not advance the source line.
    // Leave that case and projections with extra or hidden rows to full layout.
    let plain_wrap = wrap
        && logical_lines_count > 1
        && cache.is_some()
        && !has_inline_virtual_text
        && sentinel.is_none()
        && folds.is_empty()
        && secondary.is_empty()
        && text_area.peer_source_lines.is_none()
        && value
            .match_indices('\r')
            .all(|(i, _)| value.as_bytes().get(i + 1) == Some(&b'\n'));
    let previous_wrap = if plain_wrap {
        plain_source = Some(Arc::clone(&text_area.value));
        // A standalone scrollbar may need two widths on every update.
        cache.as_deref().and_then(|cache| {
            cache.entries.iter().rev().find_map(|entry| {
                if entry.key.wrap
                    && entry.geometry.content_width == content_width
                    && entry.key.tab_stop == cache_key.tab_stop
                {
                    Some((entry, entry.plain_source.as_deref()?))
                } else {
                    None
                }
            })
        })
    } else {
        None
    };
    let max_line_width = if has_inline_virtual_text || (!wrap && !folds.is_empty()) {
        let mut max_line_width = 0usize;
        for (idx, source) in source_lines.iter().enumerate() {
            if folds.hides(idx) {
                continue;
            }
            let line_start = source.start;
            let line_end = source.end;
            let line = &value[source.clone()];
            let insertions = super::inline_virtual_insertions_for_line(
                value,
                &text_area.virtual_texts,
                line_start,
                line_end,
            );
            let (width, adjusted) = layout_line_with_inline_virtual_text(
                line,
                VirtualTextLayoutCtx {
                    line_start_abs: line_start,
                    line_num: idx + 1,
                    wrap,
                    content_width,
                    caret: (!text_area.read_only).then_some(cursor),
                    sentinel: sentinel.as_ref(),
                    tab_stop: text_area.tab_display_width as usize,
                    insertions: &insertions,
                },
                &mut visual_lines,
            );
            caret_adjusted |= adjusted;
            max_line_width = max_line_width.max(width);
        }
        max_line_width
    } else if !wrap {
        // Unwrapped rows are independent of viewport width and caret. Their
        // displayed columns also set the horizontal scroll range, including
        // grapheme clusters whose width differs from the sum of their scalars.
        let mut max_line_width = 0;
        #[cfg(test)]
        let mut measurements = 0;
        let previous = if sentinel.is_none() {
            plain_source = Some(Arc::clone(&text_area.value));
            cache
                .as_deref()
                .and_then(|cache| cache.entries.last())
                .filter(|entry| {
                    !entry.key.wrap && entry.key.tab_stop == text_area.tab_display_width
                })
        } else {
            None
        };
        for (idx, source) in source_lines.iter().enumerate() {
            let (start, end) = (source.start, source.end);
            let line = &value[start..end];
            let line_width = previous
                .and_then(|rows| rows.plain_width(line, idx, logical_lines_count))
                .unwrap_or_else(|| {
                    #[cfg(test)]
                    {
                        measurements += 1;
                    }
                    str_visual_width_with_tabs(
                        line,
                        sentinel.as_ref(),
                        0,
                        text_area.tab_display_width as usize,
                    )
                });
            max_line_width = max_line_width.max(line_width);
            visual_lines.push(TextAreaVisualLine {
                line_num: idx + 1,
                continuation: false,
                start,
                end,
                visual_start_col: 0,
                visual_end_col: line_width,
                starts_with_virtual_text: false,
                ends_with_virtual_text: false,
            });
        }
        #[cfg(test)]
        if let Some(cache) = cache.as_deref_mut() {
            cache.unwrapped_width_measurements += measurements;
        }
        max_line_width
    } else if let Some((previous, old)) = previous_wrap {
        let (width, adjusted, _measured) = previous.reflow_edits(
            old,
            value,
            &source_lines,
            cache_key.caret,
            &mut visual_lines,
        );
        caret_adjusted = adjusted;
        #[cfg(test)]
        if let Some(cache) = cache.as_deref_mut() {
            cache.wrapped_line_measurements += _measured;
        }
        width
    } else {
        #[cfg(test)]
        if let Some(cache) = cache.as_deref_mut() {
            cache.wrapped_line_measurements += logical_lines_count;
        }
        let prepared_key = cache_key.prepared_key();
        let (prepared, max_line_width) = if let Some(cache) = cache.as_deref_mut() {
            cache.prepared_text(
                prepared_key,
                value,
                sentinel.as_ref(),
                text_area.tab_display_width,
            )
        } else {
            let prepared = prepare_text(
                value,
                sentinel.as_ref(),
                text_area.tab_display_width as usize,
            );
            let width = max_logical_line_width(&prepared);
            (Arc::new(prepared), width)
        };

        {
            let line_ranges = if text_area.read_only {
                layout_lines(&prepared, content_width)
            } else {
                let (ranges, adjusted) = layout_lines_with_caret(&prepared, content_width, cursor);
                caret_adjusted = adjusted;
                ranges
            };
            let mut logical_line_idx = 0usize;
            let mut additive_width = false;
            for range in line_ranges {
                while logical_line_idx + 1 < logical_lines_count
                    && range.start >= source_lines[logical_line_idx + 1].start
                {
                    logical_line_idx += 1;
                }
                if folds.hides(logical_line_idx) {
                    continue;
                }
                let line_num = logical_line_idx + 1;
                let source = &source_lines[logical_line_idx];
                let previous = visual_lines.last().filter(|row| row.line_num == line_num);
                let continuation = previous.is_some();
                // Prepared units keep clusters intact. Only a bare CR can
                // give a continuation a different tab origin.
                let start_col = match previous {
                    None => {
                        additive_width = true;
                        0
                    }
                    Some(row) if additive_width && row.end == range.start => row.visual_end_col,
                    Some(_) => {
                        // A lone CR can split a prepared line without starting a
                        // new source line. Tabs then have different origins.
                        additive_width = false;
                        str_visual_width_with_tabs(
                            &value[source.start..range.start],
                            sentinel.as_ref(),
                            0,
                            text_area.tab_display_width as usize,
                        )
                    }
                };
                let columns = if additive_width {
                    range.columns
                } else {
                    str_visual_width_with_tabs(
                        &value[range.start..range.end],
                        sentinel.as_ref(),
                        start_col,
                        text_area.tab_display_width as usize,
                    )
                };
                let end_col = start_col.saturating_add(columns);
                visual_lines.push(TextAreaVisualLine {
                    line_num,
                    continuation,
                    start: range.start,
                    end: range.end,
                    visual_start_col: start_col,
                    visual_end_col: end_col,
                    starts_with_virtual_text: false,
                    ends_with_virtual_text: false,
                });
            }
        }
        max_line_width
    };

    if wrap
        && !text_area.read_only
        && !caret_adjusted
        && let Some(entry) = cache
            .as_deref()
            .and_then(|cache| cache.get_caret_adjusted_entry(&cache_key))
            .cloned()
    {
        let TextAreaVisualCacheEntry {
            mut geometry,
            lines,
            plain_source,
            adjusted_at,
            #[cfg(feature = "diff-view")]
            own_source_heights,
            ..
        } = entry;
        geometry.cursor_visual_line = cursor_visual_line_for_wrapped_lines(&lines, cursor);

        #[cfg(feature = "diff-view")]
        if cache_key.split_wrap_layout_pass == 1
            && let (Some(sync), Some(side)) =
                (&text_area.split_wrap_sync, text_area.split_wrap_side)
            && let Some(heights) = &own_source_heights
        {
            record_pass1_source_heights(sync, side, heights);
        }

        if let Some(cache) = cache {
            cache.insert_with_lines(
                cache_key,
                geometry.clone(),
                lines,
                plain_source,
                adjusted_at,
                #[cfg(feature = "diff-view")]
                own_source_heights,
            );
        }
        return geometry;
    }

    if !secondary.is_empty() {
        reserve_secondary_caret_rows(&mut visual_lines, secondary, content_width);
    }
    // allow(unused_mut): the diff-view feature gate below conditionally mutates these.
    #[allow(unused_mut)]
    let mut total_visual_lines = visual_lines.len();
    #[allow(unused_mut)]
    let mut cursor_visual_line = if wrap {
        cursor_visual_line_for_wrapped_lines(&visual_lines, cursor)
    } else {
        cursor_visual_line_for_cursor(&visual_lines, cursor)
    };

    #[cfg(feature = "diff-view")]
    if text_area.wrap
        && content_width > 0
        && let Some(peer_lines) = text_area.peer_source_lines.as_deref()
    {
        let mut own_source_heights = vec![0u16; logical_lines_count];
        for vline in &visual_lines {
            let idx = vline.line_num.saturating_sub(1);
            if idx < own_source_heights.len() {
                own_source_heights[idx] = own_source_heights[idx].saturating_add(1);
            }
        }

        let sync_side = (&text_area.split_wrap_sync, text_area.split_wrap_side);

        let padding = if let (Some(sync), Some(side)) = sync_side {
            let pass = split_wrap_layout_pass(sync);
            if pass == 1 {
                record_pass1_source_heights(sync, side, &own_source_heights);
                vec![]
            } else if pass == 2 {
                if let Some(peer_h) = peer_pass1_source_heights(sync, side) {
                    compute_split_wrap_padding_from_heights(&own_source_heights, peer_h.as_ref())
                } else {
                    let peer_sim_w = peer_simulated_content_width(sync, side, content_width as u16)
                        .unwrap_or(content_width as u16);
                    compute_split_wrap_padding(&own_source_heights, peer_lines, peer_sim_w)
                }
            } else {
                let peer_sim_w = peer_simulated_content_width(sync, side, content_width as u16)
                    .unwrap_or(content_width as u16);
                compute_split_wrap_padding(&own_source_heights, peer_lines, peer_sim_w)
            }
        } else {
            compute_split_wrap_padding(&own_source_heights, peer_lines, content_width as u16)
        };

        if padding.iter().any(|&extra| extra > 0) {
            let extra_rows = padding
                .iter()
                .map(|&v| usize::from(v))
                .fold(0usize, usize::saturating_add);
            let mut padded = Vec::with_capacity(visual_lines.len().saturating_add(extra_rows));
            let mut src = 0usize;

            for (source_idx, source) in source_lines.iter().enumerate() {
                let line_num = source_idx + 1;
                while src < visual_lines.len() && visual_lines[src].line_num == line_num {
                    padded.push(visual_lines[src].clone());
                    src = src.saturating_add(1);
                }

                let line_end = source.end;
                let extra = padding.get(source_idx).copied().unwrap_or(0);
                for _ in 0..extra {
                    padded.push(TextAreaVisualLine {
                        line_num,
                        continuation: true,
                        start: line_end,
                        end: line_end,
                        visual_start_col: 0,
                        visual_end_col: 0,
                        starts_with_virtual_text: false,
                        ends_with_virtual_text: false,
                    });
                }
            }

            if src < visual_lines.len() {
                padded.extend_from_slice(&visual_lines[src..]);
            }

            visual_lines = padded;
            total_visual_lines = visual_lines.len();
            cursor_visual_line = cursor_visual_line_for_cursor(&visual_lines, cursor);
        }
    }

    let geometry = TextAreaGeometry {
        inner_w,
        gutter_width,
        content_width,
        total_logical_lines: logical_lines_count,
        total_visual_lines: total_visual_lines.max(1),
        cursor_visual_line,
        max_line_width,
        ..TextAreaGeometry::default()
    };

    #[cfg(feature = "diff-view")]
    let mut own_source_heights_cache: Option<Arc<Vec<u16>>> = None;
    #[cfg(feature = "diff-view")]
    if text_area.wrap && content_width > 0 && text_area.peer_source_lines.is_some() {
        let mut own_source_heights = vec![0u16; logical_lines_count];
        for vline in &visual_lines {
            let idx = vline.line_num.saturating_sub(1);
            if idx < own_source_heights.len() {
                own_source_heights[idx] = own_source_heights[idx].saturating_add(1);
            }
        }
        own_source_heights_cache = Some(Arc::new(own_source_heights));
    }

    if let Some(cache) = cache {
        cache.insert_with_lines(
            cache_key,
            geometry.clone(),
            visual_lines,
            plain_source,
            caret_adjusted.then_some(cursor),
            #[cfg(feature = "diff-view")]
            own_source_heights_cache,
        );
    }

    geometry
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::ImageContent;
    use crate::core::element::Element;
    use crate::core::node::{NodeKind, NodeTree};
    use crate::layout::LayoutEngine;
    use crate::style::{Rect, Span};
    use crate::widgets::text_area::IMAGE_SENTINEL_BASE;

    /// Helper: build a minimal TextArea with specific fields for testing.
    /// Disables scrollbar so wrapped content can use the full inner width.
    fn make_textarea(value: &str, wrap: bool, line_numbers: bool) -> TextArea {
        TextArea::new(value)
            .wrap(wrap)
            .line_numbers(line_numbers)
            .scrollbar(false)
            .border(false)
    }

    /// Call calculate_text_area_visual_metrics with no cache.
    fn calc(ta: &TextArea, inner_w: u16) -> (usize, usize, usize, usize) {
        let h = hash_text(ta.value.as_ref());
        let g = calculate_text_area_visual_metrics(ta, inner_w, false, h, None);
        (
            g.total_visual_lines,
            g.cursor_visual_line,
            g.max_line_width,
            g.content_width,
        )
    }

    // ---------------------------------------------------------------
    // 1. Single-line text, no wrapping needed
    // ---------------------------------------------------------------
    #[test]
    fn single_line_no_wrap() {
        // "hello" is 5 cols wide. With inner_w=20 and no scrollbar,
        // content_width uses the full 20 columns.
        // Fits in one visual line.
        let ta = make_textarea("hello", true, false);
        let (total, cursor_vl, max_w, content_w) = calc(&ta, 20);

        assert_eq!(total, 1, "single short line => 1 visual line");
        assert_eq!(cursor_vl, 0, "cursor at 0 => visual line 0");
        assert_eq!(max_w, 5, "max line width = visual width of 'hello'");
        assert_eq!(content_w, 20, "wrapped content uses the full inner width");
    }

    // ---------------------------------------------------------------
    // 2. Wrapping at exact boundary width
    // ---------------------------------------------------------------
    #[test]
    fn wrap_at_exact_boundary() {
        // content_width = 5. Text "abcdefgh" is 8 chars wide.
        // With no whitespace break points, wraps by character:
        //   visual line 0: "abcde" (5 cols)
        //   visual line 1: "fgh" (3 cols)
        let ta = make_textarea("abcdefgh", true, false);
        let (total, _cursor_vl, max_w, content_w) = calc(&ta, 5);

        assert_eq!(content_w, 5);
        assert_eq!(total, 2, "8 chars in 5-wide => 2 visual lines");
        assert_eq!(max_w, 8, "max_line_width reflects the full logical line");
    }

    #[test]
    fn full_width_editable_line_reflows_only_caret_row() {
        let editable = make_textarea("abcde", true, false).cursor(5);
        let read_only = editable.clone().read_only(true);
        let mut cache = TextAreaVisualCache::default();

        let editable_geometry = calculate_text_area_visual_metrics(
            &editable,
            5,
            false,
            hash_text(editable.value.as_ref()),
            Some(&mut cache),
        );
        let (read_only_total, _, _, read_only_content_w) = calc(&read_only, 5);

        assert_eq!(editable_geometry.content_width, 5);
        assert_eq!(read_only_content_w, editable_geometry.content_width);
        assert_eq!(editable_geometry.total_visual_lines, 2);
        assert_eq!(editable_geometry.cursor_visual_line, 1);
        assert_eq!(
            cache
                .latest_lines()
                .expect("editable layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 4), (4, 5)]
        );
        assert_eq!(read_only_total, 1);
    }

    #[test]
    fn cursor_at_hard_break_reuses_only_rows_with_caret_space() {
        for value in [
            "abc\nx",
            "abcd\nx",
            "ab\r\nx",
            "界界\nx",
            "a\t\nx",
            "xyz",
            "abcd",
            "a\n",
            "abcdefg\nx",
            "abcdefgh\nx",
        ] {
            let hash = hash_text(value);
            let mut cache = TextAreaVisualCache::default();
            let area = make_textarea(value, true, false).cursor(0);
            calculate_text_area_visual_metrics(&area, 4, false, hash, Some(&mut cache));
            let original = cache.entries.last().unwrap().lines.clone();
            let area = area.cursor(value.find(['\n', '\r']).unwrap_or(value.len()));
            let got = calculate_text_area_visual_metrics(&area, 4, false, hash, Some(&mut cache));
            let mut cold = TextAreaVisualCache::default();
            let expected =
                calculate_text_area_visual_metrics(&area, 4, false, hash, Some(&mut cold));
            assert_eq!(
                got.cursor_visual_line, expected.cursor_visual_line,
                "{value:?}"
            );
            assert_eq!(cache.latest_lines(), cold.latest_lines(), "{value:?}");
            if value == "abc\nx" {
                assert!(Arc::ptr_eq(&original, &cache.entries.last().unwrap().lines));
            }
        }
    }

    #[test]
    fn caret_reservation_reflows_at_word_boundary() {
        let value = "really long tex";
        let ta = make_textarea(value, true, false).cursor(value.len());
        let mut cache = TextAreaVisualCache::default();

        let geometry =
            calculate_text_area_visual_metrics(&ta, 15, false, hash_text(value), Some(&mut cache));

        assert_eq!(geometry.total_visual_lines, 2);
        assert_eq!(geometry.cursor_visual_line, 1);
        assert_eq!(
            cache
                .latest_lines()
                .expect("layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 12), (12, 15)]
        );
    }

    #[test]
    fn caret_reservation_does_not_shrink_other_wrapped_rows() {
        let value = "abcdefghijklmno\nreally long tex";
        let ta = make_textarea(value, true, false).cursor(value.len());
        let mut cache = TextAreaVisualCache::default();

        calculate_text_area_visual_metrics(&ta, 15, false, hash_text(value), Some(&mut cache));

        assert_eq!(
            cache
                .latest_lines()
                .expect("layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 15), (16, 28), (28, 31)]
        );
    }

    #[test]
    fn auto_height_reserves_caret_adjusted_row_after_cursor_moves() {
        let value = "really long tex";
        let at_start = make_textarea(value, true, false)
            .width(crate::style::Length::Px(15))
            .height(crate::style::Length::Auto);
        let at_end = at_start.clone().cursor(value.len());

        assert_eq!(measure_text_area_constrained(&at_start, Some(15)).1, 2);
        assert_eq!(measure_text_area_constrained(&at_end, Some(15)).1, 2);
    }

    #[test]
    fn auto_height_keeps_space_and_word_wraps_after_cursor_only_changes() {
        for (value, cursor) in [("really long te ", 0), ("really long ted", 14)] {
            let text_area = make_textarea(value, true, false)
                .cursor(cursor)
                .width(crate::style::Length::Px(15))
                .height(crate::style::Length::Auto);

            assert_eq!(measure_text_area_constrained(&text_area, Some(15)).1, 2);
            assert_eq!(
                text_area_auto_height_for_width(&text_area, 15, false, false),
                2
            );
        }
    }

    #[test]
    fn cursor_change_invalidates_caret_dependent_visual_layout() {
        let value = "really long tex";
        let at_start = make_textarea(value, true, false);
        let at_end = at_start.clone().cursor(value.len());
        let mut cache = TextAreaVisualCache::default();

        let start_geometry = calculate_text_area_visual_metrics(
            &at_start,
            15,
            false,
            hash_text(value),
            Some(&mut cache),
        );
        let end_geometry = calculate_text_area_visual_metrics(
            &at_end,
            15,
            false,
            hash_text(value),
            Some(&mut cache),
        );

        assert_eq!(start_geometry.total_visual_lines, 1);
        assert_eq!(end_geometry.total_visual_lines, 2);
        assert_eq!(end_geometry.cursor_visual_line, 1);
    }

    #[test]
    fn overflowing_internal_separator_reuses_previous_word_break() {
        let value = "really long tex forgot \"t\"";
        let ta = make_textarea(value, true, false).cursor(value.len());
        let mut cache = TextAreaVisualCache::default();

        calculate_text_area_visual_metrics(&ta, 15, false, hash_text(value), Some(&mut cache));

        assert_eq!(
            cache
                .latest_lines()
                .expect("layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 12), (12, value.len())]
        );
    }

    #[test]
    fn separator_at_row_end_keeps_its_word_together() {
        // A ':' (or '.') that lands on the last cell of a full row used to end
        // the row there, pushing whatever followed onto a row of its own.
        let base = "aaa bbb ccc ddd eee fff";
        for (suffix, expected_second_row) in [("::", "fff::"), (": g", "fff: g"), ("..", "fff..")] {
            let value = format!("{base}{suffix}");
            let text_area = make_textarea(&value, true, false).cursor(value.len());
            let mut cache = TextAreaVisualCache::default();
            calculate_text_area_visual_metrics(
                &text_area,
                24,
                false,
                hash_text(&value),
                Some(&mut cache),
            );
            let lines = cache.latest_lines().expect("layout is cached");

            assert_eq!(lines.len(), 2, "unexpected row count for {value:?}");
            assert_eq!(&value[lines[0].start..lines[0].end], "aaa bbb ccc ddd eee ");
            assert_eq!(&value[lines[1].start..lines[1].end], expected_second_row);
        }
    }

    #[test]
    fn trailing_space_and_next_input_stay_on_caret_row() {
        for (value, expected_col) in [("really long tex ", 4), ("really long tex d", 5)] {
            let text_area = make_textarea(value, true, false).cursor(value.len());
            let mut cache = TextAreaVisualCache::default();
            let geometry = calculate_text_area_visual_metrics(
                &text_area,
                15,
                false,
                hash_text(value),
                Some(&mut cache),
            );
            let lines = cache.latest_lines().expect("layout is cached");

            assert_eq!(
                lines
                    .iter()
                    .map(|line| (line.start, line.end))
                    .collect::<Vec<_>>(),
                vec![(0, 12), (12, value.len())]
            );
            assert_eq!(geometry.cursor_visual_line, 1);
            assert_eq!(
                str_visual_width_with_tabs(
                    &value[lines[1].start..value.len()],
                    None,
                    lines[1].visual_start_col,
                    4,
                ),
                expected_col
            );
        }
    }

    #[test]
    fn exact_width_trailing_space_keeps_full_row_before_next_input() {
        for (value, expected_ranges, expected_col) in [
            ("really long te ", vec![(0, 15), (15, 15)], 0),
            ("really long te t", vec![(0, 15), (15, 16)], 1),
        ] {
            let text_area = make_textarea(value, true, false).cursor(value.len());
            let mut cache = TextAreaVisualCache::default();
            let geometry = calculate_text_area_visual_metrics(
                &text_area,
                15,
                false,
                hash_text(value),
                Some(&mut cache),
            );
            let lines = cache.latest_lines().expect("layout is cached");

            assert_eq!(
                lines
                    .iter()
                    .map(|line| (line.start, line.end))
                    .collect::<Vec<_>>(),
                expected_ranges
            );
            assert_eq!(geometry.cursor_visual_line, 1);
            assert_eq!(
                str_visual_width_with_tabs(
                    &value[lines[1].start..value.len()],
                    None,
                    lines[1].visual_start_col,
                    4,
                ),
                expected_col
            );
        }
    }

    #[test]
    fn caret_adjusted_wrap_survives_cursor_only_changes() {
        let mut cache = TextAreaVisualCache::default();
        let initial = make_textarea("really long te", true, false).cursor(14);
        calculate_text_area_visual_metrics(
            &initial,
            15,
            false,
            hash_text(initial.value.as_ref()),
            Some(&mut cache),
        );

        let spaced = make_textarea("really long te ", true, false).cursor(15);
        calculate_text_area_visual_metrics(
            &spaced,
            15,
            false,
            hash_text(spaced.value.as_ref()),
            Some(&mut cache),
        );
        assert_eq!(
            cache
                .latest_lines()
                .expect("spaced layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 15), (15, 15)]
        );

        let spaced_after_up = spaced.clone().cursor(0);
        let geometry = calculate_text_area_visual_metrics(
            &spaced_after_up,
            15,
            false,
            hash_text(spaced_after_up.value.as_ref()),
            Some(&mut cache),
        );
        assert_eq!(geometry.total_visual_lines, 2);
        assert_eq!(geometry.cursor_visual_line, 0);
        assert_eq!(
            cache
                .latest_lines()
                .expect("spaced cursor-only layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 15), (15, 15)]
        );

        let typed = make_textarea("really long ted", true, false).cursor(15);
        calculate_text_area_visual_metrics(
            &typed,
            15,
            false,
            hash_text(typed.value.as_ref()),
            Some(&mut cache),
        );
        assert_eq!(
            cache
                .latest_lines()
                .expect("typed layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 12), (12, 15)]
        );

        let typed_after_left = typed.clone().cursor(14);
        let geometry = calculate_text_area_visual_metrics(
            &typed_after_left,
            15,
            false,
            hash_text(typed_after_left.value.as_ref()),
            Some(&mut cache),
        );
        assert_eq!(geometry.total_visual_lines, 2);
        assert_eq!(geometry.cursor_visual_line, 1);
        assert_eq!(
            cache
                .latest_lines()
                .expect("typed cursor-only layout is cached")
                .iter()
                .map(|line| (line.start, line.end))
                .collect::<Vec<_>>(),
            vec![(0, 12), (12, 15)]
        );
    }

    #[test]
    fn cursor_on_wrap_boundary_tracks_continuation_visual_line_start() {
        let ta = make_textarea("abcdefgh", true, false).cursor(5);
        let (total, cursor_vl, _, content_w) = calc(&ta, 5);

        assert_eq!(content_w, 5);
        assert_eq!(total, 2);
        assert_eq!(
            cursor_vl, 1,
            "cursor at wrapped boundary belongs to the continuation row start"
        );
    }

    // ---------------------------------------------------------------
    // 3. Wrapping with CJK (double-width) characters
    // ---------------------------------------------------------------
    #[test]
    fn wrap_with_cjk_characters() {
        // Each CJK char is 2 columns wide.
        // "你好世界" = 4 chars × 2 cols = 8 visual cols.
        // content_width = 5. Each CJK still fits exactly 2 per row.
        //   visual line 0: "你好" (4 cols)
        //   visual line 1: "世界" (4 cols)
        let ta = make_textarea("你好世界", true, false);
        let (total, _, max_w, content_w) = calc(&ta, 5);

        assert_eq!(content_w, 5);
        assert_eq!(max_w, 8);
        assert_eq!(total, 2, "4 CJK chars (8 cols) in 5-wide => 2 visual lines");

        // With content_width = 6, three CJK characters fit on the first row.
        let ta2 = make_textarea("你好世界", true, false);
        let (total2, _, _, content_w2) = calc(&ta2, 6);
        assert_eq!(content_w2, 6);
        assert_eq!(
            total2, 2,
            "CJK won't split mid-char; still 2 lines at width 6"
        );
    }

    // ---------------------------------------------------------------
    // 4. Line number gutter width calculation
    // ---------------------------------------------------------------
    #[test]
    fn line_number_gutter_width() {
        // With line_numbers=true and no scrollbar, gutter eats into content_width.
        // For 1 line: digits=1, gutter_width = 1 + 2 = 3.
        // content_width = inner_w - gutter(3).
        let ta = make_textarea("hello", true, true);
        let (_, _, _, content_w) = calc(&ta, 20);
        // 1 logical line => digits = max("1".len(), 0) = 1, gutter = 3
        assert_eq!(content_w, 20 - 3, "gutter(3) subtracted");

        // 100 lines => digits = 3 ("100"), gutter = 5.
        let many_lines: String = (1..=100)
            .map(|i| format!("line {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let ta2 = make_textarea(&many_lines, false, true);
        let (_, _, _, content_w2) = calc(&ta2, 30);
        // digits = "100".len() = 3, gutter = 5
        assert_eq!(
            content_w2,
            30 - 5 - 1,
            "100 lines => 3-digit gutter (width 5)"
        );

        // min_line_number_width forces minimum digit count
        let ta3 = make_textarea("x", true, true).min_line_number_width(4);
        let (_, _, _, content_w3) = calc(&ta3, 20);
        // 1 line => digits = max(1, 4) = 4, gutter = 6
        assert_eq!(content_w3, 20 - 6, "min_line_number_width=4 => gutter=6");
    }

    #[test]
    fn gutter_gap_reduces_content_width() {
        let ta = make_textarea("hello", true, true).gutter_inset(1);
        let (_, _, _, content_w) = calc(&ta, 20);

        assert_eq!(content_w, 20 - 4, "gutter(3) + gap(1)");
    }

    // ---------------------------------------------------------------
    // 5. Empty text and single character edge cases
    // ---------------------------------------------------------------
    #[test]
    fn empty_and_single_char() {
        // Empty text always produces exactly 1 visual line with 0 max width.
        let ta_empty = make_textarea("", true, false);
        let (total, cursor_vl, max_w, _) = calc(&ta_empty, 20);
        assert_eq!(total, 1, "empty text => 1 visual line");
        assert_eq!(cursor_vl, 0);
        assert_eq!(max_w, 0);

        // Single character "x" => 1 visual line, width 1.
        let ta_one = make_textarea("x", true, false);
        let (total, _, max_w, _) = calc(&ta_one, 20);
        assert_eq!(total, 1);
        assert_eq!(max_w, 1);

        // At inner_w=1 each character occupies one row. The caret remains at
        // its configured start position, so no final continuation is needed.
        let ta_narrow = make_textarea("hello", true, false);
        let result = calc(&ta_narrow, 1);
        assert_eq!(result, (5, 0, 5, 1));
    }

    #[test]
    fn measure_constrained_percent_width_uses_available_space() {
        let ta = make_textarea("hello", false, false).width(crate::style::Length::Percent(50));

        let (w, h) = measure_text_area_constrained(&ta, Some(40));

        assert_eq!(w, 20);
        assert_eq!(h, 1);
    }

    #[test]
    fn auto_height_counts_standalone_horizontal_scrollbar_row() {
        let ta = make_textarea("123456789\nabc", false, false)
            .width(crate::style::Length::Px(5))
            .height(crate::style::Length::Auto)
            .h_scrollbar(true);

        let (w, h) = measure_text_area_constrained(&ta, Some(5));

        assert_eq!(w, 5);
        assert_eq!(h, 3);
    }

    #[test]
    fn measure_includes_gutter_gap() {
        let ta = make_textarea("x", false, true)
            .gutter_inset(1)
            .border(false);

        let (w, h) = measure_text_area(&ta);

        assert_eq!(w, 6);
        assert_eq!(h, 1);
    }

    #[test]
    fn sentinel_wrapping_uses_placeholder_width() {
        let value = format!("a{}b", IMAGE_SENTINEL_BASE);
        let ta = make_textarea(&value, true, false).images(vec![ImageContent {
            data: String::new(),
            mime: "image/png",
            filename: None,
        }]);

        let (total, _, max_w, content_w) = calc(&ta, 5);

        assert_eq!(content_w, 5);
        assert_eq!(max_w, 9);
        assert_eq!(
            total, 3,
            "image sentinel placeholder width participates in wrapping"
        );
    }

    #[test]
    fn inline_virtual_text_participates_in_wrapping_without_widening_measurement() {
        let plain = make_textarea("ab", true, false);
        let hinted = make_textarea("ab", true, false).virtual_text(
            super::super::TextAreaVirtualText::inline(1, vec![Span::new("<<<")]),
        );

        assert_eq!(measure_text_area(&plain), measure_text_area(&hinted));

        let hash = hash_text(hinted.value.as_ref());
        let mut cache = TextAreaVisualCache::default();
        let geometry =
            calculate_text_area_visual_metrics(&hinted, 4, false, hash, Some(&mut cache));
        let lines = cache.latest_lines().expect("visual lines should be cached");

        assert_eq!(geometry.content_width, 4);
        assert_eq!(geometry.max_line_width, 5);
        assert_eq!(geometry.total_visual_lines, 2);
        assert_eq!(lines[0].start, 0);
        assert_eq!(lines[0].end, 1);
        assert!(lines[0].ends_with_virtual_text);
        assert_eq!(lines[1].start, 1);
        assert_eq!(lines[1].end, 2);
    }

    #[test]
    fn virtual_text_hash_invalidates_visual_cache() {
        let short = make_textarea("ab", true, false).cursor(2).virtual_text(
            super::super::TextAreaVirtualText::inline(1, vec![Span::new("<")]),
        );
        let long = make_textarea("ab", true, false).cursor(2).virtual_text(
            super::super::TextAreaVirtualText::inline(1, vec![Span::new("<<<")]),
        );
        let hash = hash_text(short.value.as_ref());
        let mut cache = TextAreaVisualCache::default();

        let short_geo =
            calculate_text_area_visual_metrics(&short, 5, false, hash, Some(&mut cache));
        let long_geo = calculate_text_area_visual_metrics(&long, 5, false, hash, Some(&mut cache));

        assert_eq!(short_geo.total_visual_lines, 1);
        assert_eq!(long_geo.total_visual_lines, 2);
        assert_eq!(cache.entries.len(), 2);
    }

    #[test]
    fn tab_stop_invalidates_visual_cache() {
        let narrow_tab = make_textarea("a\tb", true, false).tab_display_width(2);
        let wide_tab = make_textarea("a\tb", true, false).tab_display_width(8);
        let hash = hash_text(narrow_tab.value.as_ref());
        let mut cache = TextAreaVisualCache::default();

        let narrow_geo =
            calculate_text_area_visual_metrics(&narrow_tab, 5, false, hash, Some(&mut cache));
        let wide_geo =
            calculate_text_area_visual_metrics(&wide_tab, 5, false, hash, Some(&mut cache));

        assert_eq!(narrow_geo.total_visual_lines, 1);
        assert!(wide_geo.total_visual_lines > 1);
        assert_eq!(cache.entries.len(), 2);
    }

    #[test]
    fn cursor_metrics_keep_buffer_position_but_rect_uses_inline_virtual_width() {
        let root: Element = make_textarea("ab", false, false)
            .width(crate::style::Length::Px(10))
            .height(crate::style::Length::Px(1))
            .cursor(2)
            .virtual_text(super::super::TextAreaVirtualText::inline(
                1,
                vec![Span::new("xxx")],
            ))
            .into();
        let mut tree = NodeTree::new();
        LayoutEngine::reconcile_with_focus(
            &mut tree,
            &root,
            Rect {
                x: 0,
                y: 0,
                w: 10,
                h: 1,
            },
            None,
        );

        let node = tree.node(tree.root);
        let NodeKind::TextArea(text_area) = &node.kind else {
            panic!("expected TextArea root");
        };
        let metrics = text_area.metrics(node.rect);
        let cursor = metrics.cursor.expect("cursor should be visible");

        assert_eq!(cursor.byte_offset, 2);
        assert_eq!(cursor.position.column, 2);
        assert_eq!(cursor.rect.x, 5);
    }

    #[test]
    fn wrapped_edits_reflow_only_changed_lines_at_both_scrollbar_widths() {
        let original = (0..4096)
            .map(|i| format!("列{i}\t👩‍💻 e\u{301} and words here\r\n"))
            .collect::<String>();
        let split = original.replace("列2048", "a much longer line than all the others here\n短");
        let joined = split.replace("a much longer line than all the others here\n短", "β");
        let mut warm = TextAreaVisualCache::default();
        for (text, tabs, expected) in [
            (&original, 4, 4097),
            (&split, 4, 2),
            (&joined, 4, 1),
            (&joined, 8, 4097),
        ] {
            let cursor = text.find("列2049").unwrap();
            let area = make_textarea(text, true, true)
                .scrollbar(true)
                .cursor(cursor)
                .anchor(Some(cursor + '列'.len_utf8()))
                .tab_display_width(tabs);
            for over_border in [true, false] {
                let mut cold = TextAreaVisualCache::default();
                let layout = |cache: &mut TextAreaVisualCache| {
                    calculate_text_area_visual_metrics(
                        &area,
                        19,
                        over_border,
                        hash_text(text),
                        Some(cache),
                    )
                };
                let before = warm.wrapped_line_measurements;
                let actual = layout(&mut warm);
                let reference = layout(&mut cold);
                assert_eq!(warm.wrapped_line_measurements - before, expected);
                assert_eq!(warm.latest_lines(), cold.latest_lines());
                assert_eq!(actual.max_line_width, reference.max_line_width);
                assert_eq!(actual.cursor_visual_line, reference.cursor_visual_line);
                assert_eq!(actual.total_visual_lines, reference.total_visual_lines);
            }
        }
    }

    #[test]
    fn wrapped_revisions_match_cold_after_caret_moves_and_line_break_edits() {
        for width in 1..=8 {
            let mut warm = TextAreaVisualCache::default();
            for (text, cursor) in [
                ("abcd\n列\n", 4),
                ("abcd\n列X\n", 0),
                ("abcd\n列\n", 0),
                ("abcd\n列\r\n", 8),
                ("abcd\n列\r\n👩‍💻", 0),
                ("abcd\n列\r\n👩‍💻\n", 21),
                ("abcd\n列\r\n👩‍💻\ne\u{301}\t", 4),
                ("abcd\n列\rX\n", 4),
                ("abcd\n列\n  \n", 11),
                ("\n\n", 2),
            ] {
                assert!(text.is_char_boundary(cursor));
                let area = make_textarea(text, true, false).cursor(cursor);
                let mut cold = TextAreaVisualCache::default();
                let layout = |cache: &mut TextAreaVisualCache| {
                    calculate_text_area_visual_metrics(
                        &area,
                        width,
                        false,
                        hash_text(text),
                        Some(cache),
                    )
                };
                let actual = layout(&mut warm);
                let reference = layout(&mut cold);
                assert_eq!(
                    warm.latest_lines(),
                    cold.latest_lines(),
                    "{text:?} at {width}"
                );
                assert_eq!(actual.max_line_width, reference.max_line_width);
                assert_eq!(actual.cursor_visual_line, reference.cursor_visual_line);
            }
        }
    }

    #[test]
    fn wrapped_grapheme_and_following_tab_share_display_columns_with_hit_testing() {
        use crate::utils::text::byte_at_col_sentinel_tabs_virtual;
        let line = "👩‍💻\te\u{301}";
        let mut cache = TextAreaVisualCache::default();
        for value in ["prefix\nchanged", "prefix\n👩‍💻\te\u{301}"] {
            let area = make_textarea(value, true, false).tab_display_width(4);
            calculate_text_area_visual_metrics(&area, 2, false, hash_text(value), Some(&mut cache));
        }
        let value = format!("prefix\n{line}");
        let rows: Vec<_> = cache
            .latest_lines()
            .unwrap()
            .iter()
            .filter(|row| row.line_num == 2)
            .map(|row| {
                (
                    &value[row.start..row.end],
                    row.visual_start_col,
                    row.visual_end_col,
                )
            })
            .collect();
        assert_eq!(rows, [("👩‍💻", 0, 2), ("\t", 2, 4), ("e\u{301}", 4, 5)]);
        for (col, byte) in [(1, 0), (2, "👩‍💻".len()), (4, "👩‍💻\t".len()), (5, line.len())]
        {
            assert_eq!(
                byte_at_col_sentinel_tabs_virtual(line, col, None, 4, &[]),
                byte
            );
        }
        let area = make_textarea("👩‍💻", true, false).cursor("👩‍💻".len());
        assert_eq!(calc(&area, 2), (2, 1, 2, 2));
    }

    #[test]
    fn code_edits_only_remeasure_changed_lines_and_match_a_fresh_layout() {
        let original = (0..4096)
            .map(|n| format!("列{n}\t= {n};\r\n"))
            .collect::<String>();
        let inserted =
            original.replace("列2048\t= 2048;", "😀\tnew\nlongest line in this document");
        let removed = inserted.replace("😀\tnew\nlongest line in this document", "👩‍💻");
        let mut warm = TextAreaVisualCache::default();
        for (text, tabs, expected) in [
            (&original, 4, 4097),
            (&inserted, 4, 2),
            (&removed, 4, 1),
            (&removed, 8, 4097),
        ] {
            let cursor = text.find("列2049").unwrap();
            let area = TextArea::new(text.as_str())
                .preset(crate::TextAreaPreset::Code)
                .cursor(cursor)
                .tab_display_width(tabs);
            let mut cold = TextAreaVisualCache::default();
            let layout = |cache: &mut TextAreaVisualCache| {
                calculate_text_area_visual_metrics(&area, 24, false, hash_text(text), Some(cache))
            };
            let before = warm.unwrapped_width_measurements;
            let actual = layout(&mut warm);
            let reference = layout(&mut cold);
            assert_eq!(warm.unwrapped_width_measurements - before, expected);
            assert_eq!(warm.latest_lines(), cold.latest_lines());
            assert_eq!(actual.max_line_width, reference.max_line_width);
            assert_eq!(actual.cursor_visual_line, reference.cursor_visual_line);
            assert_eq!(actual.total_visual_lines, reference.total_visual_lines);
        }
    }

    #[test]
    fn unwrapped_scroll_range_counts_a_joined_emoji_once() {
        let area = make_textarea("👩‍💻", false, false);
        let (_, _, max_width, content_width) = calc(&area, 3);
        assert_eq!(content_width, 2);
        assert_eq!(max_width, 2);
    }

    #[test]
    fn prepared_text_cache_reused_across_width_changes() {
        let ta = make_textarea("hello world", true, false);
        let hash = hash_text(ta.value.as_ref());
        let mut cache = TextAreaVisualCache::default();

        let _ = calculate_text_area_visual_metrics(&ta, 10, false, hash, Some(&mut cache));
        assert_eq!(cache.prepared_entries.len(), 1);
        let first_prepared = cache.prepared_entries[0].prepared.clone();

        let _ = calculate_text_area_visual_metrics(&ta, 16, false, hash, Some(&mut cache));
        assert_eq!(cache.prepared_entries.len(), 1);
        assert!(Arc::ptr_eq(
            &first_prepared,
            &cache.prepared_entries[0].prepared
        ));
        assert_eq!(
            cache.entries.len(),
            2,
            "visual layout cache keys still vary by width"
        );
    }
}
