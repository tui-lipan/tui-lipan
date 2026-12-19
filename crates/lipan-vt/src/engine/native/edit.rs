//! Editing is confined to live rows. All scrolls go through one eviction path.
use super::*;
use unicode_width::UnicodeWidthChar;

pub(super) mod cluster;

enum RowMotion {
    Advance,
    ScrollUp,
    ScrollDown,
}

impl Cell {
    // Erasing a colored line often keeps its existing background.
    // Avoid cloning and dropping a reference to the same style per cell.
    pub(super) fn fill_blanks(&self, cells: &mut [Cell]) {
        if let Some(style) = &self.style {
            for cell in cells {
                cell.c = ' ';
                cell.flags = 0;
                if !cell.style.as_ref().is_some_and(|s| Rc::ptr_eq(s, style)) {
                    cell.style = Some(Rc::clone(style));
                }
            }
        } else {
            for cell in cells {
                *cell = Cell::default();
            }
        }
    }
}

impl State {
    #[inline]
    fn damage(&mut self, y: usize, left: usize, right: usize) {
        self.damage_cells(y, left, right);
        self.repair_padding(y, left);
    }

    #[inline]
    fn damage_cells(&mut self, y: usize, left: usize, right: usize) {
        let grid = &self.screen.grid;
        self.step.grid_mutated = true;
        self.damage.add_row(y + grid.offset, left, right, grid.rows);
    }

    fn repair_padding(&mut self, y: usize, left: usize) {
        let grid = &mut self.screen.grid;
        if left == 0
            && !grid.starts_wide(y)
            && grid.repair_wrap_padding(y)
            && let Some(previous) = (y + grid.offset).checked_sub(1)
        {
            let last = grid.cols - 1;
            self.damage.add_row(previous, last, last, grid.rows);
        }
    }

    pub(super) fn scroll(&mut self, top: usize, bottom: usize, n: usize, up: bool) {
        let motion = if up {
            RowMotion::ScrollUp
        } else {
            RowMotion::ScrollDown
        };
        self.move_rows(top, bottom, n, motion);
    }

    fn move_rows(&mut self, top: usize, bottom: usize, n: usize, motion: RowMotion) {
        if top >= bottom || n == 0 {
            return;
        }
        let blank = self.blank();
        let grid = &mut self.screen.grid;
        let n = n.min(bottom - top);
        // An explicit upward edit moves the bottom row away from the
        // continuation below the region. Autowrap creates a new one.
        if matches!(motion, RowMotion::ScrollUp) && bottom < grid.rows {
            grid.detach_wrap_before(bottom);
        }
        if !matches!(motion, RowMotion::ScrollDown) {
            let lost = grid.scroll_up(top, bottom, n, &blank);
            if !self.flags.contains(ModeFlags::ALT_SCREEN) {
                self.step.evicted += lost;
            }
        } else {
            grid.scroll_down(top, bottom, n, &blank);
        }
        // Line feeds and autowrap leave the header above the margin
        // intact, including its trailing spaces. A displaced wide glyph
        // can still leave padding behind that needs to become a space.
        let detached = match motion {
            RowMotion::Advance => top != 0 && grid.repair_wrap_padding(top),
            RowMotion::ScrollUp => top != 0 && grid.detach_wrap_before(top),
            RowMotion::ScrollDown => grid.detach_wrap_before(top),
        };
        self.step.grid_mutated = true;
        if top == 0 || grid.offset != 0 {
            self.damage.mark_full();
        } else {
            if detached {
                self.damage
                    .add_row(top - 1, grid.cols - 1, grid.cols - 1, grid.rows);
            }
            for y in top..bottom {
                self.damage.add_row(y, 0, grid.cols - 1, grid.rows);
            }
        }
    }

