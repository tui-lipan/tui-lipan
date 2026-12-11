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
        let width = self.cells.area.width as usize;
        let cells = &mut self.cells.content[rows.start as usize * width..rows.end as usize * width];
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
            self.cells[(x, y)] = cell.clone();
            let end = x.saturating_add(cell.width().max(1));
            self.cursor = Position::new(end, y);
            for column in x.saturating_add(1)..end.min(self.cells.area.width) {
                self.cells[(column, y)].reset();
            }
        }
        Ok(())
    }
    fn size(&self) -> io::Result<Size> {
        Ok(self.cells.area.as_size())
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
            self.cursor.y as usize * self.cells.area.width as usize + self.cursor.x as usize
        };
        self.cells.content[start..].fill(Cell::default());
        Ok(())
    }
    fn append_lines(&mut self, count: u16) -> io::Result<()> {
        let height = self.cells.area.height;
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
