//! Optional proportional layout over the same source cells used by the terminal.

use std::ops::Range;

use super::{CellGrid, NativeFont, NativePrimitive, NativeRect, NativeSpan, PixelSize};

/// A fully visible block of plain, soft-wrapped prose in a [`Surface`](super::Surface).
/// Draw either the reflowed lines or the original primitives, always retaining
/// the original cell backgrounds and suppressing the same fallback glyphs.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeParagraph {
    /// Indices of the original lines in [`Surface::primitives`](super::Surface::primitives).
    pub primitives: Range<usize>,
    /// Available surface-local pixels. Reflow never enlarges this box.
    pub rect: NativeRect,
    /// Uniform text appearance.
    pub style: NativeSpan,
    /// Font size in physical pixels.
    pub size: f32,
    text: String,
    cells: Vec<SourceCell>,
    line_height: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct SourceCell {
    byte: usize,
    column: u16,
    row: u16,
    width: u16,
}

/// A line to shape and paint inside the original paragraph allocation.
#[derive(Clone, Debug)]
pub struct NativeLine<'a> {
    /// Surface-local line box in physical pixels.
    pub rect: NativeRect,
    /// Text in logical order. Cluster bytes address this slice.
    pub text: &'a str,
    start: usize,
    cells: &'a [SourceCell],
}

/// A visual cluster from the host's final shaping pass.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeCluster {
    /// Logical UTF-8 bytes within [`NativeLine::text`].
    pub bytes: Range<usize>,
    /// Horizontal advance in pixels from the left edge of the line box.
    /// Include alignment offsets. The lower coordinate always comes first.
    pub advance: Range<f32>,
    /// Visual right maps to logical start.
    pub rtl: bool,
}

/// Original surface cell and horizontal fraction for a shaped text hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NativeTextHit {
    /// Zero-based surface column, including continuations inside wide glyphs.
    pub column: u16,
    /// Zero-based surface row before proportional reflow.
    pub row: u16,
    /// Position within the column from left to right, in `0.0..1.0`.
    pub fraction: f32,
}

impl NativeParagraph {
    pub(crate) fn from_rows<'a>(
        primitives: Range<usize>,
        lines: &[NativePrimitive],
        gaps: impl Iterator<Item = Option<(&'a str, usize)>>,
        rect: NativeRect,
        grid: CellGrid<'_>,
        cell: PixelSize,
    ) -> Option<Self> {
        let cw = cell.width as f32;
        let ch = cell.height as f32;
        let left = (rect.x / cw) as u16;
        let right = ((rect.x + rect.width) / cw) as u16;
        let first = (rect.y / ch) as u16;
        let background = grid.cell(left, first)?.bg();
        let mut text = String::new();
        let mut cells = Vec::new();
        let mut appearance = None;
        for (i, (line, gap)) in lines.iter().zip(gaps).enumerate() {
            let (gap, trailing) = gap?;
            let NativePrimitive::Text {
                rect: ink,
                clip,
                text: label,
                color,
                size,
                bold,
                italic,
                font: NativeFont::Sans,
                backdrop: None,
                spans,
                ..
            } = line
            else {
                return None;
            };
            let style = NativeSpan {
                start: 0,
                color: *color,
                font: NativeFont::Sans,
                bold: *bold,
                italic: *italic,
                background: None,
            };
            if !spans.is_empty()
                || ink.x != rect.x
                || ink.y != rect.y + i as f32 * ch
                || ink.width > rect.width
                || rect.intersection(*clip) != rect
                || appearance.is_some_and(|prev| prev != (style, *size))
                || !gap.chars().all(|c| c == ' ')
            {
                return None;
            }
            appearance = Some((style, *size));
            text.push_str(gap);
            let start = text.len();
            text.push_str(label);
            text.extend(std::iter::repeat_n(' ', trailing));
            let row = first.checked_add(u16::try_from(i).ok()?)?;
            let mut column = left;
            let mut byte = start;
            // A shorter line may grow into trailing cells. Never overwrite
            // another label, an overlay, or a differently painted region.
            while column < right {
                let source = grid.cell(column, row)?;
                if source.is_transparent() || source.bg() != background || source.width() == 0 {
                    return None;
                }
                if byte < text.len() {
                    let glyph = source.symbol();
                    if !text[byte..].starts_with(glyph) {
                        return None;
                    }
                    cells.push(SourceCell {
                        byte,
                        column,
                        row,
                        width: source.width(),
                    });
                    byte += glyph.len();
                } else if source.symbol() != " "
                    || source.hyperlink().is_some()
                    || source.modifiers().reverse
                {
                    return None;
                }
                column = column.checked_add(source.width())?;
            }
            if byte != text.len() || column != right {
                return None;
            }
        }
        let (style, size) = appearance?;
        Some(Self {
            primitives,
            rect,
            text,
            cells,
            style,
            size,
            line_height: ch,
        })
    }