    pub(super) fn index(&mut self, down: bool) {
        let grid = &mut self.screen.grid;
        // IND, RI and line feeds move once at the physical column.
        // A pending advance would move the next print a second time.
        grid.pending_wrap = false;
        if down && grid.y + 1 == self.bottom {
            self.move_rows(self.top, self.bottom, 1, RowMotion::Advance);
        } else if !down && grid.y == self.top {
            self.move_rows(self.top, self.bottom, 1, RowMotion::ScrollDown);
        } else if down {
            grid.y = (grid.y + 1).min(grid.rows - 1);
        } else {
            grid.y = grid.y.saturating_sub(1);
        }
    }

    pub(super) fn position(&mut self, row: usize, col: usize) {
        let grid = &mut self.screen.grid;
        grid.y = if self.origin {
            (self.top + row).min(self.bottom - 1)
        } else {
            row.min(grid.rows - 1)
        };
        grid.x = col.min(grid.cols - 1);
        grid.pending_wrap = false;
    }

    pub(super) fn line_feed(&mut self) {
        self.width_recovery = None;
        self.index(true);
        if self.newline {
            self.carriage_return();
        }
    }

    pub(super) fn carriage_return(&mut self) {
        self.width_recovery = None;
        self.screen.grid.x = 0;
        self.screen.grid.pending_wrap = false;
    }

    pub(super) fn relative(&mut self, dy: isize, dx: isize) {
        let grid = &mut self.screen.grid;
        let top = if grid.y >= self.top { self.top } else { 0 };
        let bottom = if grid.y < self.bottom {
            self.bottom
        } else {
            grid.rows
        };
        grid.y = grid.y.saturating_add_signed(dy).clamp(top, bottom - 1);
        grid.x = grid.x.saturating_add_signed(dx).min(grid.cols - 1);
        grid.pending_wrap = false;
    }

    fn wrap(&mut self) {
        if self.flags.contains(ModeFlags::LINE_WRAP) {
            let g = &mut self.screen.grid;
            // CBT can move left without cancelling the pending line advance.
            // Only a cursor still at the margin joins the rows for reflow.
            let (y, x) = (g.y, g.x);
            let at_margin = x + 1 == g.cols;
            if at_margin {
                g.set_wrapped(y, true);
            }
            g.x = 0;
            if at_margin {
                self.damage(y, x, x);
            }
            self.index(true);
        }
    }

    pub(super) fn tab(&mut self, n: usize, forward: bool, write: bool) {
        let g = &mut self.screen.grid;
        // HT is clamped at the margin. A later print commits the pending
        // wrap, but cursor motion or erase can still cancel it.
        if write && g.pending_wrap && g.x + 1 == g.cols {
            return;
        }
        let old = g.x;
        for _ in 0..n {
            if forward {
                if write && g.line(g.y)[g.x].c == ' ' {
                    let x = g.x;
                    g.line_mut(g.y)[x].c = '\t';
                }
                if g.x + 1 == g.cols {
                    break;
                }
                g.x += 1;
                while g.x + 1 < g.cols && !self.tabs[g.x] {
                    g.x += 1;
                }
            } else {
                if g.x == 0 {
                    break;
                }
                g.x -= 1;
                while g.x > 0 && !self.tabs[g.x] {
                    g.x -= 1;
                }
            }
        }
        if write {
            let (x, y) = (g.x, g.y);
            // HT only annotates an existing blank.
            self.damage_cells(y, old, x);
        }
    }

    fn previous_column(&self) -> usize {
        let g = &self.screen.grid;
        let y = g.y;
        let mut x = if g.pending_wrap {
            g.x
        } else {
            g.x.saturating_sub(1)
        };
        if g.line(y)[x].attrs().contains(CellAttrs::WIDE_CHAR_SPACER) {
            x = x.saturating_sub(1);
        }
        x
    }

