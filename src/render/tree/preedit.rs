//! An input method's preedit, drawn where the focused widget placed its caret.
//!
//! The runner installs the focused widget's preedit around each paint. It is drawn over the tree,
//! underlined, from the caret on, and the caret moves to where the input method puts it. In a line
//! of text the rest of the line moves right to make room, as if it were typed; in a pane it covers
//! the cells after the program's cursor, as terminals draw it. The part
//! the input method's cursor spans, the clause it converts, takes the text selection style. It is
//! never part of a widget's value, and never reaches a pane's program.

use std::cell::{Cell, RefCell};

use crate::render::layout::Position;
use crate::render::style::{Modifier, Style};
use unicode_segmentation::UnicodeSegmentation;

use crate::host::Preedit;

thread_local! {
    static PREEDIT: RefCell<Option<Preedit>> = const { RefCell::new(None) };
    /// The caret a text widget placed, and the column its line of text ends before.
    static TEXT_LINE: Cell<Option<(Position, u16)>> = const { Cell::new(None) };
}

/// Shows `preedit` in the paints made while this lives.
pub(crate) struct PreeditScope {
    previous: Option<Preedit>,
    previous_line: Option<(Position, u16)>,
}

impl PreeditScope {
    pub(crate) fn install(preedit: Option<Preedit>) -> Self {
        Self {
            previous: PREEDIT.replace(preedit),
            previous_line: TEXT_LINE.replace(None),
        }
    }
}

impl Drop for PreeditScope {
    fn drop(&mut self) {
        PREEDIT.replace(self.previous.take());
        TEXT_LINE.set(self.previous_line);
    }
}

/// The caret just placed at `caret` is in a line of text that ends before column `end`: a preedit
/// there moves the rest of the line right instead of covering it.
pub(crate) fn text_line(caret: Position, end: u16) {
    if showing() {
        TEXT_LINE.set(Some((caret, end)));
    }
}

/// Whether a preedit shows, so a paint cannot be partial.
pub(crate) fn showing() -> bool {
    PREEDIT.with(|slot| slot.borrow().is_some())
}

/// Draw the preedit from the caret the tree placed in `cursor`, its converting clause in
/// `selection`, and move the caret into it.
pub(super) fn paint(
    buffer: &mut crate::render::buffer::Buffer,
    cursor: &Cell<Option<Position>>,
    selection: Style,
) {
    PREEDIT.with(|slot| {
        let slot = slot.borrow();
        let (Some(preedit), Some(caret)) = (slot.as_ref(), cursor.get()) else {
            return;
        };
        let area = buffer.area();
        let line = TEXT_LINE.get().filter(|(at, _)| *at == caret);
        let right = line.map_or(area.x.saturating_add(area.width), |(_, end)| {
            end.min(area.x.saturating_add(area.width))
        });
        if line.is_some() {
            make_room(buffer, caret, right, preedit_width(&preedit.text));
        }
        let mut x = caret.x;
        let mut caret_column = None;
        for (offset, grapheme) in preedit.text.grapheme_indices(true) {
            if preedit.cursor.is_some_and(|(start, _)| start == offset) {
                caret_column = Some(x);
            }
            let width = crate::utils::spans::display_width(grapheme).max(1) as u16;
            if x.saturating_add(width) > right {
                break;
            }
            let selected = preedit
                .cursor
                .is_some_and(|(start, end)| (start..end).contains(&offset));
            for column in 0..width {
                if let Some(cell) = buffer.cell_mut(Position::new(x + column, caret.y)) {
                    cell.set_symbol(if column == 0 { grapheme } else { "" });
                    if selected {
                        cell.set_style(selection);
                    }
                    cell.modifier.insert(Modifier::UNDERLINED);
                }
            }
            x += width;
        }
        let at_end = preedit
            .cursor
            .is_some_and(|(start, _)| start >= preedit.text.len());
        if at_end {
            caret_column = Some(x.min(right.saturating_sub(1)));
        }
        cursor.set(caret_column.map(|column| Position::new(column, caret.y)));
    });
}

