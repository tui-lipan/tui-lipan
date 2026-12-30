use super::*;
use unicode_segmentation::UnicodeSegmentation;

/// The laid out rows a caret moves over, and what is needed to measure columns in them.
#[derive(Clone, Copy)]
pub(super) struct VisualRows<'a> {
    pub(super) lines: &'a [TextAreaVisualLine],
    pub(super) sentinel: Option<&'a SentinelInfo>,
    pub(super) tab_stop: usize,
    pub(super) virtual_texts: &'a [TextAreaVirtualText],
}

impl VisualRows<'_> {
    /// The column within its row that vertical movement keeps to.
    pub(super) fn goal_col(&self, editor: &TextEditor) -> usize {
        if let Some(col) = editor.visual_nav_col() {
            return col;
        }
        let value = editor.text();
        let cursor = clamp_text_area_cursor(value, editor.cursor());
        let line = &self.lines[visual_line_for_cursor(self.lines, cursor)];
        let safe_end = clamp_text_area_cursor(value, cursor.min(line.end));
        let safe_start = clamp_text_area_cursor(value, line.start.min(safe_end));
        let (logical_line_start, logical_line_end) = logical_line_bounds(value, safe_start);
        let insertions = inline_virtual_insertions_for_line(
            value,
            self.virtual_texts,
            logical_line_start,
            logical_line_end,
        );
        visual_col_with_virtual(
            &value[logical_line_start..safe_end],
            0,
            self.tab_stop,
            self.sentinel,
            &insertions,
        )
        .saturating_sub(line.visual_start_col)
    }

    /// The byte at `col` of row `idx`, or at the row's end when the row is shorter.
    pub(super) fn byte_at(&self, value: &str, idx: usize, col: usize) -> usize {
        let target = &self.lines[idx];
        let target_str_end = clamp_text_area_cursor(value, target.end.min(value.len()));
        let target_str_start = clamp_text_area_cursor(value, target.start.min(target_str_end));
        // A soft-wrapped row shares its end byte with the next continuation row's
        // start. Landing on that boundary would skip past the target row.
        let target_ends_at_soft_wrap = self.lines.get(idx + 1).is_some_and(|next| {
            next.line_num == target.line_num
                && next.continuation
                && !next.is_wrap_padding()
                && clamp_text_area_cursor(value, next.start) == target_str_end
        });
        let (logical_line_start, logical_line_end) = logical_line_bounds(value, target_str_start);
        let insertions = inline_virtual_insertions_for_line(
            value,
            self.virtual_texts,
            logical_line_start,
            logical_line_end,
        );
        let target_col = target
            .visual_start_col
            .saturating_add(col)
            .min(target.visual_end_col);
        let offset = crate::utils::text::byte_at_col_sentinel_tabs_virtual(
            &value[logical_line_start..logical_line_end],
            target_col,
            self.sentinel,
            self.tab_stop,
            &insertions,
        );
        let byte = clamp_text_area_cursor(value, (logical_line_start + offset).min(target_str_end));
        // A shared end belongs to the next row. Back up one displayed
        // unit so Shift+Up cannot select only part of a joined glyph.
        if target_ends_at_soft_wrap && byte >= target_str_end {
            if self.sentinel.is_none() {
                let row = &value[target_str_start..target_str_end];
                return target_str_start
                    + row.grapheme_indices(true).next_back().map_or(0, |(i, _)| i);
            }
            return crate::utils::text::prev_char_boundary(value, target_str_end)
                .max(target_str_start);
        }
        byte
    }
}

pub(super) fn perform_visual_vertical_nav(
    editor: &mut TextEditor,
    action: Action,
    lines: &[TextAreaVisualLine],
    sentinel: Option<&SentinelInfo>,
    tab_stop: usize,
    virtual_texts: &[TextAreaVirtualText],
) -> bool {
    let rows = VisualRows {
        lines,
        sentinel,
        tab_stop,
        virtual_texts,
    };
    let up = match action {
        Action::MoveUp | Action::SelectUp => true,
        Action::MoveDown | Action::SelectDown => false,
        _ => return false,
    };
    let select = matches!(action, Action::SelectUp | Action::SelectDown);
    perform_visual_row_nav(editor, rows, if up { -1 } else { 1 }, select)
}

