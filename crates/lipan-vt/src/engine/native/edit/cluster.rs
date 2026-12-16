//! Mode 2027 joins a new scalar to the glyph just before the cursor.
//! The live cell is the context, so reads, byte splits and cursor edits need
//! no pending-text buffer or separate invalidation protocol.
use super::*;
use unicode_segmentation::GraphemeCursor;
use unicode_width::UnicodeWidthStr;

const CONTEXT: usize = 32;

// GB9 attaches these marks to printable bases. Only skip remeasurement
// when the width cannot change. VS15, and VS16 after a narrow base,
// still need the full width and margin handling below.
fn stable_mark(cell: &Cell, c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}')
        || matches!(c, '\u{200d}' | '\u{fe0f}' | '\u{1f3fb}'..='\u{1f3ff}')
            && cell.c >= '\u{1f300}'
            && cell.attrs().contains(CellAttrs::WIDE_CHAR)
}

// These symbols cannot join an unmarked standalone cell. Their own
// variation selectors can change width immediately after printing.
fn symbol(c: char) -> bool {
    matches!(c, '\u{2190}'..='\u{2bff}')
}

#[inline]
pub(super) fn starts_after(cell: &Cell, c: char) -> bool {
    let flag = regional(c);
    if !(flag || independent(c) || symbol(c)) {
        return false;
    }
    // A variation selector or a combining accent ends the context for
    // GB11 and GB12/13. A trailing ZWJ still needs the boundary test.
    let marks = cell.zerowidth();
    if let Some(&last) = marks.last() {
        return matches!(last, '\u{300}'..='\u{36f}' | '\u{fe0e}' | '\u{fe0f}')
            || standalone(last)
            || (regional(cell.c) && regional(last) && marks.len() == 1);
    }
    independent(cell.c) || symbol(cell.c) || (!flag && regional(cell.c))
}

#[inline]
pub(super) fn regional(c: char) -> bool {
    matches!(c, '\u{1f1e6}'..='\u{1f1ff}')
}

// When all preceding scalars of this cell came from the same run,
// test the boundary and measure the cluster on the original UTF-8.
// The scalar path still handles shrinking glyphs and margin repairs.
#[inline]
pub(super) fn extension_width(cell: &Cell, c: char, through: &str) -> Option<usize> {
    let marks = cell.zerowidth();
    if marks.len() > CONTEXT {
        return None;
    }
    let wide = cell.attrs().contains(CellAttrs::WIDE_CHAR);
    let width = 1 + usize::from(wide);
    if wide && marks.is_empty() && regional(c) && regional(cell.c) {
        return Some(2);
    }
    if stable_mark(cell, c) || (c == '\u{200d}' && wide && marks == ['\u{fe0f}']) {
        return Some(width);
    }
    let boundary = through.len() - c.len_utf8();
    if c == '\u{fe0f}' && marks.is_empty() && (standalone(cell.c) || symbol(cell.c)) {
        // GB9. VS16 can also widen an initially narrow symbol.
        return Some(through[boundary - cell.c.len_utf8()..].width().clamp(1, 2));
    }
    if marks.last() != Some(&'\u{200d}')
        || GraphemeCursor::new(boundary, through.len(), true).is_boundary(through, 0) != Ok(false)
    {
        return None;
    }
    if c.width() == Some(2) {
        return Some(2);
    }
    let suffix: usize = marks.iter().map(|ch| ch.len_utf8()).sum();
    Some(
        through[boundary - cell.c.len_utf8() - suffix..]
            .width()
            .clamp(1, 2),
    )
}

// Reuse a short, unstyled suffix already measured in this run or
// a previous one. Match only after the first mark gives two columns. The
// previous cell cannot affect a break inside this cluster. A match
// need not be maximal: the next scalar still goes through the normal
// extension rules and Rc::make_mut detaches on further edits.
#[derive(Default)]
pub(in super::super) struct Cache(Vec<Option<(char, Rc<Style>)>>);

impl Cache {
    const SLOTS: usize = 64;