    /// The original paragraph with suppressed wrap spaces restored.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Wrap at spaces, falling back to source grapheme boundaries for long
    /// words. Supply natural, uncompressed widths in physical pixels for this
    /// paragraph's style and size. Shape each returned line again for paint.
    /// On invalid measurements or overflow, use the original primitives.
    pub fn reflow(&self, mut measure: impl FnMut(&str) -> f32) -> Option<Vec<NativeLine<'_>>> {
        let mut lines = Vec::new();
        let mut start = 0;
        while start < self.text.len() {
            if lines.len() >= self.primitives.len() {
                return None;
            }
            let first = self.cells.partition_point(|cell| cell.byte < start);
            let mut lo = first;
            let mut hi = self.cells.len() + 1;
            // Probe locally before binary search. Long paragraphs should
            // never require shaping their full remaining suffix at each row.
            let mut probe = first + 1;
            let end_at = |index: usize| self.cells.get(index).map_or(self.text.len(), |c| c.byte);
            while lo + 1 < hi {
                let part = self.text.get(start..end_at(probe))?.trim_end_matches(' ');
                let width = measure(part);
                if !width.is_finite() || width <= 0.0 {
                    return None;
                }
                if width <= self.rect.width {
                    lo = probe;
                } else {
                    hi = probe;
                }
                probe = if hi > self.cells.len() {
                    (first + 2 * (lo - first)).min(self.cells.len())
                } else {
                    lo + (hi - lo) / 2
                };
            }
            if lo == first {
                return None;
            }
            let mut end = end_at(lo);
            if end < self.text.len()
                && !self.text[end..].starts_with(' ')
                && let Some(space) = self.text[start..end].rfind(' ')
            {
                end = start + space;
            }
            let text = self.text[start..end].trim_end_matches(' ');
            if text.is_empty() {
                return None;
            }
            let rect = NativeRect {
                y: self.rect.y + lines.len() as f32 * self.line_height,
                height: self.line_height,
                ..self.rect
            };
            lines.push(NativeLine {
                rect,
                text,
                start,
                cells: &self.cells,
            });
            start = self.text.len() - self.text[end..].trim_start_matches(' ').len();
        }
        Some(lines)
    }
}

impl NativeLine<'_> {
    /// Resolve a surface-local pixel through the host's visual clusters.
    /// Clusters can arrive in visual or logical order. Unpainted alignment
    /// space inside the line snaps to the nearest visual edge for dragging.
    pub fn hit_test(&self, x: f32, y: f32, clusters: &[NativeCluster]) -> Option<NativeTextHit> {
        let x = x - self.rect.x;
        if !(0.0..self.rect.width).contains(&x)
            || !(0.0..self.rect.height).contains(&(y - self.rect.y))
        {
            return None;
        }
        let cluster = clusters
            .iter()
            .filter(|c| {
                c.advance.start.is_finite()
                    && c.advance.end.is_finite()
                    && !c.advance.is_empty()
                    && !c.bytes.is_empty()
                    && self.text.get(c.bytes.clone()).is_some()
            })
            .min_by(|a, b| {
                let distance =
                    |c: &NativeCluster| (x - x.clamp(c.advance.start, c.advance.end)).abs();
                distance(a)
                    .total_cmp(&distance(b))
                    .then_with(|| b.advance.contains(&x).cmp(&a.advance.contains(&x)))
            })?;
        let fraction = ((x - cluster.advance.start)
            / (cluster.advance.end - cluster.advance.start))
            .clamp(0.0, 1.0);
        let fraction = if cluster.rtl {
            1.0 - fraction
        } else {
            fraction
        };
        let start = self.start + cluster.bytes.start;
        let end = self.start + cluster.bytes.end;
        let a = self
            .cells
            .partition_point(|c| c.byte <= start)
            .saturating_sub(1);
        let b = self.cells.partition_point(|c| c.byte < end);
        let covered = self.cells.get(a..b)?;
        let width: f32 = covered.iter().map(|c| f32::from(c.width)).sum();
        let mut offset = (fraction * width).min(width.next_down());
        for cell in covered {
            if offset < f32::from(cell.width) {
                return Some(NativeTextHit {
                    column: cell.column + offset as u16,
                    row: cell.row,
                    fraction: offset.fract(),
                });
            }
            offset -= f32::from(cell.width);
        }
        None
    }
}
