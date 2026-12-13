//! Operations on a clipped region of a frame.

use unicode_segmentation::UnicodeSegmentation;

use super::buffer::{Buffer, TextRun};
use super::layout::{Alignment, Rect};
use super::style::{Color, Style};
use super::text::{Line, Text};
use crate::style::BorderStyle;

pub(crate) trait Widget {
    fn render(self, area: Rect, buf: &mut Buffer);
}

pub(crate) struct Clear;

impl Widget for Clear {
    fn render(self, area: Rect, buf: &mut Buffer) {
        buf.clear(area);
    }
}

bitflags::bitflags! {
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub(crate) struct Borders: u8 {
        const TOP = 1;
        const RIGHT = 2;
        const BOTTOM = 4;
        const LEFT = 8;
        const ALL = 15;
    }
}

#[derive(Default)]
pub(crate) struct Block<'a> {
    style: Style,
    borders: Borders,
    border_style: BorderStyle,
    border_color: Option<Color>,
    title: Option<Line<'a>>,
}

impl<'a> Block<'a> {
    pub(crate) fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub(crate) fn borders(mut self, borders: Borders, style: BorderStyle) -> Self {
        self.borders = borders;
        self.border_style = style;
        self
    }

    pub(crate) fn border_color(mut self, color: Option<Color>) -> Self {
        self.border_color = color;
        self
    }

    pub(crate) fn title(mut self, title: impl Into<Line<'a>>) -> Self {
        self.title = Some(title.into());
        self
    }
}

impl Widget for Block<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        buf.set_style(area, self.style);
        if self.borders.is_empty() && self.title.is_none() {
            return;
        }

        let glyphs = self.border_style.glyphs();
        let top = self.borders.contains(Borders::TOP);
        let bottom = self.borders.contains(Borders::BOTTOM);
        let left = self.borders.contains(Borders::LEFT);
        let right = self.borders.contains(Borders::RIGHT);
        let x0 = area.x;
        let x1 = area.right() - 1;
        let y0 = area.y;
        let y1 = area.bottom() - 1;

        // Corners require both incident edges. When edges coincide in a
        // one-cell region the top and left edges take precedence.
        let rows = (y0 + u16::from(top))..(area.bottom() - u16::from(bottom));
        if right {
            buf.repeat_symbol(
                rows.clone().map(|y| (x1, y)),
                glyphs.right,
                self.border_color,
            );
        }
        if left {
            buf.repeat_symbol(rows.map(|y| (x0, y)), glyphs.left, self.border_color);
        }
        let start = x0 + u16::from(left);
        let end = area.right() - u16::from(right);
        for (draw, y, edge, first, last) in [
            (
                bottom,
                y1,
                glyphs.bottom,
                glyphs.bottom_left,
                glyphs.bottom_right,
            ),
            (top, y0, glyphs.top, glyphs.top_left, glyphs.top_right),
        ] {
            if !draw {
                continue;
            }
            buf.repeat_symbol((start..end).map(|x| (x, y)), edge, self.border_color);
            if right {
                buf.repeat_symbol(std::iter::once((x1, y)), last, self.border_color);
            }
            if left {
                buf.repeat_symbol(std::iter::once((x0, y)), first, self.border_color);
            }
        }

        if let Some(title) = self.title
            && start < end
        {
            buf.set_line(start, y0, &title, end - start);
        }
    }
}

pub(crate) struct Paragraph<'a> {
    text: Text<'a>,
    style: Style,
    alignment: Alignment,
    scroll: (u16, u16),
}

impl<'a> Paragraph<'a> {
    pub(crate) fn new(text: impl Into<Text<'a>>) -> Self {
        Self {
            text: text.into(),
            style: Style::default(),
            alignment: Alignment::Left,
            scroll: (0, 0),
        }
    }

    pub(crate) fn style(mut self, style: Style) -> Self {
        self.style = style;
        self
    }

    pub(crate) fn scroll(mut self, scroll: (u16, u16)) -> Self {
        self.scroll = scroll;
        self
    }

