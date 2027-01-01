//! Translate prose from formatted document lines, retaining the formatter's
//! decisions about tables, code, indentation and links. Compare with the
//! visible paint before promoting a line: clipped, highlighted or occluded
//! text must never resurrect hidden content.
use super::native_geometry::surface_rect;
use crate::widgets::{
    internal::ListNode,
    list::{ListRows, utils},
};
use crate::{
    core::node::{NodeKind, NodeTree},
    host::{
        CellGrid, NativeAlign, NativeFont, NativePrimitive, NativeRect, NativeSpan,
        PresentationFrame,
    },
    style::{Color, Span, Style},
    widgets::document_view::node::VisualLineKind,
};
use unicode_width::UnicodeWidthStr;

pub(super) fn collect(
    tree: &NodeTree,
    frame: &PresentationFrame<'_>,
    output: &mut [super::NativeDrawing],
    native_text: bool,
    paragraphs: bool,
    native_links: bool,
) {
    let cw = frame.cell_size.width as f32;
    let ch = frame.cell_size.height as f32;
    for node in tree.iter() {
        let eligible = match node.kind {
            NodeKind::DocumentView(_) => true,
            NodeKind::Text(_) | NodeKind::List(_) | NodeKind::Checkbox(_) => native_text,
            _ => false,
        };
        if !eligible {
            continue;
        }
        let Some((index, bounds, clip)) = surface_rect(tree, node.id, frame) else {
            continue;
        };
        let surface = &frame.surfaces[index];
        let drawing = &mut output[index];
        let mut line = Line {
            grid: surface.cells,
            cw,
            ch,
            clip,
            output: &mut drawing.primitives,
            document: None,
        };
        match &node.kind {
            NodeKind::List(list) => {
                let scroll = surface.native_scroll.filter(|_| {
                    matches!(surface.native_owner,
                    Some(crate::app::presentation::OverlaySurfaceKey::Scroll(id)) if id == node.id)
                });
                let (area, first) = if let Some(plan) = scroll {
                    // Overscan above a list includes the entire preceding item.
                    (
                        bounds,
                        list.offset.saturating_sub(usize::from(plan.extra_top > 0)),
                    )
                } else {
                    let inner = list.content_rect(
                        node.rect,
                        tree.ancestor_frame_integrated_vscrollbar_x(node.parent),
                    );
                    (
                        NativeRect::new(
                            bounds.x + (f32::from(inner.x) - f32::from(node.rect.x)) * cw,
                            bounds.y + (f32::from(inner.y) - f32::from(node.rect.y)) * ch,
                            f32::from(inner.w) * cw,
                            f32::from(inner.h) * ch,
                        ),
                        list.offset,
                    )
                };
                line.list(
                    area,
                    list,
                    first,
                    scroll.is_none() && list.show_scroll_indicators,
                );
            }
            NodeKind::Checkbox(check) => {
                if let Some(label) = &check.label {
                    let left = (f32::from(check.padding.left)
                        + f32::from(check.variant.width())
                        + f32::from(check.gap))
                        * cw;
                    let width = bounds.width - left - f32::from(check.padding.right) * cw;
                    let rect = NativeRect::new(
                        bounds.x + left,
                        bounds.y + f32::from(check.padding.top) * ch,
                        width,
                        ch,
                    );
                    line.emit(rect, &[Span::new(label.clone())], None, 0.73, Column::Text);
                }
            }
            NodeKind::DocumentView(doc)
                if doc.table_rect_selection.is_none()
                    && doc.h_scroll_offset == 0
                    && !doc.line_numbers
                    && doc.gutter_lines.is_none() =>
            {
                line.document = Some((
                    doc.style.bg.and_then(|paint| {
                        if let crate::style::Paint::Solid(bg) = paint {
                            Some(bg)
                        } else {
                            None
                        }
                    }),
                    doc.selection_anchor
                        .is_some_and(|a| a != doc.selection_cursor),
                ));
                let layout = doc.content_layout(node.rect.inner(doc.border, doc.padding));
                let mut x =
                    bounds.x + (i32::from(layout.content_x) - i32::from(node.rect.x)) as f32 * cw;
                let mut y =
                    bounds.y + (i32::from(layout.content_y) - i32::from(node.rect.y)) as f32 * ch;
                let mut first = doc.scroll_offset;
                let mut count = usize::from(layout.content_height);
                if let Some(plan) = surface.native_scroll
                    && matches!(surface.native_owner,
                    Some(crate::app::presentation::OverlaySurfaceKey::Scroll(id)) if id==node.id)
                {
                    x = 0.;
                    y = 0.;
                    first = first.saturating_sub(usize::from(plan.extra_top));
                    count = usize::from(surface.cells.height());
                }
                let skip = (((clip.y - y) / ch).ceil().max(0.) as usize).min(count);
                let end = (((clip.y + clip.height - y) / ch).floor().max(0.) as usize).min(count);
                let visible = end.saturating_sub(skip);
                // The compositor can move the same scroll buffer without
                // repainting. Keep the two rows that can slide through the
                // clip tied to their source cells, including overscan.
                let can_reflow = |top: f32| {
                    paragraphs
                        && surface.native_scroll.is_none_or(|plan| {
                            plan.extra_left == 0
                                && plan.extra_right == 0
                                && top >= ch
                                && top + ch < f32::from(surface.cells.height()) * ch
                        })
                };
                let mut paragraph_start = None;
                for (i, row) in doc
                    .visual_cache
                    .lines
                    .iter()
                    .skip(first + skip)
                    .take(visible)
                    .enumerate()
                {
                    let top = y + (skip + i) as f32 * ch;
                    let allow_links = native_links && can_reflow(top);
                    let (spans, indent, width, column) = match &row.kind {
                        VisualLineKind::Text {
                            spans,
                            indent_cols,
                            links,
                            ..
                        } if links.is_empty() || allow_links => (
                            spans,
                            *indent_cols,
                            layout.content_width.saturating_sub(*indent_cols),
                            if links.is_empty() {
                                Column::Text
                            } else {
                                Column::Link
                            },
                        ),
                        VisualLineKind::CodeLine {
                            spans,
                            indent_cols,
                            left_inset,
                            rect_width,
                            number: None,
                            ..
                        } if can_reflow(top) => {
                            // Decorated fences mirror their inset on the right.
                            let right = if doc.code_block_padding
                                == crate::widgets::CodeBlockPadding::None
                                && doc.code_block_header == crate::widgets::CodeBlockHeader::None
                                && matches!(doc.code_block_width, crate::Length::Flex(_))
                            {
                                0
                            } else {
                                *left_inset
                            };
                            (
                                spans,
                                indent_cols.saturating_add(*left_inset),
                                rect_width.saturating_sub(*left_inset).saturating_sub(right),
                                Column::Code,
                            )
                        }
                        _ => {
                            paragraph_start = None;
                            continue;
                        }
                    };
                    let row_index = first + skip + i;
                    let rect = NativeRect::new(
                        x + f32::from(indent) * cw,
                        top,
                        f32::from(width.min(layout.content_width.saturating_sub(indent))) * cw,
                        ch,
                    );
                    if can_reflow(top) && paragraph_start.is_none() {
                        paragraph_start = Some((row_index, line.output.len()));
                    }
                    let code = matches!(column, Column::Code);
                    let heading = spans.first().and_then(|s| {
                        doc.doc_styles
                            .heading_styles
                            .iter()
                            .position(|style| !style.is_empty() && *style == s.style)
                    });
                    let size = match heading {
                        Some(0) => 0.95,
                        Some(_) => 0.88,
                        None => 0.78,
                    };
                    line.emit(
                        rect,
                        spans,
                        Some(doc.doc_styles.code_inline_style),
                        if code { 0.78 } else { size },
                        column,
                    );
                    let Some((start, op)) = paragraph_start else {
                        continue;
                    };
                    let rows = &doc.visual_cache.lines;
                    // Stop at the visible boundary even when the next
                    // source row continues this paragraph offscreen.
                    if i + 1 < visible
                        && can_reflow(rect.y + ch)
                        && rows.get(row_index + 1).is_some_and(|next| {
                            next.source_line == row.source_line
                                && match &next.kind {
                                    VisualLineKind::Text {
                                        continuation: true,
                                        links,
                                        indent_cols,
                                        ..
                                    } => {
                                        !code
                                            && (links.is_empty() || native_links)
                                            && *indent_cols == indent
                                    }
                                    VisualLineKind::CodeLine { number: None, .. } => code,
                                    _ => false,
                                }
                        })
                    {
                        continue;
                    }
                    paragraph_start = None;
                    let source = &rows[start..=row_index];
                    let linked = native_links && source.iter().any(|r| matches!(&r.kind, VisualLineKind::Text { links, .. } if !links.is_empty()));
                    // Keep the cell underline if any part of a link can't be promoted.
                    if line.output.len() - op != source.len() {
                        if linked {
                            line.output.truncate(op);
                        }
                        continue;
                    }
                    let count = source.len();
                    if count < 2 && !linked && !code {
                        continue;
                    }
                    let gaps = source.iter().map(|r| {
                        if code {
                            return Some(("", 0));
                        }
                        let VisualLineKind::Text {
                            spans, wrap_gap, ..
                        } = &r.kind
                        else {
                            return None;
                        };
                        // A soft break can leave one or more spaces in the
                        // preceding row. Line::emit trims these off the ink,
                        // while wrap_gap records only the skipped spaces.
                        let content = spans.iter().flat_map(|span| span.content.chars());
                        if r.source_line != row.source_line
                            || content.clone().next().is_some_and(char::is_whitespace)
                        {
                            return None;
                        }
                        let mut trailing = 0;
                        for c in content.rev().take_while(|c| c.is_whitespace()) {
                            if c != ' ' {
                                return None;
                            }
                            trailing += 1;
                        }
                        Some((wrap_gap.as_deref().unwrap_or_default(), trailing))
                    });
                    let area = NativeRect {
                        y: rect.y - (count - 1) as f32 * ch,
                        height: count as f32 * ch,
                        ..rect
                    }
                    .intersection(clip);
                    if let Some(paragraph) = crate::host::NativeParagraph::from_rows(
                        op..line.output.len(),
                        &line.output[op..],
                        gaps,
                        area,
                        line.grid,
                        frame.cell_size,
                    ) {
                        drawing.paragraphs.push(paragraph);
                    } else if linked {
                        line.output.truncate(op);
                    }
                }
            }
            // Only replace an exact, single-line label. Preserve alignment, indicators,
            // glyph art, marquee and custom source rendering through the cell fallback.
            NodeKind::Text(label)
                if !label.presentation.preserve_cells
                    && label.source.is_none()
                    && node.rect.h == 1
                    && node.rect.w >= 3 =>
            {
                line.emit(bounds, &label.spans, None, 0.75, Column::Text);
            }
            _ => {}
        }
    }
}

