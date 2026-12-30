//! Shared text utilities for editing logic.

use std::borrow::Cow;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::style::{Span, Style};
use std::ops::Range;
use std::sync::Arc;

/// Private-use code points: where icon fonts such as Nerd Font keep their symbols.
pub(crate) const fn is_private_use(ch: char) -> bool {
    matches!(
        ch,
        '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{FFFFD}' | '\u{100000}'..='\u{10FFFD}'
    )
}

/// Custom sentinel range: base codepoint, end exclusive, display widths, labels.
type CustomSentinelTuple = (u32, u32, Vec<usize>, Vec<Arc<str>>);

/// Snapshot of a text widget's value, cursor, and selection anchor.
///
/// Used for both the last reconciled prop state and the last state reported
/// through `on_change` so uncontrolled cursor/selection preservation can
/// distinguish accepted edits, rejected edits, cursor-only moves, and external
/// value replacements.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReportedTextState {
    pub(crate) value: Arc<str>,
    pub(crate) cursor: usize,
    pub(crate) anchor: Option<usize>,
}

/// Uncontrolled cursor/selection tracking across renders for `Input` and `TextArea`.
///
/// `reconciled` holds the last reconciled prop value paired with the latest
/// cursor/anchor valid for that value. It is kept separate from live node
/// mutations (such as `sync_text_area_node_from_editor` on paste/clipboard
/// edits) so a rejected `on_change` edit restores the pre-edit cursor and
/// selection instead of looking like an external value replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UncontrolledTextState {
    pub(crate) reconciled: ReportedTextState,
    pub(crate) last_reported: Option<ReportedTextState>,
}

impl UncontrolledTextState {
    pub(crate) fn reconciled(value: Arc<str>, cursor: usize, anchor: Option<usize>) -> Self {
        Self {
            reconciled: ReportedTextState {
                value,
                cursor,
                anchor,
            },
            last_reported: None,
        }
    }

    /// Record a state reported through `on_change`.
    ///
    /// When `value` still matches the last reconciled prop value (a cursor-only
    /// move via arrows, clicks, drags, or selection clear), update the baseline
    /// cursor/anchor too so a subsequent rejected edit before the next render
    /// preserves the moved cursor/selection.
    pub(crate) fn record_reported(
        &mut self,
        value: Arc<str>,
        cursor: usize,
        anchor: Option<usize>,
    ) {
        if value.as_ref() == self.reconciled.value.as_ref() {
            self.reconciled.cursor = cursor;
            self.reconciled.anchor = anchor;
        }
        self.last_reported = Some(ReportedTextState {
            value,
            cursor,
            anchor,
        });
    }

    /// Update the baseline cursor/anchor for a local cursor/selection-only
    /// change that did not alter the reconciled text value (e.g. live drag,
    /// selection clear without `on_change`, or Vim yank clearing visual
    /// selection).
    pub(crate) fn update_reconciled_cursor(
        &mut self,
        current_value: &str,
        cursor: usize,
        anchor: Option<usize>,
    ) {
        if current_value == self.reconciled.value.as_ref() {
            self.reconciled.cursor = cursor;
            self.reconciled.anchor = anchor;
        }
    }
}

/// Resolve the effective `(cursor, anchor)` for `Input` and `TextArea`.
///
/// When `cursor_controlled` is `true` (`.cursor(..)`, `.anchor(..)`, or
/// `.bind(..)` was called), the caller-supplied values win directly.
/// Otherwise, if an existing node is being reconciled:
/// - matching `last_reported.value` keeps the reported cursor and anchor,
/// - matching `reconciled.value` keeps the last reconciled cursor and anchor
///   (including when an `on_change` edit was rejected),
/// - any other value change is an external replacement and moves the cursor to
///   the end of `value` with no selection.
pub(crate) fn resolve_uncontrolled_cursor_and_anchor(
    value: &str,
    widget_cursor: usize,
    widget_anchor: Option<usize>,
    cursor_controlled: bool,
    prev: Option<&UncontrolledTextState>,
) -> (usize, Option<usize>) {
    if cursor_controlled {
        let cursor = clamp_cursor(value, widget_cursor);
        let anchor = widget_anchor.map(|a| clamp_cursor(value, a));
        return (cursor, anchor);
    }

    let Some(prev) = prev else {
        let cursor = clamp_cursor(value, widget_cursor);
        let anchor = widget_anchor.map(|a| clamp_cursor(value, a));
        return (cursor, anchor);
    };

    if let Some(reported) = prev.last_reported.as_ref()
        && reported.value.as_ref() == value
    {
        let cursor = clamp_cursor(value, reported.cursor);
        let anchor = reported.anchor.map(|a| clamp_cursor(value, a));
        return (cursor, anchor);
    }

    if prev.reconciled.value.as_ref() == value {
        let cursor = clamp_cursor(value, prev.reconciled.cursor);
        let anchor = prev.reconciled.anchor.map(|a| clamp_cursor(value, a));
        return (cursor, anchor);
    }

    (value.len(), None)
}

/// Combined sentinel metadata for inline placeholder expansion.
///
/// Covers two independent PUA ranges:
/// - **image** sentinels at `U+E000+` - uniform placeholder width (e.g. `"[Image]"`).
/// - **custom** sentinels at `U+F000+` - per-entry label and width.
///
/// Use [`SentinelInfo::width_of`] in hot-path character-width code.
#[derive(Clone, Debug, Default)]
pub(crate) struct SentinelInfo {
    /// `Some((base, end_exclusive, uniform_width))` when image sentinels are active.
    pub image: Option<(u32, u32, usize)>,
    /// `Some((base, end_exclusive, widths, labels))` when custom sentinels are active.
    /// `widths[i]` is the display width of `labels[i]`.
    pub custom: Option<CustomSentinelTuple>,
}

impl SentinelInfo {
    /// Return the display width of `ch` if it is a sentinel character, else `None`.
    #[inline]
    pub fn width_of(&self, ch: char) -> Option<usize> {
        let cp = ch as u32;
        if let Some((base, end, w)) = self.image
            && cp >= base
            && cp < end
        {
            return Some(w);
        }
        if let Some((base, end, ref widths, _)) = self.custom
            && cp >= base
            && cp < end
        {
            let idx = (cp - base) as usize;
            return Some(widths.get(idx).copied().unwrap_or(0));
        }
        None
    }

    /// Return `true` if `ch` is any sentinel character in this info.
    #[inline]
    pub fn is_sentinel(&self, ch: char) -> bool {
        self.width_of(ch).is_some()
    }
}

#[inline]
pub(crate) fn is_wrap_break(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '/' | '|' | '-' | '_' | '.' | ':')
}

