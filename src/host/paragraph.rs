//! Optional proportional layout over the same source cells used by the terminal.

use std::{ops::Range, sync::Arc};

use crate::style::Color;

use super::{CellGrid, NativeFont, NativePrimitive, NativeRect, NativeSpan, PixelSize};

/// A visible part of a soft-wrapped paragraph in a [`Surface`](super::Surface).
/// Draw either the reflowed lines or the original primitives, suppressing the
/// same fallback glyphs. The surface's outer clip applies to both.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeParagraph {
    /// Indices of the original lines in [`Surface::primitives`](super::Surface::primitives).
    pub primitives: Range<usize>,
    /// Available surface-local pixels. Reflow never enlarges this box.
    pub rect: NativeRect,
    /// Surface-local clip for the whole paragraph.
    pub clip: NativeRect,
    /// When present, cover the source highlights with this color throughout
    /// [`Self::rect`] before drawing the new lines, including any unused rows.
    pub backdrop: Option<Color>,
    /// First run. For mixed styles use [`Self::reflow_styled`].
    pub style: NativeSpan,
    /// Font size in physical pixels.
    pub size: f32,
    source: Arc<Source>,
    spans: Vec<NativeSpan>,
    line_height: f32,
}

#[derive(Clone, Debug, PartialEq)]
struct Source {
    text: String,
    cells: Vec<SourceCell>,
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
    /// Surface-local clip, intersected with this line's allocation.
    pub clip: NativeRect,
    /// Complete style runs, starting at byte zero of [`Self::text`].
    pub spans: Vec<NativeSpan>,
    map: NativeHitMap,
}