    fn slot(base: char, first: char) -> usize {
        ((base as usize * 17) ^ first as usize) % Self::SLOTS
    }

    #[inline]
    pub(super) fn apply(
        &self,
        cell: &mut Cell,
        first: char,
        rest: &mut std::str::Chars<'_>,
    ) -> bool {
        let Some(Some((base, style))) = self.0.get(Self::slot(cell.c, first)) else {
            return false;
        };
        let mut tail = rest.clone();
        if *base != cell.c
            || style.combining[0] != first
            || !style.combining[1..].iter().all(|&c| tail.next() == Some(c))
        {
            return false;
        }
        cell.style = Some(style.clone());
        *rest = tail;
        true
    }

    pub(super) fn remember(&mut self, cell: &Cell, rest: &str) {
        let Some(style) = &cell.style else { return };
        // Single marks already share storage. Learn only at a likely
        // boundary, to avoid copying the style after every appended mark.
        if !(2..=6).contains(&style.combining.len())
            || rest
                .chars()
                .next()
                .is_some_and(|c| !c.is_ascii() && !starts_after(cell, c))
            || !(independent(cell.c) || symbol(cell.c))
        {
            return;
        }
        if self.0.is_empty() {
            self.0.resize_with(Self::SLOTS, || None);
        }
        self.0[Self::slot(cell.c, style.combining[0])] = Some((cell.c, style.clone()));
    }
}

// A short cluster split between PTY reads lacks a contiguous UTF-8
// slice. Reuse an exact, previously measured extension across reads.
// Never cache the placement decision, which depends on the margins.
#[derive(Default)]
pub(in super::super) struct Boundaries(Vec<Option<Extension>>);

struct Extension {
    base: char,
    marks: [char; 3],
    count: usize,
    next: char,
    wide: bool,
}

impl Boundaries {
    fn slot(base: char, next: char) -> usize {
        ((base as usize * 17) ^ next as usize) % 32
    }

    fn get(&self, base: char, marks: &[char], next: char) -> Option<bool> {
        let e = self.0.get(Self::slot(base, next))?.as_ref()?;
        (e.base == base && e.next == next && e.marks[..e.count] == *marks).then_some(e.wide)
    }

    fn remember(&mut self, base: char, marks: &[char], next: char, wide: bool) {
        if marks.len() > 3 {
            return;
        }
        let mut e = Extension {
            base,
            marks: ['\0'; 3],
            count: marks.len(),
            next,
            wide,
        };
        e.marks[..marks.len()].copy_from_slice(marks);
        if self.0.is_empty() {
            self.0.resize_with(32, || None);
        }
        self.0[Self::slot(base, next)] = Some(e);
    }
}

