//! Stream the affected logical lines through one output row. Cold rows
//! that still fit and do not belong to a wrapped line move as-is. Rows
//! without anchors are split and joined as UTF-8 text with style spans,
//! and a split row that differs from a recent output row in a few columns
//! shares its base like a scrolled row does. ASCII text needs no column
//! table, so plain history moves as byte slices. The queue stays bounded
//! even when a wide history shrinks to one column.
use std::rc::Rc;

use super::{
    Cell, CellAttrs, Content, Edits, Grid, Line, NO_EDITS, PromptAnchor, Record, ResizeOutcome,
    ResizeRequest, Run, Saved, Style, VecDeque,
};

#[derive(Clone, Copy)]
enum Target {
    Cursor,
    Prompt,
    Image(usize),
}

// A non-default style span of the pending logical line, in its columns.
struct Span {
    start: usize,
    end: usize,
    flags: u16,
    style: Option<Rc<Style>>,
}

// The unread tail of a logical line, one scalar per column. ASCII columns
// take one byte each, so only multibyte scalars record a position.
#[derive(Default)]
struct Pending {
    text: String,
    // Each multibyte scalar's column and the extra bytes up to its end.
    multibyte: Vec<(usize, usize)>,
    spans: Vec<Span>,
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn extra(&self) -> usize {
        self.multibyte.last().map_or(0, |m| m.1)
    }

    fn len(&self) -> usize {
        self.text.len() - self.extra()
    }

    fn byte(&self, col: usize) -> usize {
        let i = self.multibyte.partition_point(|m| m.0 < col);
        col + i.checked_sub(1).map_or(0, |i| self.multibyte[i].1)
    }

    // Append `text`; `ascii` skips the scan for multibyte scalars.
    fn push(&mut self, text: &str, ascii: bool) {
        if !ascii && !text.is_ascii() {
            let (mut col, mut extra) = (self.len(), self.extra());
            for c in text.chars() {
                if c.len_utf8() > 1 {
                    extra += c.len_utf8() - 1;
                    self.multibyte.push((col, extra));
                }
                col += 1;
            }
        }
        self.text.push_str(text);
    }

    // Append the first `cols` scalars of `text` with `edits` applied. Edit
    // columns ascend, as `Saved::patch` and `diff` write them.
    fn append(&mut self, text: &str, cols: usize, edits: Option<&Edits>) {
        let ascii = text.is_ascii();
        let count = if ascii {
            text.len()
        } else {
            text.chars().count()
        };
        let text = if count <= cols {
            text
        } else if ascii {
            &text[..cols]
        } else {
            text.char_indices()
                .nth(cols)
                .map_or(text, |(end, _)| &text[..end])
        };
        let taken = count.min(cols);
        // `from` is the byte where column `col` of `text` starts.
        let (mut from, mut col) = (0, 0);
        for (&x, &c) in edits.iter().flat_map(|e| e.columns.iter().zip(&e.chars)) {
            let x = usize::from(x);
            if x >= taken || x < col {
                break;
            }
            let at = if ascii {
                x
            } else {
                from + text[from..]
                    .char_indices()
                    .nth(x - col)
                    .map_or(0, |(i, _)| i)
            };
            self.push(&text[from..at], ascii);
            self.push(c.encode_utf8(&mut [0; 4]), c.is_ascii());
            from = at + text[at..].chars().next().map_or(0, char::len_utf8);
            col = x + 1;
        }
        self.push(&text[from..], ascii);
    }

    // Pad with blanks or cut to `cols` columns.
    fn resize(&mut self, cols: usize) {
        let len = self.len();
        if cols < len {
            self.text.truncate(self.byte(cols));
            let keep = self.multibyte.partition_point(|m| m.0 < cols);
            self.multibyte.truncate(keep);
        } else {
            self.text.extend(std::iter::repeat_n(' ', cols - len));
        }
    }

    fn clear(&mut self) {
        self.text.clear();
        self.multibyte.clear();
        self.spans.clear();
    }

    fn flags_at(&self, x: usize) -> u16 {
        let i = self.spans.partition_point(|s| s.end <= x);
        self.spans
            .get(i)
            .filter(|s| s.start <= x)
            .map_or(0, |s| s.flags)
    }