fn preedit_width(text: &str) -> u16 {
    text.graphemes(true)
        .map(|grapheme| crate::utils::spans::display_width(grapheme).max(1) as u16)
        .fold(0, u16::saturating_add)
}

/// Move the cells from `caret` to `right` along by `width`. What passes `right` is dropped, and a
/// wide glyph cut in two there is blanked.
fn make_room(buffer: &mut crate::render::buffer::Buffer, caret: Position, right: u16, width: u16) {
    let first = caret.x.saturating_add(width);
    for x in (first..right).rev() {
        let from = buffer[(x - width, caret.y)].clone();
        buffer[(x, caret.y)] = from;
    }
    let last = right.saturating_sub(1);
    if first <= last && crate::utils::spans::display_width(buffer[(last, caret.y)].symbol()) > 1 {
        buffer[(last, caret.y)].set_symbol(" ");
    }
}

#[cfg(test)]
mod tests {
    use crate::render::buffer::Buffer;
    use crate::render::layout::Rect;
    use crate::render::style::Color;

    use super::*;

    /// Paint `preedit` from column 2, and return the row's cells, which are selected, and where
    /// the caret went.
    fn painted(preedit: Preedit) -> (String, String, Option<u16>) {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 12, 1));
        let cursor = Cell::new(Some(Position::new(2, 0)));
        let selection = Style::new().bg(Color::Blue);
        let _scope = PreeditScope::install(Some(preedit));
        paint(&mut buffer, &cursor, selection);
        let cells = buffer.as_slice();
        let text = cells
            .iter()
            .map(crate::render::buffer::Cell::symbol)
            .collect();
        let marks = cells
            .iter()
            .map(|cell| {
                match (
                    cell.bg == Color::Blue,
                    cell.modifier.contains(Modifier::UNDERLINED),
                ) {
                    (true, true) => 'S',
                    (false, true) => 'u',
                    (true, false) => '!',
                    (false, false) => '.',
                }
            })
            .collect();
        (text, marks, cursor.get().map(|position| position.x))
    }

    /// Mozc converting 日本語を: the first clause, 日本語, is the one it converts.
    #[test]
    fn the_clause_the_input_method_converts_is_selected_and_has_the_caret() {
        let (text, marks, caret) = painted(Preedit::new("日本語を", Some((0, 9))));
        assert_eq!(text, "  日本語を  ");
        assert_eq!(marks, "..SSSSSSuu..");
        assert_eq!(caret, Some(2));

        let (_, marks, caret) = painted(Preedit::new("日本語を", Some((9, 12))));
        assert_eq!(marks, "..uuuuuuSS..", "the next clause");
        assert_eq!(caret, Some(8));
    }

    /// `ab世cd|` with the caret after `a`, its line ending before column `end`, composing か.
    fn composed_in_line(end: u16) -> (String, Option<Position>) {
        let mut buffer = Buffer::empty(Rect::new(0, 0, 10, 1));
        buffer.set_string(0, 0, "ab世cd|", Style::new());
        let caret = Position::new(1, 0);
        let cursor = Cell::new(Some(caret));
        let _scope = PreeditScope::install(Some(Preedit::new("か", Some((3, 3)))));
        text_line(caret, end);
        paint(&mut buffer, &cursor, Style::new());
        let text = buffer
            .as_slice()
            .iter()
            .map(crate::render::buffer::Cell::symbol)
            .collect();
        (text, cursor.get())
    }

    /// In a line of text the preedit moves what follows the caret right, and what passes the
    /// line's end is dropped, a wide glyph cut in two there too.
    #[test]
    fn in_a_line_of_text_the_rest_moves_right() {
        assert_eq!(
            composed_in_line(6),
            (String::from("aかb世 |   "), Some(Position::new(3, 0)))
        );
        assert_eq!(composed_in_line(5).0, "aかb d|   ");
    }

    #[test]
    fn a_composing_caret_selects_nothing() {
        let (text, marks, caret) = painted(Preedit::new("にほ", Some((6, 6))));
        assert_eq!(text, "  にほ      ");
        assert_eq!(marks, "..uuuu......");
        assert_eq!(caret, Some(6));
    }
}