enum Column {
    Text,
    Link,
    Code,
    ListLabel,
    ListDescription,
}

struct Line<'a, 'b> {
    grid: CellGrid<'a>,
    cw: f32,
    ch: f32,
    clip: NativeRect,
    output: &'b mut Vec<NativePrimitive>,
    document: Option<(Option<Color>, bool)>,
}
impl Line<'_, '_> {
    // Keep the label and the trailing description as independent shaped runs.
    // The grid determines the actual bounds, including gutters, caps and insets.
    fn list(&mut self, area: NativeRect, list: &ListNode, offset: usize, indicators: bool) {
        let rows = (area.height / self.ch) as usize;
        let (start, end, top, bottom) = utils::calc_list_window_for_items_with_indicators(
            offset,
            &list.items,
            rows,
            indicators,
        );
        let mut row = usize::from(top);
        for item in list.items.iter_from(start).take(end - start) {
            if item.rule.is_none() && item.content.is_none() {
                let primary = (item.spans.as_slice(), item.description_spans.as_slice());
                let extra = item
                    .extra_lines
                    .iter()
                    .map(|l| (l.spans.as_slice(), l.description_spans.as_slice()));
                for (i, (label, description)) in std::iter::once(primary).chain(extra).enumerate() {
                    if row + i >= rows.saturating_sub(usize::from(bottom)) {
                        return;
                    }
                    let rect = NativeRect::new(
                        area.x,
                        area.y + (row + i) as f32 * self.ch,
                        area.width,
                        self.ch,
                    );
                    self.emit(rect, label, None, 0.73, Column::ListLabel);
                    self.emit(rect, description, None, 0.73, Column::ListDescription);
                }
            }
            row += utils::list_item_height(item);
        }
    }

