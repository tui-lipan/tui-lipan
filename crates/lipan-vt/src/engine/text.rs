use super::{CellAttrs, CellRead, RowRead};
#[cfg(feature = "image-placeholders")]
use crate::PLACEHOLDER;

/// Half-open byte and column ranges for one glyph in a mapped line.
/// Bytes are offsets in the output string. Columns start at zero in the row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LogicalTextCell {
    pub byte_start: usize,
    pub byte_end: usize,
    pub column_start: usize,
    pub column_end: usize,
}

/// Append a glyph and its combining marks, masking hidden text.
#[inline]
pub fn push_cell_text_str(out: &mut String, cell: &impl CellRead) {
    push_cell_text(out, cell, cell.attrs());
}

/// [`push_cell_text_str`] with the cell's attributes already read. Inlined into the per-cell
/// snapshot loop.
#[inline(always)]
pub fn push_cell_text(out: &mut String, cell: &impl CellRead, attrs: CellAttrs) {
    let ch = cell.ch();
    // An image placeholder is not text: it names a picture the renderer paints over these cells.
    // Passing it through would put a tofu box under every image, and would put the character into
    // anything that reads the snapshot - a search, a copy, an exported log.
    #[cfg(feature = "image-placeholders")]
    if ch == PLACEHOLDER {
        out.push(' ');
        return;
    }
    out.push(if attrs.contains(CellAttrs::HIDDEN) {
        ' '
    } else {
        ch
    });
    for ch in cell.zerowidth() {
        out.push(*ch);
    }
}

/// Append text without a newline. Trim trailing empty cells on hard breaks.
#[inline]
pub fn push_plain_line_text(row: &impl RowRead, out: &mut String) {
    push_mapped_line_text(row, out, |_| {});
}

/// Like [`push_plain_line_text`], also reporting each glyph's byte and column ranges.
#[inline]
pub fn push_mapped_line_text(
    row: &impl RowRead,
    out: &mut String,
    mut record_cell: impl FnMut(LogicalTextCell),
) {
    let cells = row.cells();
    let end_col = if row.wrapped() {
        cells.len()
    } else {
        cells
            .iter()
            .rposition(|cell| !cell.is_empty())
            .map_or(0, |col| col + 1)
    };
    for (col, cell) in cells[..end_col].iter().enumerate() {
        let attrs = cell.attrs();
        if attrs.intersects(CellAttrs::SPACERS) {
            continue;
        }
        let byte_start = out.len();
        push_cell_text_str(out, cell);
        record_cell(LogicalTextCell {
            byte_start,
            byte_end: out.len(),
            column_start: col,
            column_end: col + usize::from(attrs.contains(CellAttrs::WIDE_CHAR)) + 1,
        });
    }
}