    fn combine(&mut self, c: char, x: usize) {
        let g = &mut self.screen.grid;
        let y = g.y;
        let cell = &mut g.line_mut(y)[x];
        Self::append_mark(&mut self.accents, cell, c);
        let right = x + usize::from(cell.attrs().contains(CellAttrs::WIDE_CHAR));
        self.damage(y, x, right);
    }

    fn append_mark(accents: &mut Accents, cell: &mut Cell, c: char) {
        // Keep a bounded set of unstyled suffixes. Sharing the same Rc
        // also lets history compare otherwise identical styles cheaply.
        if cell.style.is_none() {
            let accent = &mut accents[c as usize % accents.len()];
            if accent
                .as_ref()
                .is_none_or(|s| s.combining.as_slice() != [c])
            {
                *accent = Some(Rc::new(Style {
                    combining: smallvec::smallvec![c],
                    ..Style::default()
                }));
            }
            cell.style.clone_from(accent);
        } else if let Some(style) = &mut cell.style {
            if style.combining.len() >= 1024 {
                return;
            }
            Rc::make_mut(style).combining.push(c);
        }
    }

    pub(super) fn append_letters(&mut self, text: &str) -> bool {
        let grid = &mut self.screen.grid;
        if !self.insert
            && !self.screen.charsets[self.screen.charset]
            && self.screen.pen.flags == 0
            && self.screen.pen.style.is_none()
            && let Some(end) = grid.append_letters(text)
        {
            self.width_recovery = None;
            self.last = text.chars().next_back();
            let (x, y) = (grid.x, grid.y);
            self.end_run(end);
            self.damage(y, x, end - 1);
            return true;
        }
        false
    }

    // Write a mixed run with one row lookup and damage span. A wrap,
    // a wide cell being overwritten or a mark on a previous glyph needs
    // the same handling as a single character read.
    pub(super) fn print_unicode(&mut self, text: &str) {
        if self.insert || self.screen.charsets[self.screen.charset] {
            for c in text.chars() {
                self.put(c);
            }
            return;
        }
        if self.append_letters(text) {
            return;
        }
        let clustered = self.grapheme_clustering;
        let mut chars = text.chars();
        while !chars.as_str().is_empty() {
            let mut head = if clustered { self.previous_column() } else { 0 };
            let grid = &mut self.screen.grid;
            let (x, y) = (grid.x, grid.y);
            let pen = &self.screen.pen;
            let mut end = x;
            let mut fallback = None;
            if !grid.pending_wrap {
                let wrapped = grid.wrapped(grid.history_size() + y);
                let cells = grid.line_mut(y);
                while let Some(c) = chars.next() {
                    let width = if c.is_ascii() {
                        1
                    } else {
                        if clustered && !cluster::starts_after(&cells[head], c) {
                            // Only a base just written in this run has its
                            // full context available in the input slice.
                            let consumed = text.len() - chars.as_str().len();
                            if end > x
                                && let Some(width) =
                                    cluster::extension_width(&cells[head], c, &text[..consumed])
                            {
                                // Resolve occupancy before reusing a suffix. A
                                // selector can widen a narrow base only when the
                                // adjacent column is safe to overwrite.
                                if width == 2
                                    && end - head == 1
                                    // At column zero the narrow base can release
                                    // padding on the previous row. Commit it
                                    // before widening, as on a split read.
                                    && head != 0
                                    && end < cells.len()
                                    && cells[end].flags & WIDE == 0
                                {
                                    cells[head].flags |= CellAttrs::WIDE_CHAR.bits();
                                    cells[end] = Cell {
                                        c: ' ',
                                        flags: pen.flags | CellAttrs::WIDE_CHAR_SPACER.bits(),
                                        style: pen.style.clone(),
                                    };
                                    end += 1;
                                }
                                if width == end - head {
                                    let cell = &mut cells[head];
                                    if width == 2
                                        && cell.style.is_none()
                                        && self.clusters.apply(cell, c, &mut chars)
                                    {
                                        continue;
                                    }
                                    Self::append_mark(&mut self.accents, cell, c);
                                    if width == 2 && pen.style.is_none() {
                                        self.clusters.remember(cell, chars.as_str());
                                    }
                                    continue;
                                }
                            }
                            fallback = Some(c);
                            break;
                        }
                        let Some(w) = c.width() else {
                            fallback = Some(c);
                            break;
                        };
                        if clustered && cluster::regional(c) {
                            2
                        } else {
                            w.min(2)
                        }
                    };
                    if width == 0 && end > x && !clustered {
                        Self::append_mark(&mut self.accents, &mut cells[head], c);
                        continue;
                    }
                    const WIDE: u16 =
                        CellAttrs::WIDE_CHAR.bits() | CellAttrs::WIDE_CHAR_SPACER.bits();
                    if width == 0
                        || end + width > cells.len()
                        || cells[end].flags & WIDE != 0
                        || width == 2 && cells[end + 1].flags & WIDE != 0
                        // A width change on a blank needs only the live
                        // cell. Save overwritten content on the scalar path.
                        || width == 2 && clustered
                            && (cells[end + 1] != Cell::default() || wrapped && end + 2 == cells.len())
                            && cluster::can_shrink(c)
                    {
                        fallback = Some(c);
                        break;
                    }
                    head = end;
                    cells[end] = Cell {
                        c,
                        flags: pen.flags,
                        style: pen.style.clone(),
                    };
                    if width == 2 {
                        cells[end].flags |= CellAttrs::WIDE_CHAR.bits();
                        cells[end + 1] = Cell {
                            c: ' ',
                            flags: pen.flags | CellAttrs::WIDE_CHAR_SPACER.bits(),
                            style: pen.style.clone(),
                        };
                    }
                    end += width;
                }
                if clustered && end > x {
                    self.width_recovery = None;
                    self.last = Some(cells[head].c);
                }
            } else {
                fallback = chars.next();
            }
            if end > x {
                self.end_run(end);
                self.damage(y, x, end - 1);
            }
            if let Some(c) = fallback {
                self.put(c);
            } else {
                self.last = text.chars().next_back();
            }
        }
    }