    pub(crate) fn alignment(mut self, alignment: Alignment) -> Self {
        self.alignment = alignment;
        self
    }
}

impl Widget for Paragraph<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        if area.is_empty() {
            return;
        }
        if self.style != Style::default() {
            buf.set_style(area, self.style);
        }
        let lines = match &self.text {
            Text::One(line) => std::slice::from_ref(line),
            Text::Many(lines) => lines.as_slice(),
        };
        let (rows, columns) = self.scroll;
        for (y, line) in (area.y..area.bottom()).zip(lines.iter().skip(usize::from(rows))) {
            let alignment = line.alignment.unwrap_or(self.alignment);
            if alignment == Alignment::Left
                && columns == 0
                && area.width > 1
                && line.spans.len() == 1
            {
                buf.set_line(area.x, y, line, area.width);
                continue;
            }

            // Alignment depends on the width of the *visible* graphemes.
            // A wide grapheme cut off on the right can leave a blank column.
            let offset = if alignment == Alignment::Left {
                0
            } else {
                let width = paint_row(line, area.width, 0, |_, _, _| {});
                match alignment {
                    Alignment::Center => area.width / 2 - width / 2,
                    Alignment::Right => area.width - width,
                    Alignment::Left => 0,
                }
            };
            let skip = if alignment == Alignment::Left {
                columns
            } else {
                0
            };
            paint_row(line, area.width, skip, |col, run, style| {
                buf.put_run(area.x + offset + col, y, run, style);
            });
        }
    }
}

/// Skip whole graphemes to the scroll column, keeping a grapheme that
/// straddles the left edge intact. Stop at the first partial right edge.
fn paint_row(
    line: &Line<'_>,
    width: u16,
    mut skip: u16,
    mut paint: impl FnMut(u16, TextRun<'_>, Style),
) -> u16 {
    let mut col = 0;
    for span in &line.spans {
        let style = line.style.patch(span.style);
        let mut text = span.content.graphemes(true);
        while let Some(mut run) = TextRun::next(&mut text, (width - col).saturating_add(skip)) {
            let mut size = run.width();
            if size > width && matches!(run, TextRun::Cluster(..)) {
                continue;
            }
            if skip >= size {
                skip -= size;
                continue;
            }
            if let TextRun::Ascii(bytes) = run {
                run = TextRun::Ascii(&bytes[usize::from(skip)..]);
                size -= skip;
            }
            skip = 0;
            if size > width - col {
                return col;
            }
            paint(col, run, style);
            col += size;
            if col == width {
                return col;
            }
        }
    }
    col
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::text::Span;

    #[test]
    fn overlay_border_replaces_a_wide_glyph_crossing_its_left_edge() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 4, 1));
        Paragraph::new("界ab").render(buf.area, &mut buf);
        Block::default()
            .borders(Borders::LEFT, BorderStyle::Plain)
            .render(Rect::new(1, 0, 3, 1), &mut buf);
        buf.normalize(buf.area);

        let line: String = (0..4).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(line, " │ab");
    }

    #[test]
    fn voiced_kana_leave_room_for_the_following_character() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        Paragraph::new("ﾊﾞX").render(buf.area, &mut buf);
        assert_eq!(buf[(0, 0)].symbol(), "ﾊﾞ");
        assert_eq!(buf[(2, 0)].symbol(), "X");
    }

    #[test]
    fn scrolled_rows_do_not_pull_a_later_span_across_a_partial_wide_glyph() {
        let line = Line::from(vec![
            Span::raw("a界"),
            Span::raw("e\u{301}界"),
            Span::raw("z"),
        ]);
        let mut buf = Buffer::empty(Rect::new(4, 1, 4, 1));
        buf[(7, 1)].set_char('.');
        Paragraph::new(line)
            .scroll((0, 1))
            .render(buf.area, &mut buf);

        assert_eq!(buf[(4, 1)].symbol(), "界");
        assert_eq!(buf[(5, 1)].width(), 0);
        assert_eq!(buf[(6, 1)].symbol(), "e\u{301}");
        assert_eq!(buf[(7, 1)].symbol(), ".");
    }
}