/// Returns the visual width of a character, accounting for sentinel placeholders.
pub(crate) fn char_visual_width(ch: char, sentinel: Option<&SentinelInfo>) -> usize {
    // `UnicodeWidthChar::width` already reports `None` for control characters, so this
    // is a no-op guard kept to state the invariant explicitly: control characters
    // occupy no columns. The paint side must agree, and does, by skipping them in
    // `renderers::text::render_lipan_line_clipped`; when only one side skipped them,
    // escape payload bytes were drawn into a zero-column budget.
    if ch.is_control() {
        return 0;
    }
    if let Some(si) = sentinel
        && let Some(w) = si.width_of(ch)
    {
        return w;
    }
    UnicodeWidthChar::width(ch).unwrap_or(0)
}

/// Returns the visual width of a string, accounting for sentinel placeholders.
pub(crate) fn str_visual_width(s: &str, sentinel: Option<&SentinelInfo>) -> usize {
    match sentinel {
        None => crate::utils::spans::display_width(s),
        Some(si) => s.chars().map(|ch| char_visual_width(ch, Some(si))).sum(),
    }
}

/// Keep wrap, hit testing and tab expansion on the same display units.
/// Sentinel placeholders are addressed by scalar, even next to combining marks.
pub(crate) fn display_units<'a>(
    text: &'a str,
    sentinel: Option<&SentinelInfo>,
) -> impl Iterator<Item = (usize, &'a str, usize)> {
    let mut clusters =
        (sentinel.is_none() && !text.is_ascii()).then(|| text.grapheme_indices(true));
    let mut chars = text.char_indices();
    std::iter::from_fn(move || {
        if let Some(clusters) = &mut clusters {
            let (i, glyph) = clusters.next()?;
            Some((i, glyph, crate::utils::spans::grapheme_width(glyph)))
        } else {
            let (i, ch) = chars.next()?;
            Some((
                i,
                &text[i..i + ch.len_utf8()],
                char_visual_width(ch, sentinel),
            ))
        }
    })
}

/// Returns the visual width of `s`, treating `\t` as advancing to the next
/// `tab_stop` boundary starting from `start_col`.
///
/// When `tab_stop == 0`, tabs contribute their unicode-width value (i.e. 0).
pub(crate) fn str_visual_width_with_tabs(
    s: &str,
    sentinel: Option<&SentinelInfo>,
    start_col: usize,
    tab_stop: usize,
) -> usize {
    if tab_stop == 0 || !s.contains('\t') {
        return str_visual_width(s, sentinel);
    }
    let mut col = start_col;
    for (_, unit, width) in display_units(s, sentinel) {
        col += if unit == "\t" {
            tab_stop - (col % tab_stop)
        } else {
            width
        };
    }
    col - start_col
}

/// A zero-byte visual insertion on a logical line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct VirtualTextInsertion {
    /// Byte offset relative to the start of the logical line.
    pub(crate) anchor: usize,
    /// Visual width in terminal columns.
    pub(crate) width: usize,
    /// Ordering among virtual segments sharing an anchor.
    pub(crate) priority: u16,
    /// Stable source order tie-breaker.
    pub(crate) order: usize,
}

/// Visual width of `prefix` plus every inline virtual insertion anchored inside it.
///
/// Insertions at `prefix.len()` are included, so a cursor at the anchor renders
/// after the inserted virtual text while the real byte at that anchor remains
/// inert for editing and selection.
pub(crate) fn visual_col_with_virtual(
    prefix: &str,
    line_start_col: usize,
    tab_stop: usize,
    sentinel: Option<&SentinelInfo>,
    insertions: &[VirtualTextInsertion],
) -> usize {
    let buffer_width = str_visual_width_with_tabs(prefix, sentinel, line_start_col, tab_stop);
    let prefix_len = prefix.len();
    let virtual_width = insertions
        .iter()
        .take_while(|insertion| insertion.anchor <= prefix_len)
        .map(|insertion| insertion.width)
        .fold(0usize, usize::saturating_add);
    buffer_width.saturating_add(virtual_width)
}

/// Expand `\t` characters in `s` into spaces, aligning each tab to the next
/// `tab_stop` boundary starting from `start_col`.
///
/// Returns the original string unmodified when `tab_stop == 0` or no tabs are
/// present. Other characters (including sentinels) are passed through as-is.
pub(crate) fn expand_tabs<'a>(s: &'a str, start_col: usize, tab_stop: usize) -> Cow<'a, str> {
    if tab_stop == 0 || !s.contains('\t') {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len());
    let mut col = start_col;
    for (_, unit, width) in display_units(s, None) {
        if unit == "\t" {
            let w = tab_stop - (col % tab_stop);
            for _ in 0..w {
                out.push(' ');
            }
            col += w;
        } else {
            out.push_str(unit);
            col += width;
        }
    }
    Cow::Owned(out)
}

/// Drop the blank lines at the start and end of copied text, keeping those in between.
///
/// A line is blank when it holds only whitespace, and a line ends at `\n` or `\r\n`. Terminal
/// copies use this: a drag past the end of the output selects the empty rows below it, and a
/// trailing line break pasted into a shell runs the command. Text of only blank lines becomes
/// empty, so there is nothing to copy.
///
/// ```
/// use tui_lipan::utils::trim_blank_edge_lines;
///
/// assert_eq!(trim_blank_edge_lines("\n  \nfoo\n\nbar\n\n"), "foo\n\nbar");
/// assert_eq!(trim_blank_edge_lines("\n\n"), "");
/// ```
pub fn trim_blank_edge_lines(text: &str) -> &str {
    let blank = |line: &str| line.trim().is_empty();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        if !blank(line) {
            break;
        }
        start += line.len();
    }
    let mut end = text.len();
    while end > start {
        let line_start = text[start..end]
            .rfind('\n')
            .map_or(start, |nl| start + nl + 1);
        if !blank(&text[line_start..end]) {
            break;
        }
        // Drop the blank line and the break before it, `\n` or `\r\n`.
        end = line_start.saturating_sub(1).max(start);
        if end > start && text.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
    }
    &text[start..end]
}

/// Remove control characters for a paint path without allocating for normal
/// display text. This intentionally does not parse escape sequences; callers
/// that need terminal escape removal should use [`crate::utils::sanitize`].
pub(crate) fn strip_controls<'a>(s: &'a str) -> Cow<'a, str> {
    if !s.chars().any(char::is_control) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(s.chars().filter(|ch| !ch.is_control()).collect())
}

