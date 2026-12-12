//! Present a cell grid to a terminal. Only this path needs a previous frame,
//! physical scroll operations or a cursor query. Off-screen paints use a Buffer directly.

use std::{io, ops::Range};

use crate::render::Frame;
use crate::render::buffer::{Buffer, Cell, Output};
use crate::render::layout::{Position, Rect, Size};

mod output;
pub(crate) use output::{draw_cells, exit_style, reset_style};
#[cfg(test)]
mod test;
#[cfg(test)]
pub(crate) use test::TestBackend;

pub(crate) use crossterm::terminal::ClearType;

/// The native writer and the in-memory screen used by the terminal runner's tests.
pub(crate) trait Backend {
    fn draw<'a, I>(&mut self, cells: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>;
    fn has_pending_graphics(&self) -> bool {
        false
    }
    fn size(&self) -> io::Result<Size>;
    fn get_cursor_position(&mut self) -> io::Result<Position>;
    fn set_cursor_position(&mut self, position: Position) -> io::Result<()>;
    fn show_cursor(&mut self) -> io::Result<()>;
    fn hide_cursor(&mut self) -> io::Result<()>;
    fn clear(&mut self) -> io::Result<()> {
        self.clear_region(ClearType::All)
    }
    fn clear_region(&mut self, region: ClearType) -> io::Result<()>;
    fn append_lines(&mut self, count: u16) -> io::Result<()>;
    fn scroll_region_up(&mut self, rows: Range<u16>, count: u16) -> io::Result<()>;
    fn scroll_region_down(&mut self, rows: Range<u16>, count: u16) -> io::Result<()>;
    fn flush(&mut self) -> io::Result<()>;
}

pub(crate) struct Terminal<B: Backend> {
    backend: B,
    screen: Size,
    inline_height: Option<u16>,
    cursor_offset: u16,
    restore_cursor: bool,
    #[cfg(test)]
    pub(crate) patched: bool,
    valid: bool,
    previous: Buffer,
    scratch: Buffer,
}

impl<B: Backend> Terminal<B> {
    pub(crate) fn new(backend: B) -> io::Result<Self> {
        let size = backend.size()?;
        Ok(Self::at(backend, size, size.into(), None))
    }

    pub(crate) fn inline(mut backend: B, rows: u16) -> io::Result<Self> {
        let size = backend.size()?;
        let cursor = backend.get_cursor_position()?;
        let area = reserve_rows(&mut backend, size, rows, cursor.y, 0)?;
        Ok(Self::at(backend, size, area, Some(rows)))
    }

    #[cfg(test)]
    pub(crate) fn fixed(backend: B, area: Rect) -> Self {
        Self::at(backend, area.as_size(), area, None)
    }

    fn at(backend: B, screen: Size, area: Rect, inline_height: Option<u16>) -> Self {
        Self {
            backend,
            screen,
            inline_height,
            cursor_offset: 0,
            restore_cursor: false,
            #[cfg(test)]
            patched: false,
            valid: true,
            previous: Buffer::empty(area),
            scratch: Buffer::empty(area),
        }
    }

