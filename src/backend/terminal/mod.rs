//! Present a cell grid to a terminal. Only this path needs a previous frame,
//! physical scroll operations or a cursor query. Off-screen paints use a Buffer directly.

use std::{io, ops::Range, rc::Rc};

use crate::render::Frame;
use crate::render::buffer::{Buffer, Cell, Output};
use crate::render::layout::{Position, Rect, Size};

// Both native writers map pane underlines to a single line. Keep richer
// decoration in the logical grid for captures and graphical hosts.
pub(crate) type Changes<'a> = lipan_render::output::Changes<'a, false>;

pub(crate) fn changes<'a>(previous: Option<&'a Buffer>, next: &'a Buffer) -> Changes<'a> {
    Changes::in_area(previous, next, next.area())
}

pub(crate) mod control;
mod output;
pub(crate) use output::{DrawStyle, draw_cells, draw_changes, reset_style, write_exit_cell};
#[cfg(test)]
mod test;
#[cfg(test)]
pub(crate) use test::TestBackend;

pub(crate) use control::ClearType;

/// The native writer and the in-memory screen used by the terminal runner's tests.
pub(crate) trait Backend {
    fn draw<'a, I>(&mut self, cells: I) -> io::Result<()>
    where
        I: Iterator<Item = (u16, u16, &'a Cell)>;
    fn draw_changes(&mut self, changes: Changes<'_>) -> io::Result<()> {
        self.draw(changes)
    }
    fn can_scroll_text(&self) -> bool {
        true
    }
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
    previous: Rc<Buffer>,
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
            previous: Rc::new(Buffer::empty(area)),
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
        self.scratch.area()
    }
    pub(crate) fn get_frame(&mut self) -> Frame<'_> {
        Frame::new(&mut self.scratch)
    }

    /// The completed grid can also serve as the runner's read-only snapshot.
    pub(crate) fn previous(&self) -> &Rc<Buffer> {
        &self.previous
    }

    pub(crate) fn previous_mut(&mut self) -> &mut Buffer {
        Rc::make_mut(&mut self.previous)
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
        // A retained viewport can still refer to the old grid. There
        // is no need to copy it just to discard its contents.
        if let Some(previous) = Rc::get_mut(&mut self.previous) {
            previous.resize(area);
        } else {
            self.previous = Rc::new(Buffer::empty(area));
        }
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
        if let Some(previous) = Rc::get_mut(&mut self.previous) {
            previous.reset();
        } else {
            self.previous = Rc::new(Buffer::empty(self.area()));
        }
        self.scratch.reset();
        Ok(())
    }

    pub(crate) fn draw(&mut self, paint: impl FnOnce(&mut Frame<'_>)) -> io::Result<&Buffer> {
        let cursor = {
            let mut frame = Frame::fresh(&mut self.scratch);
            paint(&mut frame);
            // Even a cursor-only draw must present a fresh grid.
            frame.buffer_mut();
            frame.cursor_position()
        };
        // Only a full draw owns every row. The explicit ScrollView path
        // has already moved the host and calls present() directly.
        if cfg!(unix)
            && self.valid
            && self.inline_height.is_none()
            && let Some(shift) = text_scroll(&self.previous, &self.scratch)
            && self.backend.can_scroll_text()
        {
            let result = if shift.up {
                self.backend.scroll_region_up(shift.rows.clone(), 1)
            } else {
                self.backend.scroll_region_down(shift.rows.clone(), 1)
            };
            let y = if shift.up {
                shift.rows.end - 1
            } else {
                shift.rows.start
            };
            let row = Rect::new(0, y, self.screen.width, 1);
            // Write the entire exposed row regardless of erase background.
            let result = result.and_then(|_| {
                self.backend
                    .draw_changes(Changes::in_area(None, &self.scratch, row))
            });
            self.finish_present(cursor, result)?;
        } else {
            self.present(cursor)?;
        }
        Ok(&self.previous)
    }

    /// A patch updates the same terminal baseline used by full frames and physical scrolls.
    /// The enclosing output transaction invalidates the baseline if the flush is discarded.
    pub(crate) fn patch(&mut self, area: Rect) -> io::Result<&Buffer> {
        let result = {
            let mut updates =
                Changes::in_area(self.valid.then_some(&self.previous), &self.scratch, area)
                    .peekable();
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
        Rc::make_mut(&mut self.previous).copy_from(&self.scratch, area);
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
            .draw_changes(changes(self.valid.then_some(&self.previous), &self.scratch));
        self.finish_present(cursor, result)
    }

    fn finish_present(
        &mut self,
        cursor: Option<Position>,
        result: io::Result<()>,
    ) -> io::Result<()> {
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
        std::mem::swap(&mut self.scratch, Rc::make_mut(&mut self.previous));
        // Release protocol payloads now. The next paint initializes the
        // cells it uses, whether a full draw, a patch or a scroll copy.
        self.scratch.reset_graphics();
        #[cfg(test)]
        {
            self.patched = false;
        }
        Ok(())
    }

    #[cfg(feature = "dev-reload")]
    pub(crate) fn preserve_cursor(&mut self) {
        self.restore_cursor = false;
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
            let origin = Position::new(area.x, top);
            self.previous_mut().set_origin(origin);
            self.scratch.set_origin(origin);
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
            (0..lines.area().width).filter_map(move |x| {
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

struct TextScroll {
    rows: Range<u16>,
    up: bool,
}

/// Recognize a single-line shift through the middle of a text screen,
/// optionally between fixed headers and footers. The middle row is just
/// a cheap rejection test. Prove every retained row before moving the host.
fn text_scroll(old: &Buffer, new: &Buffer) -> Option<TextScroll> {
    let area = new.area();
    if area.height < 6 || area.width == 0 || area.x != 0 || area.y != 0 || area != old.area() {
        return None;
    }
    let same = |a, b| -> Option<bool> {
        Some(
            old.ascii_row(a)? == new.ascii_row(b)?
                && old[(0, a)].same_output_for::<false>(&new[(0, b)]),
        )
    };
    let middle = area.height / 2;
    if same(middle, middle)? {
        return None;
    }
    let up = same(middle + 1, middle)?;
    if !up && !same(middle - 1, middle)? {
        return None;
    }
    let mut start = 0;
    while start < middle && same(start, start)? {
        start += 1;
    }
    let mut end = area.height;
    while end > middle + 1 && same(end - 1, end - 1)? {
        end -= 1;
    }
    // Require enough avoided writes to pay for a full row plus margins.
    // This rejects sparse counters even if their values happen to shift.
    let mut needed = 2 * usize::from(area.width) + 24;
    for y in 0..area.height {
        if !old.output_row(y).is_empty() || !new.output_row(y).is_empty() {
            return None;
        }
        if y >= start && y < end - 1 {
            let (a, b) = if up { (y + 1, y) } else { (y, y + 1) };
            if !same(a, b)? {
                return None;
            }
            if needed > 0 {
                let changed = old
                    .ascii_row(b)?
                    .iter()
                    .zip(new.ascii_row(b)?)
                    .filter(|(l, r)| l != r)
                    .count();
                needed = needed.saturating_sub(changed);
            }
        }
    }
    (needed == 0).then_some(TextScroll {
        rows: start..end,
        up,
    })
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
