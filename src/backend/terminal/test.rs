//! The terminal runner's in-memory display. Like a physical display, a
//! cell write moves the cursor and can overwrite the tail of a wide glyph.

use super::*;

pub(crate) struct TestBackend {
    cells: Buffer,
    cursor: Position,
}

impl TestBackend {
    pub(crate) fn new(width: u16, height: u16) -> Self {
        Self {
            cells: Buffer::empty(Rect::new(0, 0, width, height)),
            cursor: Position::ORIGIN,
        }
    }

    pub(crate) fn resize(&mut self, width: u16, height: u16) {
        self.cells.resize(Rect::new(0, 0, width, height));
        self.cursor.y = self.cursor.y.min(height.saturating_sub(1));
    }

    pub(crate) fn buffer(&self) -> &Buffer {
        &self.cells
    }

    fn scroll(&mut self, rows: Range<u16>, count: u16, down: bool) {
        let width = self.cells.area().width as usize;
        let cells =
            &mut self.cells.as_mut_slice()[rows.start as usize * width..rows.end as usize * width];
        let n = cells.len().min(count as usize * width);
        let tail = cells.len() - n;
        if down {
            cells.rotate_right(n);
            cells[..n].fill(Cell::default());
        } else {
            cells.rotate_left(n);
            cells[tail..].fill(Cell::default());
        }
    }
}