    fn emit(
        &mut self,
        area: NativeRect,
        spans: &[Span],
        code: Option<Style>,
        scale: f32,
        column: Column,
    ) {
        if area.x < self.clip.x
            || area.y < self.clip.y
            || area.y + self.ch > self.clip.y + self.clip.height
            || spans.is_empty()
            || spans.len() > 256
        {
            return;
        }
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        let preformatted = matches!(column, Column::Code);
        let label = if preformatted {
            text.as_str()
        } else {
            text.trim()
        };
        if label.is_empty()
            || label.len() > 16384
            || (!preformatted && !label.chars().any(char::is_alphabetic))
            || label.chars().any(|c| {
                c.is_control()
                    || matches!(c, '\u{2500}'..='\u{259f}')
                    || crate::utils::text::is_private_use(c)
            })
            || (!preformatted && label.contains("   "))
        {
            return;
        }
        let row = (area.y / self.ch) as u16;
        let start = (area.x / self.cw) as u16;
        let end = (((area.x + area.width).min(self.clip.x + self.clip.width) / self.cw) as u16)
            .min(self.grid.width());
        let mut columns = start..end;
        // Look past list markers, but never shape a truncated or covered caption.
        // Match every glyph below before replacing anything in the grid.
        let left = match column {
            Column::Code => Some(start),
            Column::Text | Column::Link => columns.find(|&x| {
                self.grid
                    .cell(x, row)
                    .is_some_and(|c| !c.symbol().trim().is_empty())
            }),
            Column::ListLabel => columns.find(|&x| {
                self.grid
                    .cell(x, row)
                    .is_some_and(|c| !c.is_continuation() && label.starts_with(c.symbol()))
            }),
            Column::ListDescription => columns
                .rfind(|&x| {
                    self.grid
                        .cell(x, row)
                        .is_some_and(|c| !c.is_continuation() && label.ends_with(c.symbol()))
                })
                .and_then(|x| {
                    (x + self.grid.cell(x, row)?.width())
                        .checked_sub(u16::try_from(label.width()).ok()?)
                }),
        };
        let Some(left) = left.filter(|&x| x >= start) else {
            return;
        };
        let mut pos = left;
        let mut offset = 0;
        let mut runs = Vec::<NativeSpan>::new();
        let mut mixed = false;
        let mut styles = spans.iter();
        let mut style_end = 0;
        let mut mono = false;
        let leading = if preformatted {
            0
        } else {
            text.len() - text.trim_start().len()
        };
        while pos < end && offset < label.len() {
            let Some(cell) = self.grid.cell(pos, row) else {
                return;
            };
            let glyph = cell.symbol();
            let mods = cell.modifiers();
            if glyph.is_empty()
                || cell.width() == 0
                || cell.is_transparent()
                || mods.reverse
                || (mods.underline.is_some() && !matches!(column, Column::Link))
                || mods.strikethrough
                || mods.hidden
                || cell.hyperlink().is_some()
                || !label[offset..].starts_with(glyph)
            {
                return;
            }
            mixed |= runs
                .first()
                .is_some_and(|run| run.background != Some(cell.bg()));
            while style_end <= offset + leading {
                let Some(span) = styles.next() else { return };
                mono = code.is_some_and(|s| !s.is_empty() && s == span.style);
                style_end += span.content.len();
            }
            let mut ink = cell.fg();
            if mods.dim && !matches!(ink, Color::Reset) {
                ink = ink.dim_by(0.35);
            }
            let run = NativeSpan {
                start: offset as u32,
                color: ink,
                background: Some(cell.bg()),
                bold: mods.bold,
                italic: mods.italic,
                font: if preformatted || mono {
                    NativeFont::Mono
                } else {
                    NativeFont::Sans
                },
            };
            if runs.last().is_none_or(|last| {
                NativeSpan {
                    start: run.start,
                    ..*last
                } != run
            }) {
                if runs.len() >= 256 {
                    return;
                }
                runs.push(run);
            }
            offset += glyph.len();
            pos = pos.saturating_add(cell.width());
        }
        if offset != label.len() || pos > end {
            return;
        }
        let Some(first) = runs.first().copied() else {
            return;
        };
        if !preformatted && runs.len() == 1 && first.font == NativeFont::Mono {
            return;
        }
        let rect = NativeRect::new(
            f32::from(left) * self.cw,
            area.y,
            f32::from(pos - left) * self.cw,
            self.ch,
        );
        if self.output.iter().any(|p| match p {
            NativePrimitive::Text {
                replace: Some(r), ..
            }
            | NativePrimitive::Box {
                replace: Some(r), ..
            } => {
                let overlap = r.intersection(rect);
                overlap.width > 0.0 && overlap.height > 0.0
            }
            _ => false,
        }) {
            return;
        }
        let backdrop = if mixed || self.document.is_some_and(|(_, selected)| selected) {
            // The spare space on a shaped description is to its left. Read the
            // gap inside the row, not a trailing cap or an unrelated surface.
            let gap = if matches!(column, Column::ListDescription) {
                (left > start).then(|| left - 1)
            } else {
                (pos < end).then_some(pos)
            };
            let background = gap
                .and_then(|x| self.grid.cell(x, row))
                .filter(|cell| {
                    !cell.is_transparent() && cell.symbol() == " " && !cell.modifiers().reverse
                })
                .map(|cell| cell.bg());
            match (background, self.document) {
                (Some(bg), _) => Some(bg),
                (None, Some((bg, _))) => Some(bg.unwrap_or(Color::Reset)),
                (None, None) => return,
            }
        } else {
            runs.remove(0);
            for span in &mut runs {
                span.background = None;
            }
            None
        };
        self.output.push(NativePrimitive::Text {
            backdrop,
            rect,
            clip: self.clip,
            text: label.to_owned(),
            color: first.color,
            font: first.font,
            size: (self.ch * scale).max(1.0),
            bold: first.bold,
            italic: first.italic,
            align: if matches!(column, Column::ListDescription) {
                NativeAlign::Right
            } else {
                NativeAlign::Left
            },
            replace: Some(rect),
            spans: runs,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{buffer::Buffer, common::to_cell_color, layout::Rect, style::Style as Ink};

    #[test]
    fn trailing_highlight_uses_the_row_background_or_preserves_the_cells() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 4, 1));
        let base = Ink::new().bg(to_cell_color(Color::Blue));
        buffer.put(0, 0, " ", 1, base);
        buffer.put(1, 0, "F", 1, base);
        buffer.put(2, 0, "1", 1, base.bg(to_cell_color(Color::Red)));
        buffer.put(3, 0, "2", 1, base);
        for (start, expected) in [(0., true), (10., false)] {
            let area = NativeRect::new(start, 0., 40. - start, 20.);
            let mut output = Vec::new();
            Line {
                grid: CellGrid::new(&buffer),
                cw: 10.,
                ch: 20.,
                clip: area,
                output: &mut output,
                document: None,
            }
            .emit(
                area,
                &[Span::new("F12")],
                None,
                0.73,
                Column::ListDescription,
            );
            if expected {
                assert!(matches!(
                    output.as_slice(),
                    [NativePrimitive::Text {
                        backdrop: Some(Color::Blue),
                        align: NativeAlign::Right,
                        ..
                    }]
                ));
            } else {
                assert!(output.is_empty());
            }
        }
    }