    fn push_span(&mut self, start: usize, end: usize, flags: u16, style: &Option<Rc<Style>>) {
        if start >= end {
            return;
        }
        if let Some(last) = self.spans.last_mut()
            && last.end == start
            && last.flags == flags
            && last.style.as_ref().map(Rc::as_ptr) == style.as_ref().map(Rc::as_ptr)
        {
            last.end = end;
            return;
        }
        self.spans.push(Span {
            start,
            end,
            flags,
            style: style.clone(),
        });
    }

    // Forget the first `read` columns.
    fn consume(&mut self, read: usize) {
        if read == 0 {
            return;
        }
        let bytes = self.byte(read);
        self.text.drain(..bytes);
        let first = self.multibyte.partition_point(|m| m.0 < read);
        self.multibyte.drain(..first);
        for m in &mut self.multibyte {
            m.0 -= read;
            m.1 -= bytes - read;
        }
        self.spans.retain_mut(|s| {
            s.start = s.start.saturating_sub(read);
            s.end = s.end.saturating_sub(read);
            s.start < s.end
        });
    }

    fn drain_cells(&mut self, out: &mut Vec<Cell>) {
        let mut spans = self.spans.drain(..).peekable();
        for (x, c) in self.text.chars().enumerate() {
            while spans.next_if(|s| s.end <= x).is_some() {}
            let (flags, style) = match spans.peek() {
                Some(s) if s.start <= x => (s.flags, s.style.clone()),
                _ => (0, None),
            };
            out.push(Cell { c, flags, style });
        }
        drop(spans);
        self.clear();
    }
}

// A recent output record that later rows may refer to.
enum Recent {
    Row(usize),
    Shared(Rc<Record>),
}

const RECENT: usize = 4;

struct Reflow {
    cols: usize,
    capacity: usize,
    output: VecDeque<Saved>,
    current: Vec<Cell>,
    pending: Pending,
    recent: Vec<Recent>,
    text: String,
    runs: Vec<Run>,
    evicted: usize,
    marks: Vec<(usize, usize, Target)>,
    cursor: (usize, usize),
    prompt: Option<PromptAnchor>,
    images: Option<Vec<Option<(usize, u16)>>>,
}

impl Reflow {
    fn push(&mut self, row: Saved) {
        if self.output.len() == self.capacity {
            self.evicted += 1;
            self.output.pop_front();
        }
        self.output.push_back(row);
    }

    fn flush(&mut self, wrapped: bool) {
        let mut row = Saved::default();
        row.write(&self.current, wrapped);
        self.push(row);
        self.current.clear();
    }

    fn next_row(&self) -> usize {
        self.evicted + self.output.len()
    }

    fn position(&mut self, line: usize, col: usize) {
        while let Some(&(y, x, target)) = self.marks.last() {
            if (line, col) != (y, x) {
                break;
            }
            self.marks.pop();
            let y = self.next_row();
            let x = self.current.len();
            match target {
                Target::Cursor => self.cursor = (y, x),
                Target::Prompt => {
                    self.prompt = Some(PromptAnchor {
                        absolute_line: y,
                        column: x.min(self.cols - 1),
                    })
                }
                Target::Image(i) => {
                    if let Some(images) = &mut self.images {
                        images[i] = Some((y, x.min(self.cols - 1) as u16));
                    }
                }
            }
        }
    }

