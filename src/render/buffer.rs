//! Row-major paint target. Store widths at write time, including widths supplied by a PTY.
//! Cell-local effects can edit symbols directly. Finish those writes with `normalize` before
//! the affected rows enter the retained frame.

use std::ops::{Index, IndexMut};
use std::sync::Arc;

use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::layout::{Position, Rect};
use super::style::{Color, Modifier, Style};
use super::text::{Line, Span};
use crate::capture::UnderlineStyle;
use crate::host::Hyperlink;

// Keep the common case small. Cloning long emoji clusters or graphics payloads shares their bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Glyph {
    Inline { bytes: [u8; 14], len: u8 },
    Long(Arc<String>),
}

impl Glyph {
    const SPACE: Self = Self::Inline {
        bytes: *b"              ",
        len: 1,
    };

    fn new(symbol: &str) -> Self {
        let mut bytes = [b' '; 14];
        if symbol.len() > bytes.len() {
            return Self::Long(Arc::new(symbol.to_owned()));
        }
        bytes[..symbol.len()].copy_from_slice(symbol.as_bytes());
        Self::Inline {
            bytes,
            len: symbol.len() as u8,
        }
    }
    fn as_str(&self) -> &str {
        match self {
            Self::Inline { bytes, len } => {
                std::str::from_utf8(&bytes[..usize::from(*len)]).unwrap_or_default()
            }
            Self::Long(text) => text,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Occupancy {
    Lead(u16),
    Continuation(u16),
}

/// Output instructions used by native graphics. They do not determine glyph width.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Output {
    #[default]
    Normal,
    Skip,
    Force,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Cell {
    glyph: Glyph,
    occupancy: Occupancy,
    pub fg: Color,
    pub bg: Color,
    pub modifier: Modifier,
    pub underline_color: Color,
    pub underline: UnderlineStyle,
    pub pane_color: bool,
    pub link: Option<Arc<Hyperlink>>,
    pub output: Output,
    pub transparent: bool,
    pub solid_background: bool,
}

impl Default for Cell {
    fn default() -> Self {
        Self::EMPTY
    }
}

pub(crate) fn glyph_width(symbol: &str) -> u16 {
    if symbol.len() == 1 {
        return 1;
    }
    // Half-width voiced marks can occupy their own terminal columns.
    let marks = symbol.chars().filter(|c| matches!(c, 'ﾞ' | 'ﾟ')).count();
    u16::try_from(symbol.width() + marks).unwrap_or(u16::MAX)
}

impl Cell {
    pub const EMPTY: Self = Self {
        glyph: Glyph::SPACE,
        occupancy: Occupancy::Lead(1),
        fg: Color::Reset,
        bg: Color::Reset,
        modifier: Modifier::empty(),
        underline_color: Color::Reset,
        underline: UnderlineStyle::Single,
        pane_color: false,
        link: None,
        output: Output::Normal,
        transparent: false,
        solid_background: false,
    };

    #[cfg(test)]
    pub fn new(symbol: &str) -> Self {
        let mut cell = Self::EMPTY;
        cell.set_symbol(symbol);
        cell
    }
    pub fn reset(&mut self) {
        *self = Self::EMPTY;
    }
    pub fn symbol(&self) -> &str {
        self.glyph.as_str()
    }
    pub fn width(&self) -> u16 {
        match self.occupancy {
            Occupancy::Lead(width) => width,
            Occupancy::Continuation(_) => 0,
        }
    }
    pub fn offset(&self) -> u16 {
        match self.occupancy {
            Occupancy::Lead(_) => 0,
            Occupancy::Continuation(offset) => offset,
        }
    }
    #[cfg(feature = "image")]
    pub fn replace_glyph(&mut self, symbol: &str) {
        self.glyph = Glyph::new(symbol);
    }
    pub fn set_symbol(&mut self, symbol: &str) -> &mut Self {
        self.set_symbol_width(symbol, glyph_width(symbol))
    }
    pub fn set_symbol_width(&mut self, symbol: &str, width: u16) -> &mut Self {
        self.glyph = Glyph::new(symbol);
        self.transparent = false;
        self.occupancy = Occupancy::Lead(width.max(1));
        self.link = None;
        self
    }
    pub fn set_char(&mut self, ch: char) -> &mut Self {
        self.set_symbol(ch.encode_utf8(&mut [0; 4]))
    }
    pub fn set_fg(&mut self, color: Color) -> &mut Self {
        self.fg = color;
        self
    }
    pub fn set_bg(&mut self, color: Color) -> &mut Self {
        self.bg = color;
        self.transparent = false;
        self
    }
    pub fn set_style(&mut self, style: Style) -> &mut Self {
        if let Some(color) = style.fg {
            self.fg = color;
        }
        if let Some(color) = style.bg {
            self.bg = color;
            self.transparent = false;
        }
        if let Some(color) = style.underline_color {
            self.underline_color = color;
            self.pane_color = false;
        }
        if (style.add_modifier | style.sub_modifier).contains(Modifier::UNDERLINED) {
            self.underline = UnderlineStyle::Single;
        }
        self.modifier.insert(style.add_modifier);
        self.modifier.remove(style.sub_modifier);
        self
    }
    pub fn terminal_underline_color(&self) -> Color {
        if self.pane_color {
            Color::Reset
        } else {
            self.underline_color
        }
    }

    fn same_output(&self, other: &Self) -> bool {
        self.occupancy == other.occupancy
            && self.glyph == other.glyph
            && self.fg == other.fg
            && self.bg == other.bg
            && self.modifier == other.modifier
            && self.terminal_underline_color() == other.terminal_underline_color()
            && self.solid_background == other.solid_background
            && self.output == other.output
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Buffer {
    pub area: Rect,
    pub content: Vec<Cell>,
}

impl Buffer {
    pub fn empty(area: Rect) -> Self {
        Self {
            area,
            content: vec![Cell::EMPTY; usize::from(area.width) * usize::from(area.height)],
        }
    }
    pub fn reset(&mut self) {
        self.content.fill(Cell::EMPTY);
    }
    pub fn resize(&mut self, area: Rect) {
        self.area = area;
        self.content.resize(
            usize::from(area.width) * usize::from(area.height),
            Cell::EMPTY,
        );
        self.reset();
    }
    pub fn index_of(&self, x: u16, y: u16) -> usize {
        usize::from(y - self.area.y) * usize::from(self.area.width) + usize::from(x - self.area.x)
    }
    pub fn cell(&self, point: impl Into<Position>) -> Option<&Cell> {
        let p = point.into();
        self.area.contains(p).then(|| &self[p])
    }
    pub fn cell_mut(&mut self, point: impl Into<Position>) -> Option<&mut Cell> {
        let p = point.into();
        self.area.contains(p).then(|| &mut self[p])
    }
    pub fn set_style(&mut self, area: Rect, style: Style) {
        let area = self.area.intersection(area);
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                self[(x, y)].set_style(style);
            }
        }
    }

    /// Erase the entire old glyph when either edge of a write lands inside it.
    fn clear_crossing(&mut self, x: u16, y: u16) {
        let offset = self[(x, y)].offset();
        if offset == 0 {
            return;
        }
        let start = x.saturating_sub(offset).max(self.area.x);
        let end = start
            .saturating_add(self[(start, y)].width())
            .min(self.area.right());
        for col in start..end {
            self[(col, y)].set_symbol(" ");
        }
    }

    pub fn put(&mut self, x: u16, y: u16, symbol: &str, width: u16, style: Style) {
        if width == 0 || !self.area.contains((x, y).into()) || width > self.area.right() - x {
            return;
        }
        self.clear_crossing(x, y);
        if x + width < self.area.right() {
            self.clear_crossing(x + width, y);
        }
        self[(x, y)]
            .set_symbol_width(symbol, width)
            .set_style(style);
        for offset in 1..width {
            let cell = &mut self[(x + offset, y)];
            cell.reset();
            cell.occupancy = Occupancy::Continuation(offset);
        }
    }

    pub fn set_stringn(
        &mut self,
        mut x: u16,
        y: u16,
        text: impl AsRef<str>,
        limit: usize,
        style: Style,
    ) -> (u16, u16) {
        let end = self
            .area
            .right()
            .min(x.saturating_add(u16::try_from(limit).unwrap_or(u16::MAX)));
        for grapheme in text.as_ref().graphemes(true) {
            if grapheme.chars().any(char::is_control) {
                continue;
            }
            let width = glyph_width(grapheme);
            if width > end.saturating_sub(x) {
                break;
            }
            self.put(x, y, grapheme, width, style);
            x += width;
        }
        (x, y)
    }
    pub fn set_span(&mut self, x: u16, y: u16, span: &Span<'_>, limit: u16) -> (u16, u16) {
        self.set_stringn(x, y, &span.content, usize::from(limit), span.style)
    }
    pub fn set_line(&mut self, mut x: u16, y: u16, line: &Line<'_>, limit: u16) -> (u16, u16) {
        let end = x.saturating_add(limit);
        for span in &line.spans {
            (x, _) = self.set_stringn(
                x,
                y,
                &span.content,
                usize::from(end - x),
                line.style.patch(span.style),
            );
            if x == end {
                break;
            }
        }
        (x, y)
    }
    #[cfg(test)]
    pub fn set_string(&mut self, x: u16, y: u16, text: &str, style: Style) -> (u16, u16) {
        self.set_stringn(x, y, text, usize::MAX, style)
    }
    #[cfg(test)]
    pub fn with_lines<const N: usize>(lines: [&str; N]) -> Self {
        let width = lines
            .iter()
            .map(|line| line.width())
            .max()
            .unwrap_or_default() as u16;
        let mut buf = Self::empty(Rect::new(0, 0, width, N as u16));
        for (y, line) in lines.into_iter().enumerate() {
            buf.set_string(0, y as u16, line, Style::default());
        }
        buf
    }

    /// Finalize rows after direct cell edits or compositing. A clipped lead is never sent as a
    /// wrapping character. A continuation whose lead was erased becomes an ordinary blank.
    pub fn normalize(&mut self, area: Rect) {
        let area = self.area.intersection(area);
        if area.is_empty() {
            return;
        }
        for y in area.y..area.bottom() {
            let begin = self.index_of(self.area.x, y);
            let row = &mut self.content[begin..begin + usize::from(self.area.width)];
            let mut x = 0;
            let left = usize::from(area.x - self.area.x);
            let right = usize::from(area.right() - self.area.x);
            while x < right {
                let width = usize::from(row[x].width());
                if width == 1 {
                    x += 1;
                    continue;
                }
                if width == 0 || x + width > row.len() {
                    if x >= left {
                        row[x].set_symbol(" ");
                    }
                    x += 1;
                    continue;
                }
                if x + width > left {
                    for (i, cell) in row[x + 1..x + width].iter_mut().enumerate() {
                        if cell.glyph != Glyph::SPACE {
                            cell.set_symbol(" ");
                        }
                        cell.occupancy = Occupancy::Continuation((i + 1) as u16);
                    }
                }
                x += width;
            }
        }
    }
    pub fn diff<'a>(&self, next: &'a Self) -> Vec<(u16, u16, &'a Cell)> {
        let mut changes = Vec::new();
        if next.area.is_empty() {
            return changes;
        }
        let width = usize::from(next.area.width);
        for (index, cell) in next.content.iter().enumerate() {
            if cell.width() == 0 || cell.output == Output::Skip {
                continue;
            }
            if cell.output != Output::Force
                && self.area == next.area
                && self.content[index].same_output(cell)
            {
                continue;
            }
            changes.push((
                next.area.x + (index % width) as u16,
                next.area.y + (index / width) as u16,
                cell,
            ));
        }
        changes
    }
}

impl<P: Into<Position>> Index<P> for Buffer {
    type Output = Cell;
    fn index(&self, point: P) -> &Cell {
        let p = point.into();
        &self.content[self.index_of(p.x, p.y)]
    }
}
impl<P: Into<Position>> IndexMut<P> for Buffer {
    fn index_mut(&mut self, point: P) -> &mut Cell {
        let p = point.into();
        let index = self.index_of(p.x, p.y);
        &mut self.content[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overwriting_any_column_removes_the_entire_previous_glyph() {
        let mut buf = Buffer::empty(Rect::new(5, 2, 20, 1));
        let mut model = [(" ", 1u16); 20];
        // Exercise writes into either edge of a cluster and right-edge clipping. The PTY may
        // supply a width unrelated to Unicode's, including for a long emoji sequence.
        for n in 0..250 {
            let at = (n * 13 + n / 5) % model.len();
            let (symbol, width) =
                [("👩🏽‍💻", 2), ("x", 1), ("界", 2), ("a", 4), ("e\u{301}", 1)][n % 5];
            buf.put(5 + at as u16, 2, symbol, width, Style::default());
            let end = at + usize::from(width);
            if end <= model.len() {
                let mut start = 0;
                while start < model.len() {
                    let next = start + usize::from(model[start].1);
                    if start < end && next > at {
                        model[start..next].fill((" ", 1));
                    }
                    start = next;
                }
                model[at] = (symbol, width);
                model[at + 1..end].fill((" ", 0));
            }
            for (cell, expected) in buf.content.iter().zip(model) {
                assert_eq!((cell.symbol(), cell.width()), expected, "write {n}");
            }
        }
    }
}