    #[test]
    fn selection_tracks_shaped_clusters_without_resurrecting_covered_text() {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 5, 1));
        let base = Ink::new().bg(to_cell_color(Color::Black));
        let highlight = base.bg(to_cell_color(Color::Blue));
        buffer.put(0, 0, "界", 2, base);
        buffer.put(2, 0, " ", 1, highlight);
        buffer.put(3, 0, "a", 1, highlight);
        buffer.put(4, 0, " ", 1, base);

        let area = NativeRect::new(0., 0., 50., 19.);
        fn collect_line(grid: CellGrid<'_>, area: NativeRect) -> Vec<NativePrimitive> {
            let mut output = Vec::new();
            Line {
                grid,
                cw: 10.,
                ch: 19.,
                clip: area,
                output: &mut output,
                document: Some((None, true)),
            }
            .emit(area, &[Span::new("界 a")], None, 0.78, Column::Text);
            output
        }
        let output = collect_line(CellGrid::new(&buffer), area);
        let [
            NativePrimitive::Text {
                spans, backdrop, ..
            },
        ] = output.as_slice()
        else {
            panic!("expected one shaped line");
        };
        assert_eq!(*backdrop, Some(Color::Black));
        assert_eq!(spans[0].background, Some(Color::Black));
        assert_eq!(
            (spans[1].start, spans[1].background),
            (3, Some(Color::Blue))
        );

        buffer.put(3, 0, "x", 1, base);
        assert!(collect_line(CellGrid::new(&buffer), area).is_empty());
    }
}