/// Move `delta` rows, keeping the column. Past the first or last row the caret goes to the start
/// or end of the text.
pub(super) fn perform_visual_row_nav(
    editor: &mut TextEditor,
    rows: VisualRows<'_>,
    delta: isize,
    select: bool,
) -> bool {
    let lines = rows.lines;
    if lines.is_empty() {
        return false;
    }

    let value = editor.text();
    let cursor = clamp_text_area_cursor(value, editor.cursor());
    let cur_idx = visual_line_for_cursor(lines, cursor);
    let cur_col = rows.goal_col(editor);
    let is_text = |idx: &usize| !lines[*idx].is_wrap_padding();

    let target_idx = if delta < 0 {
        let wanted = cur_idx.saturating_sub(delta.unsigned_abs());
        (0..=wanted)
            .rev()
            .find(is_text)
            .filter(|idx| *idx < cur_idx)
    } else {
        let wanted = cur_idx
            .saturating_add(delta.unsigned_abs())
            .min(lines.len() - 1);
        (wanted..lines.len())
            .find(is_text)
            .or_else(|| (cur_idx..wanted).rev().find(is_text))
            .filter(|idx| *idx > cur_idx)
    };
    let Some(target_idx) = target_idx else {
        let edge = if delta < 0 { 0 } else { value.len() };
        return move_or_extend(editor, edge, select);
    };
    let new_cursor = rows.byte_at(value, target_idx, cur_col);
    let changed = move_or_extend(editor, new_cursor, select);
    editor.set_visual_nav_col(Some(cur_col));
    changed
}

fn clamp_text_area_cursor(value: &str, cursor: usize) -> usize {
    crate::utils::text::clamp_cursor(value, cursor.min(value.len()))
}

fn logical_line_bounds(value: &str, cursor: usize) -> (usize, usize) {
    let cursor = clamp_text_area_cursor(value, cursor);
    let start = value[..cursor].rfind('\n').map_or(0, |i| i + 1);
    let end = value[start..]
        .find('\n')
        .map(|i| start + i)
        .unwrap_or(value.len());
    (start, end)
}

/// Move or extend the selection to the start or end of the wrapped row holding the cursor.
pub(super) fn perform_visual_line_edge_nav(
    editor: &mut TextEditor,
    action: Action,
    lines: &[TextAreaVisualLine],
) -> bool {
    if lines.is_empty() {
        return false;
    }

    let text = editor.text();
    let cursor = clamp_text_area_cursor(text, editor.cursor());
    let mut cur_idx = visual_line_for_cursor(lines, cursor);
    // The caret draws at the start of the next row after moving to a soft-wrapped row's end.
    if editor.visual_row_end == Some(cursor)
        && cur_idx > 0
        && clamp_text_area_cursor(text, lines[cur_idx - 1].end) == cursor
    {
        cur_idx -= 1;
    }
    let row = &lines[cur_idx];
    let to_end = matches!(
        action,
        Action::MoveVisualLineEnd | Action::SelectVisualLineEnd
    );
    let target = clamp_text_area_cursor(text, if to_end { row.end } else { row.start });
    let row_end_is_shared = lines.get(cur_idx + 1).is_some_and(|next| {
        next.line_num == row.line_num
            && next.continuation
            && !next.is_wrap_padding()
            && clamp_text_area_cursor(text, next.start) == target
    });
    let visual_row_end = (to_end && row_end_is_shared).then_some(target);

    let select = matches!(
        action,
        Action::SelectVisualLineHome | Action::SelectVisualLineEnd
    );
    let changed = move_or_extend(editor, target, select);
    editor.visual_row_end = visual_row_end;
    changed
}

/// Put the caret at `new_cursor` and forget the column vertical movement keeps to.
fn move_or_extend(editor: &mut TextEditor, new_cursor: usize, select: bool) -> bool {
    let new_cursor = clamp_text_area_cursor(editor.text(), new_cursor);
    let cursor = clamp_text_area_cursor(editor.text(), editor.cursor());
    let prev_anchor = editor.anchor();

    if select {
        if editor.anchor().is_none() {
            editor.set_anchor(Some(cursor));
        }
        editor.set_cursor_keep_anchor(new_cursor);
        if editor.anchor() == Some(editor.cursor()) {
            editor.set_anchor(None);
        }
    } else {
        editor.set_cursor(new_cursor);
    }

    editor.set_visual_nav_col(None);
    new_cursor != cursor || editor.anchor() != prev_anchor
}

/// Return the visual line index containing the cursor.
pub(super) fn visual_line_for_cursor(lines: &[TextAreaVisualLine], cursor: usize) -> usize {
    text_area_visual_line_for_cursor(lines, cursor)
}