/// Replace sentinel characters in `text` with human-readable text.
///
/// - Image sentinels (`U+E000+`) are replaced using `image_placeholder` (supports `X` substitution).
/// - Custom sentinels (`U+F000+`) are replaced with their per-entry labels from `sentinel.custom`.
///
/// Returns the original text unmodified when `sentinel` is `None` or contains no sentinel chars.
pub(crate) fn replace_sentinels<'a>(
    text: &'a str,
    sentinel: Option<&SentinelInfo>,
    image_placeholder: &str,
) -> Cow<'a, str> {
    let Some(si) = sentinel else {
        return Cow::Borrowed(text);
    };
    let has_any = text.chars().any(|c| si.is_sentinel(c));
    if !has_any {
        return Cow::Borrowed(text);
    }
    let mut result = String::with_capacity(text.len());
    for ch in text.chars() {
        let cp = ch as u32;
        if let Some((base, end, _, ref labels)) = si.custom
            && cp >= base
            && cp < end
        {
            let idx = (cp - base) as usize;
            if let Some(label) = labels.get(idx) {
                result.push_str(label);
                continue;
            }
            // fallback: skip
        } else if let Some((base, end, _)) = si.image
            && cp >= base
            && cp < end
        {
            let index = (cp - base) as usize + 1;
            if image_placeholder.contains('X') {
                result.push_str(&image_placeholder.replace('X', index.to_string().as_str()));
            } else {
                result.push_str(image_placeholder);
            }
            continue;
        }
        result.push(ch);
    }
    Cow::Owned(result)
}

/// Check if a character is a word character (alphanumeric or underscore).
pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Find the byte position at the start of the previous character.
pub(crate) fn prev_char_boundary(text: &str, cursor: usize) -> usize {
    match cursor.min(text.len()) {
        0 => 0,
        pos => text.floor_char_boundary(pos - 1),
    }
}

/// Find the byte position at the start of the next character.
pub(crate) fn next_char_boundary(text: &str, cursor: usize) -> usize {
    let cursor = clamp_cursor(text, cursor);
    if cursor >= text.len() {
        return text.len();
    }
    let c = text[cursor..]
        .chars()
        .next()
        .expect("cursor < text.len() is checked above; slice is non-empty");
    cursor + c.len_utf8()
}

/// Get the character at the given byte index.
pub(crate) fn char_at(text: &str, idx: usize) -> char {
    text[idx..]
        .chars()
        .next()
        .expect("caller must pass a valid UTF-8 char boundary")
}

/// Find the byte position at the start of the previous word.
pub(crate) fn word_boundary_left(text: &str, cursor: usize) -> usize {
    let mut cur = cursor;

    // Skip whitespace.
    while cur > 0 {
        let prev = prev_char_boundary(text, cur);
        let c = char_at(text, prev);
        if !c.is_whitespace() {
            break;
        }
        cur = prev;
    }

    // Skip word characters.
    let mut moved_word = false;
    while cur > 0 {
        let prev = prev_char_boundary(text, cur);
        let c = char_at(text, prev);
        if is_word_char(c) {
            moved_word = true;
            cur = prev;
        } else {
            break;
        }
    }

    // If we didn't traverse a word, skip a punctuation run.
    if !moved_word {
        while cur > 0 {
            let prev = prev_char_boundary(text, cur);
            let c = char_at(text, prev);
            if c.is_whitespace() {
                break;
            }
            cur = prev;
        }
    }

    cur
}

/// Find the byte position at the end of the next word.
pub(crate) fn word_boundary_right(text: &str, cursor: usize) -> usize {
    let mut cur = cursor;
    let len = text.len();

    // Skip whitespace.
    while cur < len {
        let c = char_at(text, cur);
        if !c.is_whitespace() {
            break;
        }
        cur = next_char_boundary(text, cur);
    }

    // Skip word characters.
    let start = cur;
    while cur < len {
        let c = char_at(text, cur);
        if is_word_char(c) {
            cur = next_char_boundary(text, cur);
        } else {
            break;
        }
    }

    // If we didn't traverse a word, skip a punctuation run.
    if cur == start {
        while cur < len {
            let c = char_at(text, cur);
            if c.is_whitespace() {
                break;
            }
            cur = next_char_boundary(text, cur);
        }
    }

    cur
}

/// Calculates the byte offset of a column in a single line.
pub(crate) fn byte_at_col(line: &str, col: usize) -> usize {
    byte_at_col_sentinel(line, col, None)
}

/// Like [`byte_at_col`] but accounts for sentinel placeholder expansion.
pub(crate) fn byte_at_col_sentinel(
    line: &str,
    col: usize,
    sentinel: Option<&SentinelInfo>,
) -> usize {
    byte_at_col_sentinel_tabs(line, col, sentinel, 0)
}

/// Like [`byte_at_col_sentinel`] but treats `\t` as advancing to the next
/// `tab_stop` column (measured from the start of `line`).
pub(crate) fn byte_at_col_sentinel_tabs(
    line: &str,
    col: usize,
    sentinel: Option<&SentinelInfo>,
    tab_stop: usize,
) -> usize {
    if col == 0 {
        return 0;
    }

    let mut w = 0usize;
    for (i, unit, width) in display_units(line, sentinel) {
        let cw = if unit == "\t" && tab_stop > 0 {
            tab_stop - (w % tab_stop)
        } else {
            width
        };
        if w.saturating_add(cw) > col {
            return i;
        }
        w = w.saturating_add(cw);
    }
    line.len()
}

/// Like [`byte_at_col_sentinel_tabs`] but subtracts zero-byte virtual insertions.
/// A column that lands inside a virtual segment maps to that segment's anchor.
pub(crate) fn byte_at_col_sentinel_tabs_virtual(
    line: &str,
    col: usize,
    sentinel: Option<&SentinelInfo>,
    tab_stop: usize,
    insertions: &[VirtualTextInsertion],
) -> usize {
    fn consume_insertions_at(
        line_len: usize,
        insertions: &[VirtualTextInsertion],
        insertion_idx: &mut usize,
        anchor: usize,
        col: usize,
        visual_col: &mut usize,
    ) -> Option<usize> {
        while let Some(insertion) = insertions.get(*insertion_idx) {
            if insertion.anchor != anchor {
                break;
            }
            let end = visual_col.saturating_add(insertion.width);
            if col < end {
                return Some(anchor.min(line_len));
            }
            *visual_col = end;
            *insertion_idx = (*insertion_idx).saturating_add(1);
        }
        None
    }

    let mut insertion_idx = 0usize;
    let mut visual_col = 0usize;

    if let Some(anchor) = consume_insertions_at(
        line.len(),
        insertions,
        &mut insertion_idx,
        0,
        col,
        &mut visual_col,
    ) {
        return anchor;
    }
    if col == 0 {
        return 0;
    }

    for (i, unit, width) in display_units(line, sentinel) {
        while let Some(insertion) = insertions.get(insertion_idx) {
            if insertion.anchor < i {
                insertion_idx = insertion_idx.saturating_add(1);
            } else {
                break;
            }
        }
        if let Some(anchor) = consume_insertions_at(
            line.len(),
            insertions,
            &mut insertion_idx,
            i,
            col,
            &mut visual_col,
        ) {
            return anchor;
        }
        let cw = if unit == "\t" && tab_stop > 0 {
            tab_stop - (visual_col % tab_stop)
        } else {
            width
        };
        if visual_col.saturating_add(cw) > col {
            return i;
        }
        visual_col = visual_col.saturating_add(cw);
    }

    while let Some(insertion) = insertions.get(insertion_idx) {
        if insertion.anchor > line.len() {
            break;
        }
        let end = visual_col.saturating_add(insertion.width);
        if col < end {
            return insertion.anchor.min(line.len());
        }
        visual_col = end;
        insertion_idx = insertion_idx.saturating_add(1);
    }

    line.len()
}

