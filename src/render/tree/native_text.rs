//! Translate prose from formatted document lines, retaining the formatter's
//! decisions about tables, code, indentation and links. Compare with the
//! visible paint before promoting a line: clipped, highlighted or occluded
//! text must never resurrect hidden content.
use super::native_geometry::surface_rect;
use crate::{
    core::node::{NodeKind, NodeTree},
    host::{
        CellGrid, NativeAlign, NativeFont, NativePrimitive, NativeRect, NativeSpan,
        PresentationFrame,
    },
    style::{Color, Span, Style},
    widgets::document_view::node::VisualLineKind,
};

pub(super) fn collect(
    tree: &NodeTree,
    frame: &PresentationFrame<'_>,
    output: &mut [Vec<NativePrimitive>],
) {
    let cw = frame.cell_size.width as f32;
    let ch = frame.cell_size.height as f32;
    for node in tree.iter() {
        if !matches!(node.kind, NodeKind::Text(_) | NodeKind::DocumentView(_)) {
            continue;
        }
        let Some((index, bounds, clip)) = surface_rect(tree, node.id, frame) else {
            continue;
        };
        let surface = &frame.surfaces[index];
        let mut line = Line {
            grid: surface.cells,
            cw,
            ch,
            clip,
            output: &mut output[index],
            document: None,
        };
        match &node.kind {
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
                let skip = (((clip.y - y) / ch).floor().max(0.) as usize).min(count);
                let visible = ((clip.height / ch).ceil() as usize)
                    .saturating_add(1)
                    .min(count - skip);
                for (i, row) in doc
                    .visual_cache
                    .lines
                    .iter()
                    .skip(first + skip)
                    .take(visible)
                    .enumerate()
                {
                    let VisualLineKind::Text {
                        spans,
                        indent_cols,
                        links,
                        ..
                    } = &row.kind
                    else {
                        continue;
                    };
                    if !links.is_empty() || *indent_cols > layout.content_width {
                        continue;
                    }
                    let rect = NativeRect::new(
                        x + f32::from(*indent_cols) * cw,
                        y + (skip + i) as f32 * ch,
                        f32::from(layout.content_width - *indent_cols) * cw,
                        ch,
                    );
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
                    line.emit(rect, spans, Some(doc.doc_styles.code_inline_style), size);
                }
            }
            // Only replace an exact, single-line label. Preserve alignment, indicators,
            // glyph art, marquee and custom source rendering through the cell fallback.
            NodeKind::Text(label)
                if label.source.is_none() && node.rect.h == 1 && node.rect.w >= 3 =>
            {
                line.emit(bounds, &label.spans, None, 0.75);
            }
            _ => {}
        }
    }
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
    fn emit(&mut self, area: NativeRect, spans: &[Span], code: Option<Style>, scale: f32) {
        if area.x < self.clip.x
            || area.y < self.clip.y
            || area.y + self.ch > self.clip.y + self.clip.height
            || spans.is_empty()
            || spans.len() > 256
        {
            return;
        }
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        let label = text.trim();
        if label.is_empty()
            || label.len() > 16384
            || !label.chars().any(char::is_alphabetic)
            || label.chars().any(|c| {
                c.is_control() || matches!(c,'\u{2500}'..='\u{259f}'|'\u{e000}'..='\u{f8ff}')
            })
            || label.contains("   ")
        {
            return;
        }
        let row = (area.y / self.ch) as u16;
        let start = (area.x / self.cw) as u16;
        let end = (((area.x + area.width).min(self.clip.x + self.clip.width) / self.cw) as u16)
            .min(self.grid.width());
        let Some(left) = (start..end).find(|&x| {
            self.grid
                .cell(x, row)
                .is_some_and(|c| !c.symbol().trim().is_empty())
        }) else {
            return;
        };
        let mut pos = left;
        let mut offset = 0;
        let mut runs = Vec::<NativeSpan>::new();
        let mut mixed = false;
        let mut styles = spans.iter();
        let mut style_end = 0;
        let mut mono = false;
        let leading = text.len() - text.trim_start().len();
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
                || mods.underline.is_some()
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
                font: if mono {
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
        if runs.len() == 1 && first.font == NativeFont::Mono {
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
            // Recover the surface color from the unused part of the row.
            // A selection may cover even the first and last glyphs.
            let trailing = (pos < end)
                .then(|| self.grid.cell(pos, row))
                .flatten()
                .filter(|cell| cell.symbol().trim().is_empty())
                .map(|cell| cell.bg());
            Some(
                trailing
                    .or_else(|| self.document.and_then(|(bg, _)| bg))
                    .unwrap_or(Color::Reset),
            )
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
            align: NativeAlign::Left,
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
            .emit(area, &[Span::new("界 a")], None, 0.78);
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