    // In insert mode, shifting once per character repeatedly moves the
    // same suffix. Shift once per row instead. The two cuts of shift()
    // clear any split wide glyphs before the inserted cells are written.
    fn insert_ascii(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            if self.screen.grid.pending_wrap {
                self.wrap();
            }
            let g = &self.screen.grid;
            let (x, y, cols) = (g.x, g.y, g.cols);
            if x + 1 == cols {
                self.put(char::from(bytes[0]));
                bytes = &bytes[1..];
                continue;
            }
            let n = bytes.len().min(cols - x);
            if self.screen.pen == Cell::default() && self.screen.grid.insert_ascii(&bytes[..n]) {
                self.damage(y, x.saturating_sub(1), cols - 1);
            } else {
                self.shift(n, true);
                let pen = &self.screen.pen;
                let cells = &mut self.screen.grid.line_mut(y)[x..x + n];
                for (cell, &b) in cells.iter_mut().zip(bytes) {
                    cell.c = char::from(b);
                    cell.flags = pen.flags;
                    cell.style.clone_from(&pen.style);
                }
            }
            self.last = Some(char::from(bytes[n - 1]));
            self.end_run(x + n);
            bytes = &bytes[n..];
        }
    }

    // A contiguous overwrite needs only one row lookup and one damage
    // span. Fall back to the scalar path at either half of a wide glyph.
    pub(super) fn print_ascii(&mut self, mut bytes: &[u8]) {
        self.width_recovery = None;
        if self.screen.charsets[self.screen.charset] {
            for &b in bytes {
                self.put(char::from(b));
            }
            return;
        }
        if self.insert {
            self.insert_ascii(bytes);
            return;
        }
        while !bytes.is_empty() {
            let g = &mut self.screen.grid;
            if g.pending_wrap {
                self.put(char::from(bytes[0]));
                bytes = &bytes[1..];
                continue;
            }
            let (x, y) = (g.x, g.y);
            let len = bytes.len().min(g.cols - x);
            let pen = &self.screen.pen;
            if !g.print_cached(y, x, &bytes[..len], pen) {
                let dest = &mut g.line_mut(y)[x..x + len];
                if dest[0].attrs().contains(CellAttrs::WIDE_CHAR_SPACER)
                    || dest[len - 1].attrs().contains(CellAttrs::WIDE_CHAR)
                {
                    for &b in &bytes[..len] {
                        self.put(char::from(b));
                    }
                    bytes = &bytes[len..];
                    continue;
                }
                for (cell, &b) in dest.iter_mut().zip(bytes) {
                    cell.c = char::from(b);
                    cell.flags = pen.flags;
                    cell.style.clone_from(&pen.style);
                }
            }
            self.last = Some(char::from(bytes[len - 1]));
            self.end_run(x + len);
            self.damage(y, x, x + len - 1);
            bytes = &bytes[len..];
        }
    }

    #[inline]
    pub(super) fn put(&mut self, mut c: char) {
        self.last = Some(c);
        if let Some(recovery) = self.width_recovery.take()
            && c == '\u{fe0e}'
            && self.grapheme_clustering
        {
            let (base, pen) = self.restore_wide(*recovery);
            // An intervening SGR or OSC 8 changes the next glyph's pen.
            let next_pen = std::mem::replace(&mut self.screen.pen, pen);
            self.place(base, 1);
            self.combine(c, self.previous_column());
            self.screen.pen = next_pen;
            return;
        }
        let width = if c.is_ascii() {
            1
        } else {
            let Some(mut w) = c.width() else { return };
            if self.grapheme_clustering {
                if self.extend_cluster(c) || w == 0 {
                    return;
                }
                // A regional indicator begins a two-column flag, even
                // before its other half arrives in a later write.
                if cluster::regional(c) {
                    w = 2;
                }
            } else if w == 0 {
                self.combine(c, self.previous_column());
                return;
            }
            w.min(2)
        };
        if self.screen.grid.pending_wrap {
            self.wrap();
        }
        if self.screen.charsets[self.screen.charset] {
            // DEC Special Graphics maps the last 32 printable ASCII codes.
            if ('_'..='~').contains(&c) {
                const GRAPHICS: [char; 32] = [
                    ' ', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼',
                    '⎺', '⎻', '─', '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
                ];
                c = GRAPHICS[c as usize - '_' as usize];
            }
        }
        if width == 2 && self.grapheme_clustering && cluster::can_shrink(c) {
            self.remember_wide(c);
        }
        self.place(c, width);
    }

    fn place(&mut self, mut c: char, mut width: usize) {
        // Insert mode shifts the input row only. A wide glyph forced to
        // the next row must not shift a second row of application text.
        if self.insert && self.screen.grid.x + width < self.screen.grid.cols {
            if width == 2 && self.screen.grid.x == 0 {
                // Inserting a wide glyph at the left margin must preserve
                // its wrap padding through the shift's temporary blank.
                self.shift_cells(width, true);
            } else {
                self.shift(width, true);
            }
        }
        if width == 2 && self.screen.grid.x + 1 == self.screen.grid.cols {
            if self.screen.grid.cols == 1 {
                width = 1;
                c = char::REPLACEMENT_CHARACTER;
            } else if self.flags.contains(ModeFlags::LINE_WRAP) {
                // A glyph that cannot fit starts on the next row. Only a
                // blank margin is padding. Keep any existing character or
                // the trailing half of a wide pair for copying and reflow.
                let grid = &self.screen.grid;
                let margin = &grid.line(grid.y)[grid.x];
                if margin.c == ' '
                    && !margin.attrs().contains(CellAttrs::WIDE_CHAR_SPACER)
                    && margin.zerowidth().is_empty()
                {
                    self.write(' ', CellAttrs::LEADING_WIDE_CHAR_SPACER);
                }
                self.wrap();
            } else {
                self.screen.grid.pending_wrap = true;
                return;
            }
        }
        if width == 2 {
            self.write(c, CellAttrs::WIDE_CHAR);
            self.screen.grid.x += 1;
            self.write(' ', CellAttrs::WIDE_CHAR_SPACER);
        } else {
            self.write(c, CellAttrs::empty());
        }
        self.advance();
    }

    #[inline]
    fn advance(&mut self) {
        let grid = &mut self.screen.grid;
        // A backtab or a wider alternate screen can leave a deferred
        // advance away from the margin. With autowrap off, the next print
        // consumes that advance in place. Subsequent combining characters
        // must see the glyph we just wrote, not the next blank column.
        let end = grid.x + 1;
        self.end_run(end);
    }

    /// Move past a write that ended before column `end`. Overwriting the
    /// last cell removes the row's old continuation: only a later autowrap
    /// joins it to the next row again.
    #[inline]
    fn end_run(&mut self, end: usize) {
        let grid = &mut self.screen.grid;
        grid.pending_wrap = end == grid.cols;
        if grid.pending_wrap {
            grid.x = end - 1;
            grid.set_wrapped(grid.y, false);
        } else {
            grid.x = end;
        }
    }

    #[inline]
    fn write(&mut self, c: char, extra: CellAttrs) {
        let grid = &mut self.screen.grid;
        let (x, y) = (grid.x, grid.y);
        let row = grid.line_mut(y);
        let old = row[x].flags;
        let orphan = if old & CellAttrs::WIDE_CHAR.bits() != 0 && x + 1 < row.len() {
            Some(x + 1)
        } else if old & CellAttrs::WIDE_CHAR_SPACER.bits() != 0
            && x > 0
            && extra != CellAttrs::WIDE_CHAR_SPACER
        {
            Some(x - 1)
        } else {
            None
        };
        let pen = &self.screen.pen;
        row[x] = Cell {
            c,
            flags: pen.flags | extra.bits(),
            style: pen.style.clone(),
        };
        if let Some(other) = orphan {
            // The partner outside the overwritten cell is an erase, so it
            // keeps the active background but no glyph or hyperlink.
            let blank = self.blank();
            self.screen.grid.line_mut(y)[other] = blank;
            self.damage(y, x.min(other), x.max(other));
        } else {
            self.damage(y, x, x);
        }
    }

    pub(super) fn shift(&mut self, n: usize, right: bool) {
        self.shift_cells(n, right);
        let g = &self.screen.grid;
        self.repair_padding(g.y, g.x.saturating_sub(1));
    }

    fn shift_cells(&mut self, n: usize, right: bool) {
        let blank = self.blank();
        let grid = &mut self.screen.grid;
        let (x, y, end) = (grid.x, grid.y, grid.cols);
        let n = n.min(end - x);
        self.step.grid_mutated = true;
        self.damage
            .add_row(y + grid.offset, x.saturating_sub(1), end - 1, grid.rows);
        if blank.style.is_none() && grid.shift_ascii(n, right) {
            return;
        }
        grid.shift_cells(n, right, blank);
    }

    /// DECSEL/DECSED operate in place. In particular DECSED 2 must
    /// leave protected text on screen, without pushing rows into history.
    pub(super) fn selective_erase(&mut self, mode: u16, display: bool) {
        let grid = &self.screen.grid;
        let (x, y, cols) = (grid.x, grid.y, grid.cols);
        let first = if display && mode != 0 { 0 } else { y };
        let last = if display && mode != 1 {
            grid.rows - 1
        } else {
            y
        };
        for row in first..=last {
            let start = if row == y && mode == 0 { x } else { 0 };
            let end = if row == y && mode == 1 { x + 1 } else { cols };
            self.erase_range(row, start, end, true);
        }
        self.screen.grid.pending_wrap = false;
    }

    pub(super) fn erase(&mut self, y: usize, start: usize, end: usize) {
        self.erase_range(y, start, end, false);
    }

    fn erase_range(&mut self, y: usize, start: usize, end: usize, selective: bool) {
        if start >= end {
            return;
        }
        let blank = self.blank();
        let grid = &mut self.screen.grid;
        if !selective && start == 0 && end == grid.cols {
            grid.erase_line(y, &blank);
            self.damage_cells(y, start, end - 1);
            return;
        }
        if !selective && blank.style.is_none() && grid.erase_cached(y, start, end) {
            self.damage_cells(y, start, end - 1);
            return;
        }
        let row = grid.line_mut(y);
        let start = if row[start].attrs().contains(CellAttrs::WIDE_CHAR_SPACER) {
            start.saturating_sub(1)
        } else {
            start
        };
        let end = if end < row.len() && row[end - 1].attrs().contains(CellAttrs::WIDE_CHAR) {
            end + 1
        } else {
            end
        };
        let clear_wrap = if selective {
            // Use the leading cell for both halves, including when a
            // variation selector widened an already protected character.
            let mut col = start;
            let mut erased_last = false;
            while col < end {
                let attrs = row[col].attrs();
                let next = (col + 1 + usize::from(attrs.contains(CellAttrs::WIDE_CHAR))).min(end);
                if !attrs.contains(CellAttrs::PROTECTED) {
                    blank.fill_blanks(&mut row[col..next]);
                    erased_last = next == end;
                }
                col = next;
            }
            erased_last
        } else {
            blank.fill_blanks(&mut row[start..end]);
            true
        };
        if clear_wrap && end == grid.cols {
            grid.set_wrapped(y, false);
            if !selective && blank.style.is_none() {
                grid.cache_erased_line(y, start);
            }
        }
        // An erase leaves the preceding wrap intact. Its padding is
        // structural until a replacement is actually written here.
        self.damage_cells(y, start, end - 1);
    }

    pub(super) fn clear(&mut self, mode: u16) {
        let grid = &mut self.screen.grid;
        let (x, y, cols, rows) = (grid.x, grid.y, grid.cols, grid.rows);
        match mode {
            0 => {
                self.erase(y, x, cols);
                for i in y + 1..rows {
                    self.erase(i, 0, cols);
                }
            }
            1 => {
                for i in 0..y {
                    self.erase(i, 0, cols);
                }
                self.erase(y, 0, x + 1);
            }
            2 => {
                let count = if self.flags.contains(ModeFlags::ALT_SCREEN) {
                    0
                } else {
                    (0..rows)
                        .rfind(|&i| grid.line_has_content(i))
                        .map_or(0, |i| i + 1)
                };
                self.scroll(0, rows, count, true);
                for i in 0..rows - count {
                    self.erase(i, 0, cols);
                }
            }
            3 => {
                self.step.evicted += grid.clear_history();
                if !self.flags.contains(ModeFlags::ALT_SCREEN) {
                    self.history_clear_epoch = self.history_clear_epoch.wrapping_add(1);
                }
                self.step.grid_mutated = true;
                self.damage.mark_full();
            }
            _ => {}
        }
    }

    pub(super) fn save(&mut self) {
        self.screen.save();
    }
    pub(super) fn restore(&mut self) {
        let s = &mut self.screen;
        s.grid.x = s.saved.x.min(s.grid.cols - 1);
        s.grid.y = s.saved.y.min(s.grid.rows - 1);
        s.grid.pending_wrap = s.saved.pending_wrap(s.grid.cols);
        s.pen = s.saved.pen.clone();
        s.charset = s.saved.charset;
        s.charsets = s.saved.charsets;
    }
}