/// A line's mapping back to the original surface, retained independently of
/// the borrowed frame. All lines share their paragraph's source storage.
#[derive(Clone, Debug, PartialEq)]
pub struct NativeHitMap {
    rect: NativeRect,
    bytes: Range<usize>,
    source: Arc<Source>,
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
        let mut text = String::new();
        let mut cells = Vec::new();
        let mut runs = Vec::<NativeSpan>::new();
        let mut spare_bg = None;
        let mut base_bg = None;
        let mut font_size = None;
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
                font,
                backdrop,
                spans,
                ..
            } = line
            else {
                return None;
            };
            if ink.x != rect.x
                || ink.y != rect.y + i as f32 * ch
                || ink.width > rect.width
                || rect.intersection(*clip) != rect
                || font_size.is_some_and(|prev| prev != *size)
                || !gap.chars().all(|c| c == ' ')
            {
                return None;
            }
            font_size = Some(*size);
            base_bg = base_bg.or(*backdrop);
            // A fragment may begin halfway through a paragraph. Its preceding
            // gap belongs to the break above the visible area.
            if i != 0 {
                text.push_str(gap);
            }
            let start = text.len();
            text.push_str(label);
            text.extend(std::iter::repeat_n(' ', trailing));
            let row = first.checked_add(u16::try_from(i).ok()?)?;
            let mut column = left;
            let mut byte = start;
            let mut style = NativeSpan {
                start: 0,
                color: *color,
                font: *font,
                bold: *bold,
                italic: *italic,
                background: None,
            };
            let mut changes = spans.iter().peekable();
            // The final paint, including any selection, is authoritative. A
            // longer line may occupy spare cells only over a uniform backdrop.
            while column < right {
                let source = grid.cell(column, row)?;
                if source.is_transparent() || source.width() == 0 {
                    return None;
                }
                if byte < text.len() {
                    let glyph = source.symbol();
                    if glyph.is_empty() || !text[byte..].starts_with(glyph) {
                        return None;
                    }
                    while let Some(run) = changes.next_if(|s| s.start as usize <= byte - start) {
                        style = *run;
                    }
                    let run = NativeSpan {
                        start: u32::try_from(byte).ok()?,
                        background: Some(source.bg()),
                        ..style
                    };
                    if runs.last().is_none_or(|last| {
                        NativeSpan {
                            start: run.start,
                            ..*last
                        } != run
                    }) {
                        runs.push(run);
                    }
                    cells.push(SourceCell {
                        byte,
                        column,
                        row,
                        width: source.width(),
                    });
                    byte += glyph.len();
                } else {
                    if source.symbol() != " "
                        || source.hyperlink().is_some()
                        || source.modifiers().reverse
                        || spare_bg.is_some_and(|bg| bg != source.bg())
                    {
                        return None;
                    }
                    spare_bg = Some(source.bg());
                }
                column = column.checked_add(source.width())?;
            }
            if byte != text.len() || column != right {
                return None;
            }
        }
        let background = spare_bg.or(base_bg).or(runs.first()?.background)?;
        let mut backdrop = None;
        for span in &mut runs {
            if span.background == Some(background) {
                span.background = None;
            } else {
                backdrop = Some(background);
            }
        }
        Some(Self {
            primitives,
            rect,
            clip: rect,
            source: Arc::new(Source { text, cells }),
            style: *runs.first()?,
            size: font_size?,
            spans: runs,
            backdrop,
            line_height: ch,
        })
    }

    // A pane already sends the text, styles and cells. Only the spaces
    // suppressed by wrapping and trimming are missing from the line paint.
    #[cfg(feature = "native-pane")]
    pub(super) fn pane_breaks(&self, lines: &[NativePrimitive]) -> Option<Vec<(u16, u16)>> {
        let mut end = 0;
        let mut breaks = Vec::with_capacity(lines.len());
        for (row, line) in self.source.cells.chunk_by(|a, b| a.row == b.row).zip(lines) {
            let NativePrimitive::Text { text, .. } = line else {
                return None;
            };
            let start = row.first()?.byte;
            let gap = start.checked_sub(end)?;
            let ink_end = start.checked_add(text.len())?;
            // Trailing spaces are ASCII cells. The final glyph of the ink
            // itself may span several bytes, so use its known text length.
            end = ink_end.max(row.last()?.byte + 1);
            breaks.push((u16::try_from(gap).ok()?, u16::try_from(end - ink_end).ok()?));
        }
        (breaks.len() == lines.len()).then_some(breaks)
    }

    /// The visible source text with suppressed wrap spaces restored.
    pub fn text(&self) -> &str {
        &self.source.text
    }

    /// Measure uniform prose in [`Self::style`] at [`Self::size`]. Returns
    /// `None` if the host would need to account for different styles or
    /// replace highlights. See [`Self::reflow_styled`] for those cases.
    pub fn reflow(&self, mut measure: impl FnMut(&str) -> f32) -> Option<Vec<NativeLine<'_>>> {
        if self.spans.len() != 1 || self.backdrop.is_some() {
            return None;
        }
        self.reflow_styled(|text, _| measure(text))
    }

    fn line_spans(&self, start: usize, len: usize, out: &mut Vec<NativeSpan>) {
        let first = self.spans.partition_point(|s| s.start as usize <= start) - 1;
        out.clear();
        for span in &self.spans[first..] {
            let offset = (span.start as usize).saturating_sub(start);
            if offset >= len {
                break;
            }
            out.push(NativeSpan {
                start: offset as u32,
                ..*span
            });
        }
    }

    /// Measure natural, uncompressed widths in physical pixels at [`Self::size`].
    /// Each probe receives the line's UTF-8 text and complete runs starting at
    /// byte zero. Prose wraps at spaces. Monospaced code preserves every space
    /// and breaks only at source glyph boundaries.
    /// On invalid measurements or overflow use the original primitives.
    pub fn reflow_styled(
        &self,
        mut measure: impl FnMut(&str, &[NativeSpan]) -> f32,
    ) -> Option<Vec<NativeLine<'_>>> {
        let Source {
            text: source,
            cells,
        } = &*self.source;
        let preformatted = self.spans.iter().all(|span| span.font == NativeFont::Mono);
        let slice = |start, end| {
            let text = &source[start..end];
            if preformatted {
                text
            } else {
                text.trim_end_matches(' ')
            }
        };
        let mut spans = Vec::new();
        let mut lines = Vec::new();
        let mut start = 0;
        while start < source.len() {
            if lines.len() >= self.primitives.len() {
                return None;
            }
            let first = cells.partition_point(|cell| cell.byte < start);
            let mut lo = first;
            let mut hi = cells.len() + 1;
            // Probe locally before binary search. Long paragraphs should
            // never require shaping their full remaining suffix at each row.
            let mut probe = first + 1;
            let end_at = |index: usize| cells.get(index).map_or(source.len(), |c| c.byte);
            while lo + 1 < hi {
                let part = slice(start, end_at(probe));
                self.line_spans(start, part.len(), &mut spans);
                let width = measure(part, &spans);
                if !width.is_finite() || width <= 0.0 {
                    return None;
                }
                if width <= self.rect.width {
                    lo = probe;
                } else {
                    hi = probe;
                }
                probe = if hi > cells.len() {
                    (first + 2 * (lo - first)).min(cells.len())
                } else {
                    lo + (hi - lo) / 2
                };
            }
            if lo == first {
                return None;
            }
            let mut end = end_at(lo);
            if !preformatted
                && end < source.len()
                && !source[end..].starts_with(' ')
                && let Some(space) = source[start..end].rfind(' ')
            {
                end = start + space;
            }
            let text = slice(start, end);
            if text.is_empty() {
                return None;
            }
            let rect = NativeRect {
                y: self.rect.y + lines.len() as f32 * self.line_height,
                height: self.line_height,
                ..self.rect
            };
            self.line_spans(start, text.len(), &mut spans);
            // Contextual shaping and ligatures can change the width at the
            // chosen word boundary, which need not have been probed.
            let width = measure(text, &spans);
            if !width.is_finite() || width <= 0.0 || width > rect.width {
                return None;
            }
            let clip = rect.intersection(self.clip);
            lines.push(NativeLine {
                rect,
                clip,
                text,
                spans: std::mem::take(&mut spans),
                map: NativeHitMap {
                    rect: clip,
                    source: self.source.clone(),
                    bytes: start..start + text.len(),
                },
            });
            start = if preformatted {
                end
            } else {
                source.len() - source[end..].trim_start_matches(' ').len()
            };
        }
        Some(lines)
    }
}