    // Join a row onto the pending logical line and emit every complete
    // output row without decoding cells. Decline rows whose wide glyphs
    // need narrowing or carry a leading spacer anywhere but the wrap point.
    fn append_compact(&mut self, row: &Saved, width: usize) -> bool {
        let (record, edits) = match &row.data {
            Content::Full(record) => (record, None),
            Content::Patch { base, edits } => (base.as_ref(), Some(edits)),
        };
        let wide = (CellAttrs::WIDE_CHAR
            | CellAttrs::WIDE_CHAR_SPACER
            | CellAttrs::LEADING_WIDE_CHAR_SPACER)
            .bits();
        let leading = CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();
        let len = if row.wrapped {
            width
        } else {
            usize::from(row.used)
        };
        let mut spacer = false;
        for run in &record.runs {
            if run.flags & wide == 0 {
                continue;
            }
            if self.cols == 1 {
                return false;
            }
            if run.flags & leading != 0 {
                if !row.wrapped || usize::from(run.start) + 1 != len || usize::from(run.end) != len
                {
                    return false;
                }
                spacer = true;
            }
        }
        let start = self.pending.len();
        self.pending.append(&record.text, len, edits);
        let len = len - usize::from(spacer);
        self.pending.resize(start + len);
        for run in &record.runs {
            let end = usize::from(run.end).min(len);
            self.pending.push_span(
                start + usize::from(run.start),
                start + end,
                run.flags,
                &run.style,
            );
        }

        let mut read = 0;
        while self.pending.len() - read >= self.cols {
            let last = read + self.cols - 1;
            if self.cols > 1 && self.pending.flags_at(last) & CellAttrs::WIDE_CHAR.bits() != 0 {
                self.emit(read, last, true, true);
                read = last;
            } else if self.pending.len() - read > self.cols {
                self.emit(read, read + self.cols, false, true);
                read += self.cols;
            } else {
                break;
            }
        }
        if row.wrapped {
            self.pending.consume(read);
        } else {
            self.emit(read, self.pending.len(), false, false);
            self.pending.clear();
        }
        true
    }

    // Emit pending columns `start..end` as one output row, followed by a
    // leading wide spacer when a wide glyph moves to the next row.
    fn emit(&mut self, start: usize, end: usize, spacer: bool, wrapped: bool) {
        self.text.clear();
        self.text
            .push_str(&self.pending.text[self.pending.byte(start)..self.pending.byte(end)]);
        self.runs.clear();
        let first = self.pending.spans.partition_point(|s| s.end <= start);
        for span in self.pending.spans[first..]
            .iter()
            .take_while(|s| s.start < end)
        {
            self.runs.push(Run {
                start: (span.start.max(start) - start) as u16,
                end: (span.end.min(end) - start) as u16,
                flags: span.flags,
                style: span.style.clone(),
            });
        }
        if spacer {
            let x = (end - start) as u16;
            self.text.push(' ');
            self.runs.push(Run {
                start: x,
                end: x + 1,
                flags: CellAttrs::LEADING_WIDE_CHAR_SPACER.bits(),
                style: None,
            });
        }
        // Blanks are one byte each, so trailing columns map to bytes.
        let cols = end - start + usize::from(spacer);
        let blanks = self.text.len() - self.text.trim_end_matches(' ').len();
        let used = (cols - blanks).max(self.runs.last().map_or(0, |r| usize::from(r.end)));
        self.text.truncate(self.text.len() + used - cols);
        let data = self.share().unwrap_or_else(|| {
            Content::Full(Record {
                text: self.text.as_str().into(),
                runs: std::mem::take(&mut self.runs),
            })
        });
        if matches!(data, Content::Full(_)) {
            self.recent.truncate(RECENT - 1);
            self.recent.insert(0, Recent::Row(self.next_row()));
        }
        self.push(Saved {
            data,
            used: used as u16,
            wrapped,
        });
    }

    // Refer to a recent record with the same runs that differs from the
    // pending row in at most as many columns as one patch can hold.
    fn share(&mut self) -> Option<Content> {
        for i in 0..self.recent.len() {
            let record = match &self.recent[i] {
                Recent::Shared(base) => Some(base.as_ref()),
                Recent::Row(y) => y
                    .checked_sub(self.evicted)
                    .and_then(|y| self.output.get(y))
                    .and_then(|row| match &row.data {
                        Content::Full(record) => Some(record),
                        Content::Patch { .. } => None,
                    }),
            };
            let Some(record) = record else {
                continue;
            };
            let Some(edits) = diff(record, &self.text, &self.runs) else {
                continue;
            };
            let base = match self.recent.remove(i) {
                Recent::Shared(base) => base,
                Recent::Row(y) => {
                    let row = &mut self.output[y - self.evicted];
                    let Content::Full(record) = std::mem::take(&mut row.data) else {
                        unreachable!("checked above")
                    };
                    let base = Rc::new(record);
                    row.data = Content::Patch {
                        base: base.clone(),
                        edits: NO_EDITS,
                    };
                    base
                }
            };
            self.recent.insert(0, Recent::Shared(base.clone()));
            return Some(Content::Patch { base, edits });
        }
        None
    }