pub(crate) fn clamp_cursor(line: &str, cursor: usize) -> usize {
    line.floor_char_boundary(cursor)
}

pub(crate) fn end_at_width(line: &str, start: usize, width: usize) -> usize {
    end_at_width_sentinel(line, start, width, None)
}

/// Like [`end_at_width`] but accounts for sentinel placeholder expansion.
pub(crate) fn end_at_width_sentinel(
    line: &str,
    start: usize,
    width: usize,
    sentinel: Option<&SentinelInfo>,
) -> usize {
    end_at_width_sentinel_tabs(line, start, width, sentinel, 0, 0)
}

/// Like [`end_at_width_sentinel`] but treats `\t` as advancing to the next
/// `tab_stop` column from `start_col`.
pub(crate) fn end_at_width_sentinel_tabs(
    line: &str,
    start: usize,
    width: usize,
    sentinel: Option<&SentinelInfo>,
    start_col: usize,
    tab_stop: usize,
) -> usize {
    if width == 0 || start >= line.len() {
        return start.min(line.len());
    }

    let mut w = 0usize;
    let mut col = start_col;
    let mut end = start;

    for (i, unit, unit_width) in display_units(&line[start..], sentinel) {
        let cw = if unit == "\t" && tab_stop > 0 {
            tab_stop - (col % tab_stop)
        } else {
            unit_width
        };
        if w.saturating_add(cw) > width {
            break;
        }
        w = w.saturating_add(cw);
        col = col.saturating_add(cw);
        end = start + i + unit.len();
    }

    end
}

/// Truncate `line` to `width` cells, replacing the omitted tail with an ellipsis.
pub(crate) fn truncate_end_with_ellipsis<'a>(line: &'a str, width: usize) -> Cow<'a, str> {
    let shape = truncate_end_shape(line, width);
    if !shape.ellipsis {
        return Cow::Borrowed(&line[..shape.prefix_end]);
    }

    let mut out = String::with_capacity(shape.prefix_end.saturating_add('…'.len_utf8()));
    out.push_str(&line[..shape.prefix_end]);
    out.push('…');
    Cow::Owned(out)
}

struct TruncatedEndShape {
    prefix_end: usize,
    ellipsis: bool,
}

fn truncate_end_shape(line: &str, width: usize) -> TruncatedEndShape {
    if width == 0 {
        return TruncatedEndShape {
            prefix_end: 0,
            ellipsis: false,
        };
    }

    let line_width = UnicodeWidthStr::width(line);
    if line_width <= width {
        return TruncatedEndShape {
            prefix_end: line.len(),
            ellipsis: false,
        };
    }

    let ellipsis_width = UnicodeWidthChar::width('…').unwrap_or(1).max(1);
    if width <= ellipsis_width {
        return TruncatedEndShape {
            prefix_end: 0,
            ellipsis: true,
        };
    }

    let prefix_end = end_at_width(line, 0, width.saturating_sub(ellipsis_width));
    TruncatedEndShape {
        prefix_end,
        ellipsis: true,
    }
}

/// The same slice of an Input's display line drives paint, caret placement and picking.
pub(crate) struct InputViewport<'a> {
    source: &'a str,
    pub line: Cow<'a, str>,
    pub visible: Range<usize>,
    pub selection: Option<Range<usize>>,
    pub cursor_x: u16,
    pub left_ellipsis: bool,
    pub right_ellipsis: bool,
}

impl<'a> InputViewport<'a> {
    pub fn new(
        value: &'a str,
        cursor: usize,
        anchor: Option<usize>,
        width: u16,
        focused: bool,
        truncate_head: bool,
        mask: Option<char>,
    ) -> Self {
        let source = value.lines().next().unwrap_or("");
        let mut line = Cow::Borrowed(source);
        let mut cursor = clamp_cursor(source, cursor);
        let mut anchor = anchor.map(|a| clamp_cursor(source, a));
        if let Some(mask) = mask {
            let mut masked = String::with_capacity(source.len());
            let mut masked_cursor = 0;
            let mut masked_anchor = anchor.map(|_| 0);
            for (byte, _) in source.char_indices() {
                masked.push(mask);
                if byte < cursor {
                    masked_cursor = masked.len();
                }
                if anchor.is_some_and(|a| byte < a) {
                    masked_anchor = Some(masked.len());
                }
            }
            cursor = masked_cursor;
            anchor = masked_anchor;
            line = Cow::Owned(masked);
        }
        let selection = anchor
            .filter(|&a| a != cursor)
            .map(|a| a.min(cursor)..a.max(cursor));
        // A field without focus stays pinned to its tail (head in very narrow fields).
        // Moving the selection endpoint must not scroll it under the pointer.
        let view_cursor = if focused {
            cursor
        } else if width <= 2 {
            0
        } else {
            line.len()
        };
        let (mut start, mut end, mut cursor_x) = viewport(&line, view_cursor, width);
        let left_ellipsis = truncate_head && width > 2 && start > 0;
        let right_ellipsis = truncate_head && width > 2 && end < line.len();
        if left_ellipsis || right_ellipsis {
            let text_width = width - u16::from(left_ellipsis) - u16::from(right_ellipsis);
            (start, end, cursor_x) = viewport(&line, view_cursor, text_width);
            cursor_x += u16::from(left_ellipsis);
        }
        Self {
            source,
            line,
            visible: start..end,
            selection,
            cursor_x,
            left_ellipsis,
            right_ellipsis,
        }
    }

    pub fn source_byte_at(&self, column: usize) -> usize {
        let column = column.saturating_sub(usize::from(self.left_ellipsis));
        let byte = self.visible.start + byte_at_col(&self.line[self.visible.start..], column);
        if matches!(self.line, Cow::Borrowed(_)) {
            return byte;
        }
        // One mask character stands for one source character, regardless of byte width.
        let index = self.line[..byte].chars().count();
        self.source
            .char_indices()
            .nth(index)
            .map_or(self.source.len(), |(offset, _)| offset)
    }
}

pub(crate) fn input_viewport_start(line: &str, cursor: usize, width: u16) -> usize {
    let width = width as usize;
    if width == 0 {
        return 0;
    }

    let cursor = clamp_cursor(line, cursor);
    let cursor_col = str_visual_width(&line[..cursor], None);

    // In a narrow field, the caret can share the last visible cell with text.
    let caret_cell = usize::from(width > 2 || cursor < line.len());
    let start_col = cursor_col.saturating_add(caret_cell).saturating_sub(width);
    byte_at_col(line, start_col)
}