impl NativeLine<'_> {
    /// Underlined glyphs as UTF-8 byte ranges, underline styles and colors.
    /// Pass the cells of the surface that produced the line. A reset color
    /// follows the current text color.
    pub fn underlines<'a>(
        &'a self,
        grid: CellGrid<'a>,
    ) -> impl Iterator<Item = (Range<usize>, crate::UnderlineStyle, Color)> + 'a {
        let start = self.map.bytes.start;
        let cells = &self.map.source.cells;
        cells[cells.partition_point(|c| c.byte < start)..]
            .iter()
            .take_while(|c| c.byte < self.map.bytes.end)
            .filter_map(move |c| {
                let cell = grid.cell(c.column, c.row)?;
                let byte = c.byte - start;
                Some((
                    byte..byte + cell.symbol().len(),
                    cell.modifiers().underline?,
                    cell.underline_color(),
                ))
            })
    }

    /// Resolve a surface-local pixel through the host's visual clusters.
    /// Clusters can arrive in visual or logical order. Unpainted alignment
    /// space inside the line snaps to the nearest visual edge for dragging.
    pub fn hit_test(&self, x: f32, y: f32, clusters: &[NativeCluster]) -> Option<NativeTextHit> {
        self.map.hit_test(x, y, clusters)
    }

    /// Retain the mapping alongside the host's final shaped clusters.
    pub fn hit_map(&self) -> NativeHitMap {
        self.map.clone()
    }
}

impl NativeHitMap {
    /// Trailing edge of the final logical character. Use this for unused
    /// rows below the last reflowed line, including in right-to-left text.
    pub fn end_hit(&self) -> NativeTextHit {
        let cells = &self.source.cells;
        let end = cells.partition_point(|cell| cell.byte < self.bytes.end);
        // Only non-empty lines of complete source cells can produce a map.
        let last = &cells[end - 1];
        NativeTextHit {
            column: last.column + (last.width - 1),
            row: last.row,
            fraction: 1.0_f32.next_down(),
        }
    }

    /// Resolve hits just like [`NativeLine::hit_test`], after the frame is released.
    pub fn hit_test(&self, x: f32, y: f32, clusters: &[NativeCluster]) -> Option<NativeTextHit> {
        let text = &self.source.text[self.bytes.clone()];
        let cells = &self.source.cells;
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
                    && text.get(c.bytes.clone()).is_some()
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
        let start = self.bytes.start + cluster.bytes.start;
        let end = self.bytes.start + cluster.bytes.end;
        let a = cells.partition_point(|c| c.byte <= start).saturating_sub(1);
        let b = cells.partition_point(|c| c.byte < end);
        let covered = cells.get(a..b)?;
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