    fn append(&mut self, index: usize, row: Saved, width: usize) {
        let marked = self.marks.last().is_some_and(|p| p.0 == index);
        let used = usize::from(row.used);
        if !marked && self.current.is_empty() {
            if self.pending.is_empty() && !row.wrapped && used <= self.cols {
                self.push(row);
                return;
            }
            if self.append_compact(&row, width) {
                return;
            }
        }
        self.pending.drain_cells(&mut self.current);

        // Preserve addressed whitespace through cursor and image positions.
        // An insertion point at the right edge can remain pending wrap.
        let mut len = if row.wrapped { width } else { used };
        for &(_, col, target) in self.marks.iter().rev().take_while(|p| p.0 == index) {
            len = len.max(col + usize::from(matches!(target, Target::Image(_))));
        }
        let decoded = row.decode(len);
        for (x, mut cell) in decoded.cells.into_iter().enumerate() {
            if self.cols > 1 && cell.flags & CellAttrs::LEADING_WIDE_CHAR_SPACER.bits() != 0 {
                self.position(index, x);
                continue;
            }
            if self.current.len() == self.cols {
                self.flush(true);
            }
            if self.cols == 1 {
                super::narrow(&mut cell);
            } else if self.current.len() + 1 == self.cols
                && cell.flags & CellAttrs::WIDE_CHAR.bits() != 0
            {
                self.current.push(Cell {
                    flags: CellAttrs::LEADING_WIDE_CHAR_SPACER.bits(),
                    ..Cell::default()
                });
                self.flush(true);
            }
            if marked {
                self.position(index, x);
            }
            self.current.push(cell);
        }
        if marked {
            self.position(index, len);
        }
        if !row.wrapped {
            self.flush(false);
        }
    }
}

impl Grid {
    pub(super) fn reflow(
        &mut self,
        request: &ResizeRequest<'_>,
        prompt: Option<PromptAnchor>,
        distance: usize,
        removed: usize,
    ) -> ResizeOutcome {
        let cols = usize::from(request.cols.max(1));
        let cursor = self.history.len() + self.y;
        let mut marks = vec![(
            cursor,
            if prompt.is_some() {
                0
            } else {
                self.x + usize::from(self.pending_wrap)
            },
            Target::Cursor,
        )];
        if let Some(mark) = prompt
            && let Some(y) = mark.absolute_line.checked_sub(removed)
        {
            marks.push((y, mark.column.min(self.cols), Target::Prompt));
        }
        if let Some(points) = request.track {
            for (i, p) in points.iter().enumerate() {
                if !p.alt_screen
                    && let Some(y) = p.absolute_line.checked_sub(removed)
                {
                    marks.push((
                        y,
                        usize::from(p.column).min(self.cols - 1),
                        Target::Image(i),
                    ));
                }
            }
        }
        marks.sort_unstable_by_key(|&(y, x, _)| std::cmp::Reverse((y, x)));
        let mut flow = Reflow {
            cols,
            capacity: self.limit.saturating_add(self.rows),
            output: VecDeque::with_capacity(self.history.len() + self.rows),
            current: Vec::new(),
            pending: Pending::default(),
            recent: Vec::with_capacity(RECENT),
            text: String::new(),
            runs: Vec::new(),
            evicted: 0,
            marks,
            cursor: (0, 0),
            prompt: None,
            images: request.track.map(|p| vec![None; p.len()]),
        };
        let viewport_top = self.history.len() - self.offset;
        let mut top = 0;
        let old_width = self.cols;
        let visible = self.live.drain(..).map(|row| {
            let mut saved = Saved::default();
            saved.write(&row.cells, row.wrapped);
            saved
        });
        for (index, row) in self.history.drain(..).chain(visible).enumerate() {
            if index == viewport_top {
                top = flow.next_row();
            }
            flow.append(index, row, old_width);
        }
        if !flow.pending.is_empty() {
            let end = flow.pending.len();
            flow.emit(0, end, false, false);
        }
        if !flow.current.is_empty() {
            flow.flush(false);
        }
        let total = flow.next_row();
        let base = total.saturating_sub(self.rows);
        if self.offset != 0 {
            self.offset = base.saturating_sub(top.max(flow.evicted));
        }
        let mut new_history = flow.output;
        let start = new_history.len().saturating_sub(self.rows);
        self.live
            .extend(new_history.drain(start..).map(|r| r.decode(cols)));
        self.live.resize_with(self.rows, || Line::new(cols));
        self.history = new_history;
        if let Some(mark) = &mut flow.prompt {
            self.y = (mark.absolute_line + distance)
                .saturating_sub(base)
                .min(self.rows - 1);
            self.x = self.x.min(cols - 1);
            self.pending_wrap = false;
            mark.absolute_line += removed;
        } else {
            self.y = flow.cursor.0.saturating_sub(base).min(self.rows - 1);
            self.x = flow.cursor.1.min(cols - 1);
            self.pending_wrap = flow.cursor.1 == cols;
        }
        if let Some(images) = &mut flow.images {
            for point in images {
                *point = point.and_then(|(y, x)| Some((y.checked_sub(flow.evicted)?, x)));
            }
        }
        ResizeOutcome {
            evicted: flow.evicted,
            prompt: flow.prompt,
            relocated: flow.images,
        }
    }
}