    pub(crate) fn backend(&self) -> &B {
        &self.backend
    }
    pub(crate) fn backend_mut(&mut self) -> &mut B {
        &mut self.backend
    }
    pub(crate) fn size(&self) -> io::Result<Size> {
        self.backend.size()
    }
    pub(crate) fn area(&self) -> Rect {
        self.scratch.area
    }
    pub(crate) fn get_frame(&mut self) -> Frame<'_> {
        Frame::new(&mut self.scratch)
    }
    pub(crate) fn previous_mut(&mut self) -> &mut Buffer {
        &mut self.previous
    }

    pub(crate) fn invalidate(&mut self) {
        self.scratch.reset();
        self.valid = false;
    }

    pub(crate) fn autoresize(&mut self) -> io::Result<()> {
        let size = self.size()?;
        if self.screen == size {
            return Ok(());
        }
        let area = if let Some(rows) = self.inline_height {
            let cursor = self.backend.get_cursor_position()?;
            reserve_rows(&mut self.backend, size, rows, cursor.y, self.cursor_offset)?
        } else {
            size.into()
        };
        self.set_area(size, area);
        self.clear()
    }

    fn set_area(&mut self, size: Size, area: Rect) {
        self.screen = size;
        self.scratch.resize(area);
        self.previous.resize(area);
        self.cursor_offset = self.cursor_offset.min(area.height.saturating_sub(1));
    }

    pub(crate) fn reanchor(&mut self) -> io::Result<()> {
        let size = self.size()?;
        let rows = self.inline_height.unwrap_or(size.height).min(size.height);
        self.set_area(size, Rect::new(0, 0, size.width, rows));
        self.set_cursor_position(Position::ORIGIN)?;
        self.clear()
    }

    pub(crate) fn clear(&mut self) -> io::Result<()> {
        if self.inline_height.is_some() {
            let cursor = self.backend.get_cursor_position()?;
            self.backend
                .set_cursor_position(Position::new(0, self.area().y))?;
            self.backend.clear_region(ClearType::FromCursorDown)?;
            self.backend.set_cursor_position(cursor)?;
        } else {
            self.backend.clear()?;
        }
        self.previous.reset();
        self.scratch.reset();
        Ok(())
    }

    pub(crate) fn draw(&mut self, paint: impl FnOnce(&mut Frame<'_>)) -> io::Result<&Buffer> {
        let cursor = {
            let mut frame = self.get_frame();
            paint(&mut frame);
            frame.cursor_position()
        };
        self.present(cursor)?;
        Ok(&self.previous)
    }

    /// A patch updates the same terminal baseline used by full frames and physical scrolls.
    /// The enclosing output transaction invalidates the baseline if the flush is discarded.
    pub(crate) fn patch(&mut self, area: Rect) -> io::Result<&Buffer> {
        let result = {
            let mut updates =
                changes_in(self.valid.then_some(&self.previous), &self.scratch, area).peekable();
            if updates.peek().is_some() || self.backend.has_pending_graphics() {
                self.backend.draw(updates)
            } else {
                Ok(())
            }
        };
        if let Err(error) = result {
            self.invalidate();
            return Err(error);
        }
        self.previous.copy_from(&self.scratch, area);
        #[cfg(test)]
        {
            self.patched = true;
        }
        Ok(&self.scratch)
    }

    pub(crate) fn present(&mut self, cursor: Option<Position>) -> io::Result<()> {
        // A draw with no changed text can still carry graphics transactions.
        let result = self
            .backend
            .draw(changes(self.valid.then_some(&self.previous), &self.scratch));
        if let Err(error) = result {
            // A native image may need an immediate retry through cell composition.
            self.invalidate();
            return Err(error);
        }
        if let Err(error) = self.place_caret(cursor).and_then(|_| self.backend.flush()) {
            self.invalidate();
            return Err(error);
        }
        self.valid = true;
        std::mem::swap(&mut self.scratch, &mut self.previous);
        self.scratch.reset();
        #[cfg(test)]
        {
            self.patched = false;
        }
        Ok(())
    }

    pub(crate) fn place_caret(&mut self, cursor: Option<Position>) -> io::Result<()> {
        self.restore_cursor = true;
        if let Some(position) = cursor {
            self.backend.show_cursor()?;
            self.set_cursor_position(position)
        } else {
            self.backend.hide_cursor()
        }
    }

    pub(crate) fn set_cursor_position(&mut self, position: Position) -> io::Result<()> {
        self.cursor_offset = position.y.saturating_sub(self.area().y);
        self.backend.set_cursor_position(position)
    }

    /// Keep the live viewport intact while adding lines above it. First move
    /// the viewport down into free rows. Once it reaches the bottom, scroll
    /// only the history, in batches no taller than the space above it.
    pub(crate) fn insert_before(
        &mut self,
        height: u16,
        paint: impl FnOnce(&mut Buffer),
    ) -> io::Result<()> {
        let area = self.area();
        if self.inline_height.is_none() || height == 0 || area.is_empty() {
            return Ok(());
        }
        let mut lines = Buffer::empty(Rect::new(0, 0, area.width, height));
        paint(&mut lines);
        let free = self.screen.height.saturating_sub(area.bottom()).min(height);
        let top = area.y + free;
        if free > 0 {
            self.backend
                .scroll_region_down(area.y..area.bottom() + free, free)?;
            self.previous.area.y = top;
            self.scratch.area.y = top;
            self.write_rows(&lines, 0..free, area.y)?;
        }
        let mut first = free;
        while first < height {
            // DECSTBM cannot set single-row margins. If the viewport
            // occupies the whole screen (or all but one row), stream through
            // the screen and invalidate the displaced live cells.
            if top < 2 {
                self.clear()?;
                let count = (height - first).min(area.height);
                self.write_rows(&lines, first..first + count, top)?;
                self.backend
                    .set_cursor_position(Position::new(0, self.screen.height - 1))?;
                self.backend.append_lines(count)?;
                first += count;
            } else {
                let count = (height - first).min(top);
                self.backend.scroll_region_up(0..top, count)?;
                self.write_rows(&lines, first..first + count, top - count)?;
                first += count;
            }
        }
        self.backend
            .set_cursor_position(Position::new(0, top + self.cursor_offset))?;
        self.backend.flush()
    }

    fn write_rows(&mut self, lines: &Buffer, rows: Range<u16>, dest: u16) -> io::Result<()> {
        let first = rows.start;
        self.backend.draw(rows.flat_map(|row| {
            let mut next = 0;
            (0..lines.area.width).filter_map(move |x| {
                let cell = lines.output_cell(x, row);
                if x < next || lines.output(x, row) == &Output::Skip || cell.width() == 0 {
                    return None;
                }
                next = x.saturating_add(cell.width());
                Some((x, dest + (row - first), cell))
            })
        }))
    }
}