impl State {
    pub(super) fn extend_cluster(&mut self, c: char, previous: Option<char>) -> bool {
        let grid = &self.screen.grid;
        if grid.x == 0 && !grid.pending_wrap {
            return false;
        }
        let x = self.previous_column();
        let y = grid.y;
        let cell = &grid.line(y)[x];
        if starts_after(cell, c) || cell.attrs().intersects(CellAttrs::SPACERS) {
            return false;
        }

        let wide = cell.attrs().contains(CellAttrs::WIDE_CHAR);
        // A one-column indicator was written in scalar mode. Enabling
        // clustering between flags must not steal its second half.
        if !wide && regional(cell.c) && regional(c) {
            return false;
        }

        let marks = cell.zerowidth();
        // The second regional indicator completes a flag without changing
        // its width, just as in extension_width for an uninterrupted run.
        if wide && marks.is_empty() && regional(c) && regional(cell.c) {
            self.combine(c, x);
            return true;
        }
        // A cell from a previous read may have been edited or reflowed.
        // Confirm its stored width before applying the same GB9 shortcut.
        if marks.is_empty()
            && stable_mark(cell, c)
            && standalone(cell.c)
            && cell.c.width() == Some(1 + usize::from(wide))
        {
            self.combine(c, x);
            return true;
        }

        // A wide base at a non-wrapping margin was suppressed, or replaced
        // on a one-column grid. VS15 can still make it fit. Use the same
        // preceding scalar as REP, including across reads split before VS15.
        let base = if c == '\u{fe0e}'
            && grid.pending_wrap
            && !wide
            && marks.is_empty()
            && (grid.cols == 1 || !self.flags.contains(ModeFlags::LINE_WRAP))
        {
            previous
                .filter(|ch| ch.width() == Some(2))
                .unwrap_or(cell.c)
        } else {
            cell.c
        };
        let wants_wide = if let Some(result) = self.boundaries.get(base, marks, c) {
            result
        } else {
            // Bound lookback separately from the cell's retention limit.
            let mut bytes = [0; 4 * (CONTEXT + 2)];
            let mut len = base.encode_utf8(&mut bytes).len();
            for ch in &marks[marks.len().saturating_sub(CONTEXT)..] {
                len += ch.encode_utf8(&mut bytes[len..]).len();
            }
            let boundary = len;
            len += c.encode_utf8(&mut bytes[len..]).len();
            let Ok(text) = str::from_utf8(&bytes[..len]) else {
                return false;
            };
            // Only the break before the final scalar matters. Avoid a
            // second pass looking for the start of the entire grapheme.
            if GraphemeCursor::new(boundary, len, true).is_boundary(text, 0) != Ok(false) {
                return false;
            }

            let wants_wide = if marks.len() > CONTEXT {
                wide
            } else {
                text.width() >= 2 || regional(cell.c)
            };
            self.boundaries.remember(base, marks, c, wants_wide);
            wants_wide
        };
        if !wide && wants_wide && x + 1 == grid.cols {
            if grid.cols == 1 {
                self.write(char::REPLACEMENT_CHARACTER, CellAttrs::empty());
                return true;
            }
            if !self.flags.contains(ModeFlags::LINE_WRAP) {
                return true;
            }
        }

        if base != cell.c {
            if grid.cols == 1 {
                self.screen.grid.line_mut(y)[x].c = base;
            } else {
                self.write(base, CellAttrs::empty());
            }
        }
        self.combine(c, x);
        match (wide, wants_wide) {
            (false, true) => self.widen(x, y),
            (true, false) => {
                let grid = &mut self.screen.grid;
                let row = grid.line_mut(y);
                row[x].flags &= !CellAttrs::WIDE_CHAR.bits();
                row[x + 1] = Cell::default();
                grid.x = x + 1;
                grid.pending_wrap = false;
            }
            _ => {}
        }
        true
    }

    fn widen(&mut self, x: usize, y: usize) {
        let grid = &mut self.screen.grid;
        let head = if x + 1 == grid.cols {
            // Preserve the original glyph's style and hyperlink even if an
            // SGR or OSC sequence intervened before the variation selector.
            let glyph = std::mem::take(&mut grid.line_mut(y)[x]);
            self.write(' ', CellAttrs::LEADING_WIDE_CHAR_SPACER);
            self.wrap();
            self.write(glyph.c, CellAttrs::WIDE_CHAR);
            let grid = &mut self.screen.grid;
            let y = grid.y;
            grid.line_mut(y)[0] = glyph;
            0
        } else {
            if self.insert {
                self.shift(1, true);
            }
            x
        };
        let grid = &mut self.screen.grid;
        let y = grid.y;
        grid.line_mut(y)[head].flags |= CellAttrs::WIDE_CHAR.bits();
        grid.x = head + 1;
        self.write(' ', CellAttrs::WIDE_CHAR_SPACER);
        self.advance();
    }
}

#[cfg(test)]
mod tests {
    use unicode_segmentation::UnicodeSegmentation;

    #[test]
    fn symbols_start_after_an_unmarked_base() {
        for c in '\u{2190}'..='\u{2bff}' {
            for base in [' ', 'é', '木', '😀'] {
                assert_eq!(
                    format!("{base}{c}").graphemes(true).count(),
                    2,
                    "{base:?} {c:?}"
                );
            }
        }
    }
}