// The edits that turn `record` into the row `text` with `runs`, if any.
// The edits that turn `record` into the row `text` with `runs`, if any.
// Equal bytes are skipped in chunks, and scalars are decoded only where
// the bytes differ.
fn diff(record: &Record, text: &str, runs: &[Run]) -> Option<Edits> {
    if record.runs.len() != runs.len()
        || record.runs.iter().zip(runs).any(|(a, b)| {
            a.start != b.start
                || a.end != b.end
                || a.flags != b.flags
                || a.style.as_ref().map(Rc::as_ptr) != b.style.as_ref().map(Rc::as_ptr)
        })
    {
        return None;
    }
    let (mut old, mut new) = (record.text.as_str(), text);
    // Each edit changes the length by at most 3 bytes.
    if old.len().abs_diff(new.len()) > 3 * NO_EDITS.columns.len() {
        return None;
    }
    let mut edits = NO_EDITS;
    let mut n = 0;
    let mut x = 0;
    loop {
        // Equal bytes end on the same scalar boundary in both texts.
        let mut same = common_prefix(old.as_bytes(), new.as_bytes());
        while !new.is_char_boundary(same) {
            same -= 1;
        }
        let equal = &new.as_bytes()[..same];
        x += if equal.is_ascii() {
            same
        } else {
            equal.iter().filter(|&&b| !is_continuation(b)).count()
        };
        (old, new) = (old.get(same..)?, &new[same..]);
        let mut chars = (old.chars(), new.chars());
        match (chars.0.next(), chars.1.next()) {
            (None, None) => return Some(edits),
            (Some(a), Some(c)) => {
                *edits.columns.get_mut(n)? = x as u16;
                edits.chars[n] = c;
                n += 1;
                x += 1;
                (old, new) = (&old[a.len_utf8()..], &new[c.len_utf8()..]);
            }
            _ => return None,
        }
    }
}

// The length of the longest common prefix, found a word at a time.
fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let words = a.chunks_exact(8).zip(b.chunks_exact(8));
    for (i, (x, y)) in words.enumerate() {
        let word = |w: &[u8]| <[u8; 8]>::try_from(w).map_or(0, u64::from_le_bytes);
        let bits = word(x) ^ word(y);
        if bits != 0 {
            return i * 8 + (bits.trailing_zeros() / 8) as usize;
        }
    }
    let i = a.len().min(b.len()) / 8 * 8;
    i + a[i..]
        .iter()
        .zip(&b[i..])
        .take_while(|(x, y)| x == y)
        .count()
}

fn is_continuation(byte: u8) -> bool {
    byte & 0xC0 == 0x80
}