/// Compare only the channels the terminal will receive. When graphics release a covered
/// column its text has to be emitted even if the underlying logical cell did not change.
pub(crate) fn changes<'a>(
    previous: Option<&'a Buffer>,
    next: &'a Buffer,
) -> impl Iterator<Item = (u16, u16, &'a Cell)> {
    changes_in(previous, next, next.area)
}

fn changes_in<'a>(
    previous: Option<&'a Buffer>,
    next: &'a Buffer,
    area: Rect,
) -> impl Iterator<Item = (u16, u16, &'a Cell)> {
    let area = area.intersection(next.area);
    let previous = previous.filter(|buf| buf.area.intersection(area) == area);
    let graphics = next.has_graphics() || previous.is_some_and(Buffer::has_graphics);

    // In a text-only frame walk adjacent cells, resolving the origin and stride once per row.
    // Both buffers can be larger than the patch.
    let bottom = if area.is_empty() {
        area.y
    } else {
        area.bottom()
    };
    (area.y..bottom).flat_map(move |y| {
        let row = |buf: &'a Buffer| {
            let start = buf.index_of(area.x, y);
            &buf.content[start..start + usize::from(area.width)]
        };
        let old = previous.map(row);
        row(next)
            .iter()
            .enumerate()
            .filter_map(move |(column, cell)| {
                let x = area.x + column as u16;
                if graphics {
                    return graphic_change(previous, next, x, y);
                }
                if cell.width() == 0 || old.is_some_and(|cells| cells[column].same_output(cell)) {
                    return None;
                }
                Some((x, y, cell))
            })
    })
}

fn graphic_change<'a>(
    previous: Option<&Buffer>,
    next: &'a Buffer,
    x: u16,
    y: u16,
) -> Option<(u16, u16, &'a Cell)> {
    let cell = next.output_cell(x, y);
    let action = next.output(x, y);
    if cell.width() == 0 || *action == Output::Skip {
        return None;
    }
    #[cfg(feature = "terminal-images")]
    if *action == Output::Force {
        return Some((x, y, cell));
    }
    let unchanged = previous.is_some_and(|buf| {
        buf.output(x, y) != &Output::Skip && buf.output_cell(x, y).same_output(cell)
    });
    (!unchanged).then_some((x, y, cell))
}

/// Reserve space by moving down from the physical cursor. On reflow the
/// cursor follows its content, so retain its offset within the viewport.
fn reserve_rows(
    backend: &mut impl Backend,
    size: Size,
    rows: u16,
    cursor: u16,
    offset: u16,
) -> io::Result<Rect> {
    let height = rows.max(1).min(size.height);
    let offset = offset.min(height.saturating_sub(1)).min(cursor);
    backend.append_lines(height.saturating_sub(offset + 1))?;
    let y = (cursor - offset).min(size.height - height);
    Ok(Rect::new(0, y, size.width, height))
}

impl<B: Backend> Drop for Terminal<B> {
    fn drop(&mut self) {
        // A terminal hangup must not turn a clean exit into a panic, even if
        // stderr is disconnected too.
        if self.restore_cursor {
            let _ = self.backend.show_cursor();
            let _ = self.backend.flush();
        }
    }
}