impl Backend for TestBackend {
    fn draw<'a, I>(&mut self, cells: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>,
    {
        for (x, y, cell) in cells {
            // The host consumes the full width of a leading cell. Mark
            // continuations even though the diff never transmits them.
            self.cells.put(x, y, " ", cell.width(), Default::default());
            self.cells[(x, y)] = cell.clone();
            self.cursor = Position::new(x.saturating_add(cell.width().max(1)), y);
        }
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(self.cells.area().as_size())
    }
    fn get_cursor_position(&mut self) -> io::Result<Position> {
        Ok(self.cursor)
    }
    fn set_cursor_position(&mut self, position: Position) -> io::Result<()> {
        self.cursor = position;
        Ok(())
    }
    fn show_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn hide_cursor(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn clear_region(&mut self, region: ClearType) -> io::Result<()> {
        let start = if region == ClearType::All {
            0
        } else {
            self.cursor.y as usize * self.cells.area().width as usize + self.cursor.x as usize
        };
        self.cells.as_mut_slice()[start..].fill(Cell::default());
        Ok(())
    }
    fn append_lines(&mut self, count: u16) -> io::Result<()> {
        let height = self.cells.area().height;
        let row = self.cursor.y.saturating_add(count);
        self.cursor.y = row.min(height.saturating_sub(1));
        self.scroll_region_up(0..height, row - self.cursor.y)
    }
    fn scroll_region_up(&mut self, rows: Range<u16>, count: u16) -> io::Result<()> {
        self.scroll(rows, count, false);
        Ok(())
    }
    fn scroll_region_down(&mut self, rows: Range<u16>, count: u16) -> io::Result<()> {
        self.scroll(rows, count, true);
        Ok(())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn cursor_only_draw_clears_both_recycled_grids() {
    let mut term = Terminal::new(TestBackend::new(8, 2)).unwrap();
    // Dirty both sides of the swap. A draw can finish without a widget
    // requesting the buffer that normally materializes the pending reset.
    for y in 0..2 {
        term.draw(|frame| {
            frame
                .buffer_mut()
                .set_string(0, y, "旧text", Default::default());
        })
        .unwrap();
    }
    term.draw(|frame| frame.set_cursor_position(Position::new(3, 1)))
        .unwrap();
    assert_eq!(term.backend().buffer(), &Buffer::empty(term.area()));
    assert_eq!(term.backend().cursor, Position::new(3, 1));
}

#[test]
fn inline_history_larger_than_the_screen_keeps_the_tail_above_live_content() {
    // Includes no room for history and just one row, both of which need
    // real line feeds because they cannot form a scroll region.
    for height in 1..=5 {
        let mut term = Terminal::inline(TestBackend::new(8, 5), height).unwrap();
        let live = |frame: &mut Frame<'_>| {
            let at = frame.area().y;
            frame.buffer_mut()[(0, at)].set_char('>');
        };
        term.draw(live).unwrap();
        term.insert_before(11, |lines| {
            for y in 0..11 {
                lines[(0, y)].set_char(char::from(b'a' + y as u8));
            }
        })
        .unwrap();
        term.draw(live).unwrap();
        let top = 5 - height;
        assert_eq!(term.area().y, top);
        let visible = term.backend().buffer();
        assert_eq!(visible[(0, top)].symbol(), ">");
        for y in 0..top {
            assert_eq!(
                visible[(0, y)].symbol().as_bytes(),
                &[b'k' - (top - y - 1) as u8]
            );
        }
    }
}

#[test]
fn wide_runs_reanchor_at_width_changes_and_preserve_dim() {
    use crate::render::style::Modifier;
    let mut wide = Cell::new("界");
    wide.modifier = Modifier::BOLD | Modifier::DIM;
    let mut forced = Cell::new("!");
    forced.set_symbol_width("!", 2);
    let mut narrow = Cell::new("x");
    narrow.modifier = Modifier::DIM;
    let mut bytes = Vec::new();
    draw_cells(
        &mut bytes,
        [
            (0, 3, &wide),
            (2, 3, &wide),
            (4, 3, &narrow),
            (5, 3, &forced),
            (7, 3, &wide),
        ]
        .into_iter(),
        &mut DrawStyle::default(),
    )
    .unwrap();
    let output = String::from_utf8(bytes).unwrap();
    assert!(
        output.contains("界界\x1b[4;5H\x1b[22m\x1b[2mx"),
        "{output:?}"
    );
    assert!(output.contains("!\x1b[4;8H"), "{output:?}");
}

#[cfg(windows)]
#[test]
fn combining_marks_do_not_shift_the_next_windows_column() {
    let accent = Cell::new("e\u{301}");
    let uncomposable = Cell::new("x\u{301}");
    let edge = Cell::new("|");
    let mut bytes = Vec::new();
    draw_cells(
        &mut bytes,
        [(0, 0, &accent), (1, 0, &uncomposable), (2, 0, &edge)].into_iter(),
        &mut DrawStyle::default(),
    )
    .unwrap();
    let output = String::from_utf8(bytes).unwrap();
    assert!(output.contains("éx\u{301}\x1b[1;3H|"), "{output:?}");
    assert_eq!(accent.symbol(), "e\u{301}");
}

#[cfg(not(windows))]
#[test]
fn true_color_runs_match_terminal_commands_across_decimal_boundaries() {
    use crate::render::style::Color;
    use crossterm::style::{Color as Ink, Colors, SetColors};

    let mut next = Buffer::empty(Rect::new(0, 0, 7, 1));
    let mut expected = Vec::new();
    expected.extend_from_slice(b"\x1b[1H");
    for (x, (fg, bg)) in [
        ([0, 9, 10], Some([99, 100, 255])),
        ([255; 3], Some([255; 3])),
        ([100, 10, 1], None),
        ([255, 0, 12], None),
        ([255, 0, 12], Some([0, 9, 255])),
        ([255, 0, 12], None),
        ([0, 1, 200], None),
    ]
    .into_iter()
    .enumerate()
    {
        fn color([r, g, b]: [u8; 3]) -> Color {
            Color::Rgb(r, g, b)
        }
        next.as_mut_slice()[x].fg = color(fg);
        next.as_mut_slice()[x].bg = bg.map_or(Color::Reset, color);
        let ink = |[r, g, b]: [u8; 3]| Ink::Rgb { r, g, b };
        let pair = match x {
            3 | 6 => Colors {
                foreground: Some(ink(fg)),
                background: None,
            },
            4 | 5 => Colors {
                foreground: None,
                background: Some(bg.map_or(Ink::Reset, ink)),
            },
            _ => Colors::new(ink(fg), bg.map_or(Ink::Reset, ink)),
        };
        crossterm::queue!(expected, SetColors(pair)).unwrap();
        expected.push(b' ');
    }
    expected.extend_from_slice(b"\x1b[0m");
    let mut bytes = Vec::new();
    draw_cells(&mut bytes, changes(None, &next), &mut DrawStyle::default()).unwrap();
    assert_eq!(bytes, expected);
}

#[test]
fn a_scrolled_graphic_releases_text_only_in_the_cleared_patch() {
    let area = Rect::new(4, 6, 8, 4);
    let mut previous = Buffer::empty(area);
    let patch = Rect::new(6, 7, 3, 2);
    let mut source = Buffer::empty(patch);
    source[(7, 8)].set_char('t');
    source.set_output(7, 8, Output::Skip);
    previous.copy_from(&source, patch);
    previous.set_output(10, 7, Output::Skip);
    previous.scroll(&(7..10), 1, &Cell::default());

    let mut next = previous.clone();
    next.clear(Rect::new(7, 7, 1, 1));
    next[(7, 7)].set_char('t');
    next.set_output(8, 7, Output::Skip);
    next[(8, 7)].set_char('x');
    next[(6, 8)].set_char('y');

    let sent: Vec<_> = Changes::in_area(Some(&previous), &next, patch)
        .map(|(x, y, c)| (x, y, c.symbol()))
        .collect();
    assert_eq!(sent, [(7, 7, "t"), (6, 8, "y")]);
    previous.copy_from(&next, patch);
    assert!(changes(Some(&previous), &next).next().is_none());
}

#[test]
fn ascii_diffs_keep_exact_damage_at_chunk_edges_and_graphics() {
    use crate::render::style::Style;

    let area = Rect::new(3, 7, 49, 1);
    let mut previous = Buffer::empty(area);
    Frame::fresh(&mut previous).buffer_mut().set_stringn(
        3,
        7,
        "a".repeat(49),
        49,
        Style::default(),
    );
    let mut next = previous.clone();
    let changed = |old: &Buffer, new: &Buffer| {
        changes(Some(old), new)
            .map(|(x, _, _)| x)
            .collect::<Vec<_>>()
    };
    for x in [3, 18, 19, 34, 35, 51] {
        next.set_stringn(x, 7, "b", 1, Style::default());
        assert_eq!(changed(&previous, &next), [x]);
        next.set_stringn(x, 7, "a", 1, Style::default());
    }
    previous.set_output(22, 7, Output::Skip);
    assert_eq!(changed(&previous, &next), [22]);
    next.set_stringn(3, 7, "b".repeat(49), 49, Style::default());
    next.set_output(22, 7, Output::Skip);
    assert_eq!(
        changed(&previous, &next),
        (3..52).filter(|x| *x != 22).collect::<Vec<_>>()
    );

    let mut dense = Buffer::empty(area);
    Frame::fresh(&mut dense)
        .buffer_mut()
        .set_stringn(3, 7, "c".repeat(49), 49, Style::default());
    let mut old = Buffer::empty(area);
    Frame::fresh(&mut old).buffer_mut();
    assert_eq!(changed(&old, &dense), (3..52).collect::<Vec<_>>());
    for (before, after) in [
        (Some(&old), &dense),
        (None, &next),
        (Some(&previous), &next),
    ] {
        let mut reference = Vec::new();
        let mut actual = Vec::new();
        draw_cells(
            &mut reference,
            changes(before, after),
            &mut DrawStyle::default(),
        )
        .unwrap();
        draw_changes(
            &mut actual,
            changes(before, after),
            &mut DrawStyle::default(),
        )
        .unwrap();
        assert_eq!(actual, reference);
    }
}

/// A middle-row match must never scroll unrelated content with it.
#[test]
fn scrolling_text_respects_fixed_rows_and_nonmoving_edits() {
    use crate::render::style::{Color, Style};
    let mut term = Terminal::new(TestBackend::new(32, 12)).unwrap();
    for (offset, edit) in [(0, false), (1, false), (0, false), (1, true), (2, false)] {
        term.draw(|frame| {
            let buffer = frame.buffer_mut();
            for y in 0..12 {
                let key = if y == 0 || y == 11 { 0 } else { y + offset };
                let content = char::from(b'A' + key as u8).to_string().repeat(32);
                // The text alone would permit a scroll, but the ink no longer matches.
                let ink = if edit && y == 2 {
                    Style::default().fg(Color::Red)
                } else {
                    Style::default()
                };
                buffer.set_stringn(0, y, content, 32, ink);
            }
        })
        .unwrap();
        assert_eq!(term.backend().buffer(), term.previous().as_ref());
    }
}