pub(crate) fn viewport(line: &str, cursor: usize, width: u16) -> (usize, usize, u16) {
    if width == 0 {
        return (0, 0, 0);
    }

    let cursor = clamp_cursor(line, cursor);
    let start = input_viewport_start(line, cursor, width);
    let end = end_at_width(line, start, width.into());

    let cursor_x = str_visual_width(&line[start..cursor], None)
        .min(usize::from(width - 1))
        .min(u16::MAX as usize) as u16;

    (start, end, cursor_x)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SpanCursor {
    pub(crate) span_idx: usize,
    pub(crate) byte_idx: usize,
}

/// Wrap spans into rows, one budget for the first row and another for the rest.
///
/// Whitespace at a wrap point stays with the row it ends: a continuation row
/// never starts with the spaces that separated it from the previous row. Those
/// spaces do not render past the row's budget, so they are left out of the
/// returned rows; [`wrap_span_ranges_for_budgets`] reports where each row sits
/// in the source spans for callers that map byte offsets.
pub(crate) fn wrap_spans_for_budgets(
    spans: &[Span],
    first_budget: u16,
    cont_budget: u16,
) -> Vec<Vec<Span>> {
    wrap_span_ranges_for_budgets(spans, first_budget, cont_budget)
        .into_iter()
        .map(|range| collect_span_range(spans, range.start, range.end))
        .collect()
}

/// Wrap preformatted spans, such as code, keeping every byte in some row.
///
/// Unlike [`wrap_spans_for_budgets`], whitespace at a wrap point is kept: it
/// starts the continuation row when it does not fit the row before.
pub(crate) fn wrap_preformatted_spans_for_budgets(
    spans: &[Span],
    first_budget: u16,
    cont_budget: u16,
) -> Vec<Vec<Span>> {
    let mut out = Vec::new();
    for_each_wrapped_range(spans, first_budget, cont_budget, false, |range| {
        out.push(collect_span_range(spans, range.start, range.end));
    });
    out
}

/// Count how many wrapped lines [`wrap_spans_for_budgets`] would produce, without
/// materializing (and cloning) the wrapped span vectors.
///
/// This exists for the measure path, which only needs visual-line *counts* and
/// must not pay the per-line `Vec<Span>`/`Arc<str>` clone+alloc cost.
pub(crate) fn count_wrapped_lines_for_budgets(
    spans: &[Span],
    first_budget: u16,
    cont_budget: u16,
) -> usize {
    let mut count = 0usize;
    for_each_wrapped_range(spans, first_budget, cont_budget, true, |_| count += 1);
    count
}

/// Source cursor range of each row [`wrap_spans_for_budgets`] produces.
///
/// Whitespace skipped at a wrap point lies between one row's `end` and the
/// next row's `start`.
pub(crate) fn wrap_span_ranges_for_budgets(
    spans: &[Span],
    first_budget: u16,
    cont_budget: u16,
) -> Vec<Range<SpanCursor>> {
    let mut out = Vec::new();
    for_each_wrapped_range(spans, first_budget, cont_budget, true, |range| {
        out.push(range)
    });
    out
}

fn for_each_wrapped_range(
    spans: &[Span],
    first_budget: u16,
    cont_budget: u16,
    skip_wrap_spaces: bool,
    mut emit: impl FnMut(Range<SpanCursor>),
) {
    let next_start = |end| {
        if skip_wrap_spaces {
            skip_wrap_whitespace(spans, end)
        } else {
            end
        }
    };
    let mut start = SpanCursor::default();
    if next_char_cursor(spans, start).is_none() {
        emit(start..start);
        return;
    }

    if first_budget == 0 {
        emit(start..start);
    } else {
        let end = take_row_end(spans, start, first_budget as usize);
        emit(start..end);
        start = next_start(end);
    }

    let cont_budget = cont_budget.max(1) as usize;
    while next_char_cursor(spans, start).is_some() {
        let end = take_row_end(spans, start, cont_budget);
        emit(start..end);
        start = next_start(end);
    }
}

/// End of the row starting at `start`, always advancing by at least one grapheme.
fn take_row_end(spans: &[Span], start: SpanCursor, budget: usize) -> SpanCursor {
    let end = take_chunk_end(spans, start, budget);
    if end != start {
        return end;
    }
    next_char_cursor(spans, start)
        .map(|(next, _, _)| next)
        .unwrap_or(start)
}

/// Skip the spaces that separate a wrapped row from its continuation.
///
/// Whitespace that ends the text is kept as a row of its own: no continuation
/// row follows to record it, so skipping it would drop it from the text.
fn skip_wrap_whitespace(spans: &[Span], end: SpanCursor) -> SpanCursor {
    let mut cursor = end;
    while let Some((next, ch, _)) = next_char_cursor(spans, cursor) {
        if !ch.is_whitespace() || matches!(ch, '\n' | '\r') {
            return cursor;
        }
        cursor = next;
    }
    end
}

pub(crate) fn take_chunk_end(spans: &[Span], start: SpanCursor, max_width: usize) -> SpanCursor {
    if max_width == 0 {
        return start;
    }

    let mut used = 0usize;
    let mut cursor = start;
    let mut last_break = None;
    let mut overflowed = false;

    while let Some((next, ch, cw)) = next_char_cursor(spans, cursor) {
        if used + cw > max_width {
            overflowed = true;
            break;
        }
        used += cw;
        cursor = next;
        if is_wrap_break(ch) {
            last_break = Some(cursor);
        }
    }

    if cursor == start {
        return start;
    }

    if !overflowed {
        return cursor;
    }

    last_break.unwrap_or(cursor)
}

/// Return the first cursor at or beyond a hard display-column cut.
///
/// Unlike [`take_chunk_end`], this never falls back to a word boundary. If the
/// requested column falls inside a wide character, the cursor remains before
/// that character so callers never split its UTF-8 representation.
pub(crate) fn cursor_at_column(spans: &[Span], column: usize) -> SpanCursor {
    let mut cursor = SpanCursor::default();
    let mut used = 0usize;

    while let Some((next, _, width)) = next_char_cursor(spans, cursor) {
        if used.saturating_add(width) > column {
            break;
        }
        used = used.saturating_add(width);
        cursor = next;
    }

    cursor
}

/// Width of the widest grapheme in `spans`: the narrowest row wrapping can
/// produce without overflowing.
pub(crate) fn widest_grapheme_width(spans: &[Span]) -> u16 {
    if spans.iter().all(|span| span.content.is_ascii()) {
        return u16::from(spans.iter().any(|span| !span.content.is_empty()));
    }
    let mut widest = 0;
    let mut cursor = SpanCursor::default();
    while let Some((next, _, width)) = next_char_cursor(spans, cursor) {
        widest = widest.max(width);
        cursor = next;
    }
    widest as u16
}

pub(crate) fn next_char_cursor(
    spans: &[Span],
    cursor: SpanCursor,
) -> Option<(SpanCursor, char, usize)> {
    let mut span_idx = cursor.span_idx;
    let mut byte_idx = cursor.byte_idx;

    while let Some(span) = spans.get(span_idx) {
        let content = span.content.as_ref();
        if byte_idx >= content.len() {
            span_idx += 1;
            byte_idx = 0;
            continue;
        }

        // A printable ASCII byte followed by another ASCII byte ends a
        // grapheme. Keep non-ASCII lookahead on the Unicode path for marks,
        // variation selectors and keycaps. CRLF also stays on that path.
        let bytes = content.as_bytes();
        let byte = bytes[byte_idx];
        if matches!(byte, b' '..=b'~') && bytes.get(byte_idx + 1).is_none_or(u8::is_ascii) {
            return Some((
                SpanCursor {
                    span_idx,
                    byte_idx: byte_idx + 1,
                },
                char::from(byte),
                1,
            ));
        }
        let grapheme = content[byte_idx..].graphemes(true).next()?;
        let ch = grapheme.chars().next()?;
        let next = SpanCursor {
            span_idx,
            byte_idx: byte_idx + grapheme.len(),
        };
        let width = if grapheme.chars().all(char::is_control) {
            0
        } else {
            UnicodeWidthStr::width(grapheme)
        };
        return Some((next, ch, width));
    }

    None
}

pub(crate) fn collect_span_range(spans: &[Span], start: SpanCursor, end: SpanCursor) -> Vec<Span> {
    if start == end {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut span_idx = start.span_idx;

    while span_idx < spans.len() {
        if span_idx > end.span_idx || (span_idx == end.span_idx && end.byte_idx == 0) {
            break;
        }

        let span = &spans[span_idx];
        let content = span.content.as_ref();
        let range = if span_idx == start.span_idx && span_idx == end.span_idx {
            start.byte_idx..end.byte_idx
        } else if span_idx == start.span_idx {
            start.byte_idx..content.len()
        } else if span_idx == end.span_idx {
            0..end.byte_idx
        } else {
            0..content.len()
        };

        if !range.is_empty() {
            push_span_slice(&mut out, span, range);
        }

        if span_idx == end.span_idx {
            break;
        }
        span_idx += 1;
    }

    out
}

pub(crate) fn push_span_slice(out: &mut Vec<Span>, span: &Span, range: Range<usize>) {
    push_span_slice_styled(out, span, range, span.style);
}

/// Append a slice of `span` under `style`, reusing the source `Arc` for a whole-span
/// range and merging into the previous span when both style and row policy match.
///
/// This is the single merge implementation; [`push_span_slice`] is the same thing with
/// the source span's own style.
pub(crate) fn push_span_slice_styled(
    out: &mut Vec<Span>,
    span: &Span,
    range: Range<usize>,
    style: Style,
) {
    if range.is_empty() {
        return;
    }

    let content = span.content.as_ref();
    let fragment = if range.start == 0 && range.end == content.len() {
        span.content.clone()
    } else {
        Arc::<str>::from(&content[range])
    };

    if let Some(last) = out.last_mut()
        && last.style == style
        && last.row_style_policy == span.row_style_policy
    {
        let mut merged = String::with_capacity(last.content.len() + fragment.len());
        merged.push_str(last.content.as_ref());
        merged.push_str(fragment.as_ref());
        last.content = Arc::<str>::from(merged);
        return;
    }

    out.push(Span {
        content: fragment,
        style,
        row_style_policy: span.row_style_policy,
    });
}

#[cfg(test)]
mod tests {
    use super::{
        SpanCursor, VirtualTextInsertion, byte_at_col, byte_at_col_sentinel_tabs_virtual,
        clamp_cursor, count_wrapped_lines_for_budgets, end_at_width, expand_tabs,
        input_viewport_start, is_wrap_break, next_char_boundary, str_visual_width,
        str_visual_width_with_tabs, trim_blank_edge_lines, viewport, visual_col_with_virtual,
        word_boundary_left, word_boundary_right, wrap_preformatted_spans_for_budgets,
        wrap_span_ranges_for_budgets, wrap_spans_for_budgets,
    };
    use crate::style::{Color, Span};

    #[test]
    fn trim_blank_edge_lines_keeps_interior_blank_lines() {
        for (text, copied) in [
            ("foo", "foo"),
            ("foo\n\n\n", "foo"),
            ("\n\nfoo", "foo"),
            ("  \n\t\n  foo  \n \n", "  foo  "),
            ("foo\n\nbar", "foo\n\nbar"),
            ("foo\r\n", "foo"),
            ("foo\r\n\r\n", "foo"),
            ("\r\n\r\nfoo\r\n\r\nbar\r\n", "foo\r\n\r\nbar"),
            ("", ""),
            ("\n", ""),
            ("\n\n\n", ""),
            ("   ", ""),
        ] {
            assert_eq!(trim_blank_edge_lines(text), copied, "{text:?}");
        }
    }

    #[test]
    fn clamp_cursor_snaps_to_char_boundary() {
        // "he|llo" (byte 2)
        assert_eq!(clamp_cursor("hello", 2), 2);

        // "你好" (bytes: 0..3, 3..6)
        // Try clamping at byte 1 (inside '你') -> should be 0
        assert_eq!(clamp_cursor("你好", 1), 0);
        // Try clamping at byte 2 (inside '你') -> should be 0
        assert_eq!(clamp_cursor("你好", 2), 0);
        // Try clamping at byte 4 (inside '好') -> should be 3
        assert_eq!(clamp_cursor("你好", 4), 3);

        // Beyond end
        assert_eq!(clamp_cursor("hi", 10), 2);
    }

    #[test]
    fn next_char_boundary_snaps_from_inside_character() {
        let text = "części";

        assert_eq!(next_char_boundary(text, 4), 6);
        assert_eq!(next_char_boundary(text, 5), 6);
        assert_eq!(next_char_boundary(text, text.len() + 1), text.len());
    }

    #[test]
    fn byte_at_col_handles_width() {
        assert_eq!(byte_at_col("", 0), 0);
        assert_eq!(byte_at_col("abc", 2), 2); // 'c' starts at 2

        // "你" is width 2. Bytes: [0, 1, 2]
        // col 0 -> 0
        // col 1 -> 0 (still inside first char)
        // col 2 -> 3 (start of next char)
        assert_eq!(byte_at_col("你好", 0), 0);
        assert_eq!(byte_at_col("你好", 1), 0);
        assert_eq!(byte_at_col("你好", 2), 3);
        assert_eq!(byte_at_col("👩‍💻e\u{301}x", 1), 0);
        assert_eq!(byte_at_col("👩‍💻e\u{301}x", 2), "👩‍💻".len());
        assert_eq!(byte_at_col("👩‍💻e\u{301}x", 3), "👩‍💻e\u{301}".len());
    }

    #[test]
    fn end_at_width_respects_limit() {
        // "hello"
        assert_eq!(end_at_width("hello", 0, 3), 3); // "hel"

        // "你好世界" (2 cols each)
        assert_eq!(end_at_width("你好世界", 0, 3), 3); // "你" (width 2). adding '好' (2) would be 4 > 3. So stop at 3 (end of '你').
        assert_eq!(end_at_width("你好世界", 0, 4), 6); // "你好" (width 4) -> bytes 0..6
    }

    #[test]
    fn input_viewport_scrolls_to_keep_cursor_visible() {
        let text = "abcdefgh";
        // Viewport width 4.

        // Cursor at 0: "abcd"
        // cursor_col = 0. start_col = 0+1-4 < 0 -> 0.
        assert_eq!(input_viewport_start(text, 0, 4), 0);

        // Cursor at 3 ('d'): "abcd"
        // cursor_col = 3. start_col = 3+1-4 = 0.
        assert_eq!(input_viewport_start(text, 3, 4), 0);

        // Cursor at 4 ('e'):
        // cursor_col = 4. start_col = 4+1-4 = 1.
        // byte_at_col(1) -> 1 ('b')
        // visible: "bcde" (cursor at end)
        assert_eq!(input_viewport_start(text, 4, 4), 1);
    }

    #[test]
    fn viewport_calculates_window_around_cursor() {
        let text = "abcdefgh";
        // Width 4

        // Cursor 0 -> "abcd" (0..4)
        let (start, end, cx) = viewport(text, 0, 4);
        assert_eq!(start, 0);
        assert_eq!(end, 4);
        assert_eq!(cx, 0);

        // Cursor 4 ('e') -> start 1 ("bcde")
        let (start, end, cx) = viewport(text, 4, 4);
        assert_eq!(start, 1);
        assert_eq!(end, 5);
        assert_eq!(cx, 3);

        // Cursor 8 (end) -> "fgh" (5..8)
        let (start, end, cx) = viewport(text, 8, 4);
        assert_eq!(start, 5);
        assert_eq!(end, 8);
        assert_eq!(cx, 3);
    }

    #[test]
    fn word_boundary_left_with_punctuation() {
        let text = "hello--world";
        // Cursor at byte 7 = start of "world".
        // 1) Skip whitespace: none → stays at 7.
        // 2) Skip word chars backward: char at byte 6 is '-', not a word char → moved_word=false.
        // 3) Punctuation fallback: skip all non-whitespace chars backward → goes past "--" and
        //    "hello", landing at 0.
        assert_eq!(word_boundary_left(text, 7), 0);

        // Cursor at byte 5 = start of "--".
        // 1) No whitespace.
        // 2) Skip word chars backward: 'o' at byte 4 is a word char → skips all of "hello",
        //    moved_word=true.
        // 3) Skipped (moved_word=true).
        // Result: 0 (start of "hello").
        assert_eq!(word_boundary_left(text, 5), 0);
    }

    #[test]
    fn word_boundary_right_with_punctuation() {
        let text = "hello--world";
        // Cursor at byte 0.
        // 1) Skip whitespace: 'h' is not whitespace → stays at 0.
        // 2) Skip word chars: "hello" (bytes 0..5) → cur=5.
        // 3) cur(5) != start(0) → no punctuation fallback.
        // Result: 5 (right after "hello", at the first '-').
        assert_eq!(word_boundary_right(text, 0), 5);

        // From byte 5 (start of "--").
        // 1) No whitespace.
        // 2) '-' is not a word char → cur stays at 5.
        // 3) Punctuation fallback: skip "--world" (all non-whitespace) → cur=12.
        assert_eq!(word_boundary_right(text, 5), text.len());
    }

    #[test]
    fn byte_at_col_with_wide_chars() {
        // "a你好b"
        //  'a' : byte 0,   width 1  (visual col 0)
        //  '你': bytes 1-3, width 2  (visual cols 1-2)
        //  '好': bytes 4-6, width 2  (visual cols 3-4)
        //  'b' : byte 7,   width 1  (visual col 5)
        let text = "a你好b";
        assert_eq!(byte_at_col(text, 0), 0); // start
        assert_eq!(byte_at_col(text, 1), 1); // start of '你'
        assert_eq!(byte_at_col(text, 2), 1); // still inside '你' (col 2 is its second half)
        assert_eq!(byte_at_col(text, 3), 4); // start of '好'
        assert_eq!(byte_at_col(text, 5), 7); // start of 'b'
        assert_eq!(byte_at_col(text, 6), 8); // past end
    }

    #[test]
    fn str_visual_width_with_tabs_aligns_to_tab_stop() {
        assert_eq!(str_visual_width_with_tabs("\t", None, 0, 4), 4);
        assert_eq!(str_visual_width_with_tabs("ab\t", None, 0, 4), 4);
        assert_eq!(str_visual_width_with_tabs("abcd\t", None, 0, 4), 8);
        assert_eq!(str_visual_width_with_tabs("\t", None, 2, 4), 2);
        assert_eq!(str_visual_width_with_tabs("plain", None, 0, 4), 5);
    }

    #[test]
    fn control_characters_have_no_visual_width() {
        assert_eq!(str_visual_width("a\0\u{7}b", None), 2);
        assert_eq!(str_visual_width("你\0\u{1b}", None), 2);
    }

    #[test]
    fn visual_col_with_virtual_counts_anchor_at_cursor() {
        let insertions = [VirtualTextInsertion {
            anchor: 1,
            width: 3,
            priority: 0,
            order: 0,
        }];

        assert_eq!(visual_col_with_virtual("", 0, 4, None, &insertions), 0);
        assert_eq!(visual_col_with_virtual("a", 0, 4, None, &insertions), 4);
        assert_eq!(visual_col_with_virtual("ab", 0, 4, None, &insertions), 5);
    }

    #[test]
    fn byte_at_col_with_virtual_clamps_inside_segment_to_anchor() {
        let insertions = [VirtualTextInsertion {
            anchor: 1,
            width: 3,
            priority: 0,
            order: 0,
        }];

        assert_eq!(
            byte_at_col_sentinel_tabs_virtual("ab", 0, None, 4, &insertions),
            0
        );
        assert_eq!(
            byte_at_col_sentinel_tabs_virtual("ab", 1, None, 4, &insertions),
            1
        );
        assert_eq!(
            byte_at_col_sentinel_tabs_virtual("ab", 2, None, 4, &insertions),
            1
        );
        assert_eq!(
            byte_at_col_sentinel_tabs_virtual("ab", 3, None, 4, &insertions),
            1
        );
        assert_eq!(
            byte_at_col_sentinel_tabs_virtual("ab", 4, None, 4, &insertions),
            1
        );
        assert_eq!(
            byte_at_col_sentinel_tabs_virtual("ab", 5, None, 4, &insertions),
            2
        );
    }

    #[test]
    fn expand_tabs_emits_spaces_to_next_stop() {
        assert_eq!(expand_tabs("\t", 0, 4).as_ref(), "    ");
        assert_eq!(expand_tabs("ab\tc", 0, 4).as_ref(), "ab  c");
        assert_eq!(expand_tabs("abc\tx", 0, 4).as_ref(), "abc x");
        assert_eq!(expand_tabs("plain", 0, 4).as_ref(), "plain");
        assert_eq!(expand_tabs("\t", 2, 4).as_ref(), "  ");
        // tab_stop=0 disables expansion (zero-width tab, original semantics).
        assert_eq!(expand_tabs("a\tb", 0, 0).as_ref(), "a\tb");
    }

    #[test]
    fn end_at_width_stops_before_wide_char() {
        // "ab你" → 'a'(1) + 'b'(1) + '你'(2) = 4 visual cols total
        let text = "ab你";

        // width=3: 'a'(1)+'b'(1)=2, adding '你'(2) → 4 > 3 → stop before '你'.
        // end = byte 2 (end of 'b').
        assert_eq!(end_at_width(text, 0, 3), 2);

        // width=4: 'a'(1)+'b'(1)+'你'(2)=4 ≤ 4 → include '你'.
        // end = byte 2 + 3 = 5 (entire string).
        assert_eq!(end_at_width(text, 0, 4), 5);

        // width=2: 'a'(1)+'b'(1)=2 ≤ 2 → include 'b'. '你'(2) → 4 > 2 → stop.
        assert_eq!(end_at_width(text, 0, 2), 2);

        // width=1: 'a'(1)=1 ≤ 1 → include 'a'. 'b'(1) → 2 > 1 → stop.
        assert_eq!(end_at_width(text, 0, 1), 1);
    }

    #[test]
    fn wrap_breaks_include_common_code_punctuation() {
        for ch in [' ', '/', '|', '-', '_', '.', ':', '\t'] {
            assert!(is_wrap_break(ch), "{ch:?} should be a wrap break");
        }
        assert!(!is_wrap_break('x'));
    }

    #[test]
    fn wrap_spans_preserves_style_when_slicing() {
        let spans = vec![
            Span::new("abc").fg(Color::Red),
            Span::new("def").fg(Color::Blue),
        ];
        let wrapped = wrap_spans_for_budgets(&spans, 4, 4);

        assert_eq!(wrapped.len(), 2);
        assert_eq!(wrapped[0].len(), 2);
        assert_eq!(wrapped[0][0].content.as_ref(), "abc");
        assert_eq!(wrapped[0][0].style, spans[0].style);
        assert_eq!(wrapped[0][1].content.as_ref(), "d");
        assert_eq!(wrapped[0][1].style, spans[1].style);
        assert_eq!(wrapped[1].len(), 1);
        assert_eq!(wrapped[1][0].content.as_ref(), "ef");
        assert_eq!(wrapped[1][0].style, spans[1].style);
    }

    #[test]
    fn wrap_spans_keeps_zero_first_budget_behavior() {
        let spans = vec![Span::new("ab cd")];
        let wrapped = wrap_spans_for_budgets(&spans, 0, 3);

        assert_eq!(wrapped.len(), 3);
        assert!(wrapped[0].is_empty());
        assert_eq!(wrapped[1][0].content.as_ref(), "ab ");
        assert_eq!(wrapped[2][0].content.as_ref(), "cd");
    }

    #[test]
    fn wrap_spans_keeps_wrap_point_spaces_off_continuation_rows() {
        let spans = vec![Span::new("ab "), Span::new("cd  ef").fg(Color::Red)];
        let rows = |wrapped: Vec<Vec<Span>>| {
            wrapped
                .iter()
                .map(|row| row.iter().map(|span| span.content.as_ref()).collect())
                .collect::<Vec<String>>()
        };

        assert_eq!(
            rows(wrap_spans_for_budgets(&spans, 2, 2)),
            ["ab", "cd", "ef"]
        );
        assert_eq!(
            rows(wrap_spans_for_budgets(&spans, 3, 3)),
            ["ab ", "cd ", "ef"]
        );
        assert_eq!(
            rows(wrap_spans_for_budgets(&[Span::new("ab  ")], 2, 2)),
            ["ab", "  "]
        );
        assert_eq!(
            rows(wrap_preformatted_spans_for_budgets(&spans, 2, 2)),
            ["ab", " ", "cd", "  ", "ef"]
        );

        let flat = |cursor: SpanCursor| {
            spans[..cursor.span_idx]
                .iter()
                .map(|span| span.content.len())
                .sum::<usize>()
                + cursor.byte_idx
        };
        let ranges: Vec<_> = wrap_span_ranges_for_budgets(&spans, 2, 2)
            .into_iter()
            .map(|range| flat(range.start)..flat(range.end))
            .collect();
        assert_eq!(ranges, [0..2, 3..5, 7..9]);
    }

    #[test]
    fn wrap_spans_breaks_on_newline_when_overflowing_later() {
        let spans = vec![Span::new("ab\ncd")];
        let wrapped = wrap_spans_for_budgets(&spans, 2, 2);

        assert_eq!(wrapped.len(), 2);
        assert_eq!(wrapped[0][0].content.as_ref(), "ab\n");
        assert_eq!(wrapped[1][0].content.as_ref(), "cd");
    }

    #[test]
    fn wrap_spans_forces_progress_for_unbreakable_wide_chars() {
        let spans = vec![Span::new("你a")];
        let wrapped = wrap_spans_for_budgets(&spans, 1, 1);

        assert_eq!(wrapped.len(), 2);
        assert_eq!(wrapped[0][0].content.as_ref(), "你");
        assert_eq!(wrapped[1][0].content.as_ref(), "a");
    }

    #[test]
    fn count_wrapped_lines_matches_wrap_len_across_inputs_and_budgets() {
        let cases: Vec<Vec<Span>> = vec![
            vec![],
            vec![Span::new("")],
            vec![Span::new("short")],
            vec![Span::new("ab cd ef gh ij")],
            vec![Span::new("ab\ncd\nef")],
            vec![Span::new("你好世界 abc")],
            vec![Span::new("你a")],
            vec![
                Span::new("abc").fg(Color::Red),
                Span::new("def").fg(Color::Blue),
            ],
            vec![
                Span::new("a very "),
                Span::new("long line "),
                Span::new("of spans"),
            ],
        ];
        for spans in &cases {
            for first in [0u16, 1, 2, 3, 5, 8, 40] {
                for cont in [1u16, 2, 3, 5, 40] {
                    let expected = wrap_spans_for_budgets(spans, first, cont).len();
                    let actual = count_wrapped_lines_for_budgets(spans, first, cont);
                    assert_eq!(
                        actual, expected,
                        "count mismatch for first={first} cont={cont} spans={spans:?}"
                    );
                }
            }
        }
    }
}
