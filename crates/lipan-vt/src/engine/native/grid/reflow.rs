//! Stream the affected logical lines through one output row. Cold rows
//! that still fit and do not belong to a wrapped line move as-is. Rows
//! without anchors are split and joined as UTF-8 text with style spans,
//! and a split row that differs from a recent output row in a few columns
//! shares its base like a scrolled row does. A byte offset advances with
//! each output row, including when a single source row wraps many times. The queue stays bounded
//! even when a wide history shrinks to one column. Logical lines whose rows
//! patch the same base records as an earlier line reuse that line's split and
//! only move their edits, so wide glyphs and style runs are not walked again.
use std::rc::Rc;

use super::{
    CONTINUATION, Cell, CellAttrs, Content, Edits, Grid, Line, NO_EDITS, PromptAnchor, Record,
    ResizeOutcome, ResizeRequest, Run, Saved, Style, VecDeque,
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

// A saved record stores one scalar per terminal column (including
// spacers). Walk the UTF-8 once in output order without an offset table.
#[derive(Default)]
struct Pending {
    text: String,
    cols: usize,
    spans: Vec<Span>,
}

// Return the byte offset after at most n scalars. Each step consumes at
// least one byte, so an ASCII prefix can be copied without decoding.
fn boundary(text: &str, n: usize) -> usize {
    if n >= text.len() || text.as_bytes()[..n].is_ascii() {
        return n.min(text.len());
    }
    let mut chars = text.chars();
    let _ = chars.nth(n - 1);
    text.len() - chars.as_str().len()
}

// Append all `cols` scalars of `text` with `edits` applied. Edit
// columns ascend, as `Saved::patch` and `diff` write them.
pub(super) fn append_edited(out: &mut String, text: &str, cols: usize, edits: Option<&Edits>) {
    let ascii = cols == text.len();
    // `from` is the byte where column `col` of `text` starts.
    let (mut from, mut col) = (0, 0);
    for (&x, &c) in edits.iter().flat_map(|e| e.columns.iter().zip(&e.chars)) {
        let x = usize::from(x);
        if x >= cols || x < col {
            break;
        }
        let at = if ascii {
            x
        } else {
            from + boundary(&text[from..], x - col)
        };
        out.push_str(&text[from..at]);
        out.push(c);
        from = at + text[at..].chars().next().map_or(0, char::len_utf8);
        col = x + 1;
    }
    out.push_str(&text[from..]);
}

impl Pending {
    fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    fn len(&self) -> usize {
        self.cols
    }

    // Pad with blanks or cut to `cols` columns.
    fn resize(&mut self, cols: usize) {
        if cols < self.cols {
            self.text.truncate(boundary(&self.text, cols));
        } else {
            self.text.extend(std::iter::repeat_n(' ', cols - self.cols));
        }
        self.cols = cols;
    }

    fn clear(&mut self) {
        self.text.clear();
        self.cols = 0;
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
    fn consume(&mut self, read: usize, bytes: usize) {
        if read == 0 {
            return;
        }
        self.text.drain(..bytes);
        self.cols -= read;
        self.spans.retain_mut(|s| {
            s.start = s.start.saturating_sub(read);
            s.end = s.end.saturating_sub(read);
            s.start < s.end
        });
    }

    // Append a packed glyph directly in column coordinates. Match
    // Record::write for wide ASCII bases, whose trailing spacer must
    // remain explicit even when byte and column counts coincide.
    fn push_glyph(&mut self, cell: &Cell) {
        let wide = cell.flags == CellAttrs::WIDE_CHAR.bits();
        let explicit = wide && cell.c.is_ascii();
        self.text.push(cell.c);
        if cell.style.is_some() || explicit {
            let flags = if explicit { cell.flags } else { 0 };
            self.push_span(self.cols, self.cols + 1, flags, &cell.style);
        }
        self.cols += 1;
        if wide {
            if explicit {
                self.text.push(' ');
                self.push_span(
                    self.cols,
                    self.cols + 1,
                    CellAttrs::WIDE_CHAR_SPACER.bits(),
                    &None,
                );
            } else {
                self.text.push(CONTINUATION);
            }
            self.cols += 1;
        }
    }

    fn drain_cells(&mut self, out: &mut Vec<Cell>) {
        let base = out.len();
        let mut spans = self.spans.drain(..).peekable();
        for x in 0..self.cols {
            while spans.next_if(|s| s.end <= x).is_some() {}
            let (flags, style) = match spans.peek() {
                Some(s) if s.start <= x => (s.flags, s.style.clone()),
                _ => (0, None),
            };
            out.push(Cell {
                c: ' ',
                flags,
                style,
            });
        }
        drop(spans);
        super::decode_text(&self.text, &mut out[base..]);
        self.clear();
    }
}

// A recent output record that later rows may refer to.
enum Recent {
    Row(usize),
    Shared(Rc<Record>),
}

const RECENT: usize = 4;

// Logical lines of up to this many rows can reuse a split.
const LINE: usize = 8;
// Distinct splits remembered during one reflow.
const SPLITS: usize = 4;

// The output rows of a logical line built from unedited base records.
// A later line patching the same bases maps its edits onto these rows.
struct Split {
    // Each source row's base, used columns and wrap flag. Holding the
    // bases keeps their addresses unique while the split is cached.
    key: Vec<(Rc<Record>, u16, bool)>,
    // Each source row's first pending column and the columns it keeps.
    rows: Vec<(usize, usize)>,
    // None when a row needs the cell path.
    out: Option<Vec<Segment>>,
}

struct Segment {
    base: Rc<Record>,
    edits: Edits,
    used: u16,
    wrapped: bool,
    // Pending columns of the source line in this row.
    start: usize,
    end: usize,
    // Where the last style run ends. Blanks before it are never trimmed.
    runs: usize,
}

// Pending columns recorded while a split is built.
#[derive(Default)]
struct Trace {
    // Columns consumed before the current pending line.
    shift: usize,
    rows: Vec<(usize, usize)>,
    cuts: Vec<(usize, usize)>,
    made: Vec<Saved>,
}

struct Reflow<'a> {
    dictionary: &'a super::glyphs::Dictionary,
    cols: usize,
    capacity: usize,
    output: VecDeque<Saved>,
    unread: usize,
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
    viewport: usize,
    top: usize,
    trace: Option<Trace>,
    splits: Vec<Split>,
    edits: Vec<(Edits, usize)>,
}

// Implicit wide pairs are encoded in the text. Explicit width flags
// (including edited spacers) still need the general reflow path.
fn implicit_widths(runs: &[Run]) -> bool {
    runs.iter()
        .all(|r| r.flags & (CellAttrs::WIDE_CHAR | CellAttrs::SPACERS).bits() == 0)
}

impl Record {
    // Split a hard line in two, keeping the original allocations for the
    // head. At a wide pair, move the whole glyph and fill the last column
    // with padding that can be removed on a subsequent join.
    fn split_tail(&mut self, used: usize, cols: usize) -> Option<Saved> {
        if used > 2 * cols || !implicit_widths(&self.runs) {
            return None;
        }
        // The tail is at most as long as the head.
        let mut cut = if self.text.len() == used {
            cols
        } else {
            let mut chars = self.text.chars();
            let _ = chars.nth_back(used - cols - 1);
            chars.as_str().len()
        };
        let pad = self.text.as_bytes()[cut] == CONTINUATION as u8;
        let kept = cols - usize::from(pad);
        if pad {
            if used - kept > cols {
                return None;
            }
            cut = self.text.floor_char_boundary(cut - 1);
        }
        let at = kept as u16;
        if !pad
            && self.text.as_bytes()[cut - 1] == b' '
            && !self.runs.iter().any(|r| r.start < at && r.end >= at)
        {
            // An unstyled blank at the cut would need trimming.
            return None;
        }
        let first = self.runs.partition_point(|r| r.end <= at);
        let mut runs = self.runs.split_off(first);
        if let Some(run) = runs.first()
            && run.start < at
        {
            let mut prefix = run.clone();
            prefix.end = at;
            self.runs.push(prefix);
        }
        for r in &mut runs {
            r.start = r.start.saturating_sub(at);
            r.end -= at;
        }
        let text = self.text.split_off(cut);
        if pad {
            self.text.push(' ');
            self.runs.reserve_exact(1);
            self.push_run(
                kept,
                cols,
                CellAttrs::LEADING_WIDE_CHAR_SPACER.bits(),
                &None,
            );
        }
        Some(Saved {
            data: Content::Full(Record { text, runs }),
            used: (used - kept) as u16,
            wrapped: false,
        })
    }

    fn join_tail(&mut self, width: usize, tail: &Self, end: usize, cols: usize) -> Option<u16> {
        let pad = self.runs.last().is_some_and(|run| {
            run.flags == CellAttrs::LEADING_WIDE_CHAR_SPACER.bits()
                && usize::from(run.start) == width - 1
                && usize::from(run.end) == width
        });
        let kept = width - usize::from(pad);
        let runs = self.runs.len() - usize::from(pad);
        if kept + end > cols
            || end == 0
            || self.text.capacity() - self.text.len() + usize::from(pad) < tail.text.len()
            || !implicit_widths(&self.runs[..runs])
            || !implicit_widths(&tail.runs)
        {
            return None;
        }
        if pad {
            self.text.pop();
            self.runs.pop();
            if self.runs.is_empty() && tail.runs.is_empty() {
                self.runs = Vec::new();
            }
        }
        self.text.push_str(&tail.text);
        for run in &tail.runs {
            self.push_run(
                kept + usize::from(run.start),
                kept + usize::from(run.end),
                run.flags,
                &run.style,
            );
        }
        Some((kept + end) as u16)
    }
}

impl Reflow<'_> {
    fn push(&mut self, row: Saved) {
        if self.output.len() - self.unread == self.capacity {
            self.evicted += 1;
            self.output.remove(self.unread);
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
        self.evicted + self.output.len() - self.unread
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
            Content::Packed(packed) => {
                if self.cols == 1 {
                    return false;
                }
                // Packed rows are hard lines. The one-column case still
                // needs narrow() to repair width-changing clusters.
                packed.visit(self.dictionary, |cell| self.pending.push_glyph(cell));
                self.emit_pending(false);
                return true;
            }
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
        if self.cols == 1 && record.text.contains(CONTINUATION) {
            return false;
        }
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
        let taken = usize::from(row.used);
        append_edited(&mut self.pending.text, &record.text, taken, edits);
        self.pending.cols += taken;
        let len = len - usize::from(spacer);
        if let Some(trace) = &mut self.trace {
            trace.rows.push((trace.shift + start, taken.min(len)));
        }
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

        self.emit_pending(row.wrapped);
        true
    }

    fn emit_pending(&mut self, wrapped: bool) {
        let mut read = 0;
        let mut bytes = 0;
        while self.pending.len() - read >= self.cols {
            let last = read + self.cols - 1;
            let end = last + 1;
            let byte_end = if end == self.pending.len() {
                self.pending.text.len()
            } else {
                bytes + boundary(&self.pending.text[bytes..], self.cols)
            };
            if self.cols > 1
                && (self.pending.text.as_bytes().get(byte_end) == Some(&(CONTINUATION as u8))
                    || self.pending.flags_at(last) & CellAttrs::WIDE_CHAR.bits() != 0)
            {
                let cut = self.pending.text.floor_char_boundary(byte_end - 1);
                self.emit(bytes, cut, read, last, true, true);
                bytes = cut;
                read = last;
            } else if end < self.pending.len() {
                self.emit(bytes, byte_end, read, end, false, true);
                bytes = byte_end;
                read = end;
            } else {
                break;
            }
        }
        if wrapped {
            self.pending.consume(read, bytes);
            if let Some(trace) = &mut self.trace {
                trace.shift += read;
            }
        } else {
            self.emit(
                bytes,
                self.pending.text.len(),
                read,
                self.pending.len(),
                false,
                false,
            );
            self.pending.clear();
        }
    }

    // Emit pending columns `start..end` as one output row, followed by a
    // leading wide spacer when a wide glyph moves to the next row.
    fn emit(
        &mut self,
        bytes: usize,
        byte_end: usize,
        start: usize,
        end: usize,
        spacer: bool,
        wrapped: bool,
    ) {
        self.text.clear();
        self.text.push_str(&self.pending.text[bytes..byte_end]);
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
        let row = Saved {
            data,
            used: used as u16,
            wrapped,
        };
        if let Some(trace) = &mut self.trace {
            trace.cuts.push((trace.shift + start, trace.shift + end));
            trace.made.push(row);
            return;
        }
        if matches!(row.data, Content::Full(_)) {
            self.recent.truncate(RECENT - 1);
            self.recent.insert(0, Recent::Row(self.next_row()));
        }
        self.push(row);
    }

    // Refer to a recent record with the same runs that differs from the
    // pending row in at most as many columns as one patch can hold.
    fn share(&mut self) -> Option<Content> {
        for i in 0..self.recent.len() {
            let record = match &self.recent[i] {
                Recent::Shared(base) => Some(base.as_ref()),
                Recent::Row(y) => y
                    .checked_sub(self.evicted)
                    .and_then(|y| self.output.get(self.unread + y))
                    .and_then(|row| match &row.data {
                        Content::Full(record) => Some(record),
                        Content::Patch { .. } | Content::Packed(_) => None,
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
                    let row = &mut self.output[self.unread + (y - self.evicted)];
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

    // A small width change often splits a hard line in two and joins it
    // again on the next resize. Keep the leading record's allocation.
    fn repartition(&mut self, rows: &mut [Saved], width: usize) -> bool {
        match rows {
            [
                Saved {
                    data: Content::Full(record),
                    used,
                    wrapped,
                },
            ] if !*wrapped && self.cols > 1 && usize::from(*used) > self.cols => {
                let Some(tail) = record.split_tail(usize::from(*used), self.cols) else {
                    return false;
                };
                *used = self.cols as u16;
                *wrapped = true;
                self.push(std::mem::take(&mut rows[0]));
                self.push(tail);
            }
            [
                Saved {
                    data: Content::Full(head),
                    used,
                    wrapped,
                },
                Saved {
                    data: Content::Full(tail),
                    used: end,
                    wrapped: false,
                },
            ] if *wrapped && usize::from(*used) == width => {
                let Some(joined) = head.join_tail(width, tail, usize::from(*end), self.cols) else {
                    return false;
                };
                *used = joined;
                *wrapped = false;
                self.push(std::mem::take(&mut rows[0]));
            }
            _ => return false,
        }
        true
    }

    // In a reused ring, unread history precedes the output. The iterator
    // supplies the rest of the input, including the live grid.
    fn append_rows(
        &mut self,
        skip: usize,
        old_width: usize,
        mut fresh: impl Iterator<Item = Saved>,
    ) {
        let mut line = Vec::with_capacity(LINE);
        let mut first = 0;
        for index in skip.. {
            let row = if self.unread > 0 {
                self.unread -= 1;
                self.output.pop_front()
            } else {
                fresh.next()
            };
            let Some(row) = row else {
                break;
            };
            if line.is_empty() {
                // A short hard line cannot reuse a split. The ordinary
                // append still handles marks and any pending continuation.
                if !row.wrapped && usize::from(row.used) <= self.cols {
                    self.append(index, row, old_width);
                    continue;
                }
                first = index;
            }
            let wrapped = row.wrapped;
            line.push(row);
            if !wrapped || line.len() == LINE {
                self.append_line(first, &mut line, old_width, !wrapped);
            }
        }
        self.append_line(first, &mut line, old_width, false);
    }

    // Append the rows of a logical line, or the first rows of a longer
    // one. A whole line without anchors may reuse a split.
    fn append_line(&mut self, first: usize, rows: &mut Vec<Saved>, width: usize, whole: bool) {
        let end = first + rows.len();
        if whole
            && self.pending.is_empty()
            && self.current.is_empty()
            && !(rows.len() == 1 && usize::from(rows[0].used) <= self.cols)
            && self.marks.last().is_none_or(|m| m.0 >= end)
            && !(first < self.viewport && self.viewport < end)
        {
            if first == self.viewport {
                self.top = self.next_row();
            }
            if self.repartition(rows, width) || self.append_split(rows, width) {
                rows.clear();
                return;
            }
        }
        for (i, row) in rows.drain(..).enumerate() {
            self.append(first + i, row, width);
        }
    }

    // Emit a line whose rows all patch the bases of a cached split as
    // that split's rows with the edits moved. Decline when an edit could
    // change a row's used columns or a row needs more than one patch holds.
    fn append_split(&mut self, rows: &[Saved], width: usize) -> bool {
        let found =
            self.splits.iter().position(|split| {
                split.key.len() == rows.len()
                && split.key.iter().zip(rows).all(|((base, used, wrapped), row)| {
                    matches!(&row.data, Content::Patch { base: b, .. } if Rc::ptr_eq(b, base))
                        && *used == row.used
                        && *wrapped == row.wrapped
                })
            });
        let i = match found {
            Some(i) => i,
            None => {
                if !rows.iter().all(|r| matches!(r.data, Content::Patch { .. })) {
                    return false;
                }
                let split = self.split(rows, width);
                self.splits.truncate(SPLITS - 1);
                self.splits.insert(0, split);
                0
            }
        };
        let split = &self.splits[i];
        let Some(out) = &split.out else {
            return false;
        };
        // An identical logical line can copy the cached segments directly.
        // Keep any edits on the segments themselves (their own bases may
        // be shared with another line).
        let unchanged = rows.iter().all(
            |row| matches!(&row.data, Content::Patch { edits, .. } if edits.columns[0] == u16::MAX),
        );
        if !unchanged && !place(out, &split.rows, rows, &mut self.edits) {
            return false;
        }
        for k in 0..out.len() {
            let Some(segment) = self.splits[i].out.as_ref().and_then(|o| o.get(k)) else {
                break;
            };
            let row = Saved {
                data: Content::Patch {
                    base: segment.base.clone(),
                    edits: if unchanged {
                        segment.edits
                    } else {
                        self.edits[k].0
                    },
                },
                used: segment.used,
                wrapped: segment.wrapped,
            };
            self.push(row);
        }
        true
    }

    // Split the unedited bases of `rows` without emitting them.
    fn split(&mut self, rows: &[Saved], width: usize) -> Split {
        let key: Vec<_> = rows
            .iter()
            .filter_map(|row| match &row.data {
                Content::Patch { base, .. } => Some((base.clone(), row.used, row.wrapped)),
                Content::Full(_) | Content::Packed(_) => None,
            })
            .collect();
        self.trace = Some(Trace::default());
        let mut whole = true;
        for (base, used, wrapped) in &key {
            let row = Saved {
                data: Content::Patch {
                    base: base.clone(),
                    edits: NO_EDITS,
                },
                used: *used,
                wrapped: *wrapped,
            };
            if !self.append_compact(&row, width) {
                whole = false;
                break;
            }
        }
        self.pending.clear();
        let trace = self.trace.take().unwrap_or_default();
        let out = whole.then(|| {
            trace
                .made
                .into_iter()
                .zip(trace.cuts)
                .map(|(row, (start, end))| {
                    let (base, edits) = match row.data {
                        Content::Packed(_) => unreachable!("reflow emits only records or patches"),
                        Content::Full(record) => (Rc::new(record), NO_EDITS),
                        Content::Patch { base, edits } => (base, edits),
                    };
                    Segment {
                        runs: base.runs.last().map_or(0, |r| usize::from(r.end)),
                        base,
                        edits,
                        used: row.used,
                        wrapped: row.wrapped,
                        start,
                        end,
                    }
                })
                .collect()
        });
        Split {
            key,
            rows: trace.rows,
            out,
        }
    }

    fn append(&mut self, index: usize, row: Saved, width: usize) {
        if index == self.viewport {
            self.top = self.next_row();
        }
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
        let decoded = row.decode(len, self.dictionary);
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

impl Saved {
    fn has_no_wrap_padding(&self) -> bool {
        matches!(self.data, Content::Packed(_))
            || self.base().is_some_and(|r| implicit_widths(&r.runs))
    }
}

impl Grid {
    // Narrowing a full history can throw away much of the result. Count
    // the suffix conservatively, then skip only whole, unmarked lines
    // whose exact contribution to the eviction counter is known.
    fn evicted_prefix(&self, cols: usize, first_mark: usize) -> (usize, usize) {
        let capacity = self.limit.saturating_add(self.rows);
        if cols < 2
            || cols >= self.cols
            || first_mark == 0
            || self
                .history
                .len()
                .saturating_mul((self.cols - 1).div_ceil(cols - 1))
                < capacity
        {
            return (0, 0);
        }

        // Every hard break completes at least one row. An independent
        // line without structural padding also needs room for every
        // used column. Ignore the live viewport and all extra padding.
        let mut retained = 0;
        for (i, row) in self.history.iter().enumerate().rev() {
            if row.wrapped {
                continue;
            }
            let used = usize::from(row.used);
            retained += if used > cols
                && (i == 0 || !self.history[i - 1].wrapped)
                && row.has_no_wrap_padding()
            {
                used.div_ceil(cols)
            } else {
                1
            };
            if retained >= capacity {
                // Each split consumes cols or cols - 1 columns depending
                // on a wide glyph at the edge. Both choices yield the
                // same count if the final row has enough spare space.
                let mut evicted = 0;
                let mut skip = 0;
                for line in self.history.iter().take(i.min(first_mark)) {
                    let n = usize::from(line.used).max(1);
                    let count = n.div_ceil(cols);
                    if line.wrapped || !line.has_no_wrap_padding() || n > count * cols - (count - 1)
                    {
                        break;
                    }
                    skip += 1;
                    evicted += count;
                }
                return (skip, evicted);
            }
        }
        (0, 0)
    }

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
        let first_mark = marks.last().map_or(cursor, |mark| mark.0);
        let history = self.history.len();
        // Keep the larger part of the ring in place. The prefix ends
        // before any mark or wrapped row, so its physical positions are
        // unchanged until the suffix starts evicting rows.
        let prefix = self.prefix.len.min(first_mark);
        let slots = history + self.rows;
        let (skip, evicted, output, unread) = if prefix > history / 2 {
            let suffix = self.history.split_off(prefix);
            let mut output = std::mem::replace(&mut self.history, suffix);
            output.reserve_exact(slots - prefix);
            (prefix, 0, output, 0)
        } else if cols > self.cols && self.history.capacity() >= slots {
            // A wider grid consumes at least the old width per soft
            // break, freeing enough slots for its own output. Read
            // the old rows from the front and append at the back.
            (0, 0, std::mem::take(&mut self.history), history)
        } else {
            let (skip, evicted) = self.evicted_prefix(cols, first_mark);
            self.history.drain(..skip);
            (skip, evicted, VecDeque::with_capacity(slots), 0)
        };
        let mut flow = Reflow {
            dictionary: &self.dictionary,
            cols,
            capacity: self.limit.saturating_add(self.rows),
            unread,
            output,
            current: Vec::new(),
            pending: Pending::default(),
            recent: Vec::with_capacity(RECENT),
            text: String::new(),
            runs: Vec::new(),
            evicted,
            marks,
            cursor: (0, 0),
            prompt: None,
            images: request.track.map(|p| vec![None; p.len()]),
            viewport: history - self.offset,
            // A viewport in the preserved prefix never goes through append.
            top: history - self.offset,
            trace: None,
            splits: Vec::new(),
            edits: Vec::new(),
        };
        let old_width = self.cols;
        // An empty tail can absorb new soft wraps. Decide how much of
        // it to keep before pushing those rows into the bounded queue,
        // where they could permanently evict the row under the cursor.
        // Preserve addressed blanks, styles and empty continuations.
        let last_mark = flow.marks.first().map_or(cursor, |mark| mark.0);
        let mut keep = self.rows;
        while cols < old_width && history + keep - 1 > last_mark {
            let last = &self.live[keep - 1];
            if last.wrapped || self.live[keep - 2].wrapped || super::used_columns(&last.cells) != 0
            {
                break;
            }
            keep -= 1;
        }
        let visible = self.live.drain(..).take(keep).map(|row| {
            let mut saved = Saved::default();
            saved.write(&row.cells, row.wrapped);
            saved
        });
        flow.append_rows(skip, old_width, self.history.drain(..).chain(visible));
        if !flow.pending.is_empty() {
            let end = flow.pending.len();
            flow.emit(0, flow.pending.text.len(), 0, end, false, false);
        }
        if !flow.current.is_empty() {
            flow.flush(false);
        }
        // A shell that redraws its prompt addresses the prompt's new
        // physical row. The temporary cursor at column zero can be one
        // or more rows above that anchor after narrowing.
        let cursor_row = flow
            .prompt
            .as_ref()
            .map_or(flow.cursor.0, |mark| mark.absolute_line + distance);
        let room = (cursor_row + self.rows).saturating_sub(flow.next_row());
        for _ in 0..room.min(self.rows - keep) {
            flow.push(Saved::default());
        }
        let total = flow.next_row();
        let base = total.saturating_sub(self.rows);
        if self.offset != 0 {
            self.offset = base.saturating_sub(flow.top.max(flow.evicted));
        }
        let mut new_history = flow.output;
        let start = new_history.len().saturating_sub(self.rows);
        self.live.extend(
            new_history
                .drain(start..)
                .map(|r| r.decode(cols, &self.dictionary)),
        );
        self.live.resize_with(self.rows, || Line::new(cols));
        // A join can leave most of the reused ring empty. Release
        // excess capacity once it holds twice the retained history.
        if cols > old_width && new_history.capacity() / 2 >= new_history.len() {
            new_history.shrink_to(new_history.len() + self.rows);
        }
        self.history = new_history;
        self.prefix.len = prefix.saturating_sub(flow.evicted).min(self.history.len());
        self.y = cursor_row.saturating_sub(base).min(self.rows - 1);
        if let Some(mark) = &mut flow.prompt {
            self.x = self.x.min(cols - 1);
            self.pending_wrap = false;
            mark.absolute_line += removed;
        } else {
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

// Move each row's edits onto the split rows that hold its columns, after
// the edits those rows already carry. Return false when an edit would
// change where a row's used columns end or a row needs too many edits.
fn place(
    out: &[Segment],
    starts: &[(usize, usize)],
    rows: &[Saved],
    edits: &mut Vec<(Edits, usize)>,
) -> bool {
    edits.clear();
    edits.extend(out.iter().map(|s| {
        let n = s
            .edits
            .columns
            .iter()
            .take_while(|&&x| x != u16::MAX)
            .count();
        (s.edits, n)
    }));
    let mut k = 0;
    for (row, &(start, kept)) in rows.iter().zip(starts) {
        let Content::Patch {
            edits: row_edits, ..
        } = &row.data
        else {
            return false;
        };
        let mut next = 0;
        for (&x, &c) in row_edits.columns.iter().zip(&row_edits.chars) {
            let x = usize::from(x);
            // Pending::append stops at the first column out of order.
            if x >= kept || x < next {
                break;
            }
            next = x + 1;
            let p = start + x;
            while out.get(k).is_some_and(|s| s.end <= p) {
                k += 1;
            }
            let Some(segment) = out.get(k) else {
                return false;
            };
            let col = p - segment.start;
            let used = usize::from(segment.used);
            if col >= used {
                // Blanks past the used columns are already blank.
                if c == ' ' {
                    continue;
                }
                return false;
            }
            if c == ' ' && col + 1 == used && col >= segment.runs {
                return false;
            }
            let (merged, n) = &mut edits[k];
            let col = col as u16;
            let at = merged.columns[..*n].partition_point(|&x| x < col);
            if at < *n && merged.columns[at] == col {
                merged.chars[at] = c;
                continue;
            }
            if *n == merged.columns.len() {
                return false;
            }
            merged.columns.copy_within(at..*n, at + 1);
            merged.chars.copy_within(at..*n, at + 1);
            merged.columns[at] = col;
            merged.chars[at] = c;
            *n += 1;
        }
    }
    true
}

// The edits that turn `record` into the row `text` with `runs`, if any.
// Equal bytes are skipped in chunks, and scalars are decoded only where
// the bytes differ.
pub(super) fn diff(record: &Record, text: &str, runs: &[Run]) -> Option<Edits> {
    if !record.has_runs(runs) {
        return None;
    }
    let (mut old, mut new) = (record.text.as_str(), text);
    // Each edit changes the length by at most 3 bytes.
    if old.len().abs_diff(new.len()) > 3 * NO_EDITS.columns.len() {
        return None;
    }
    // A common log prefix can hide entirely different payloads. Sample
    // disjoint words at the end, where even one four-byte scalar may
    // differ in several bytes. This only rules out optional sharing.
    // Always compare the full row before accepting a patch.
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let len = a.len().min(b.len());
    if len >= 32 && a[a.len() - 8..] != b[b.len() - 8..] {
        let unlikely = if a.len() == b.len() {
            let tail = len - 32;
            a[tail..]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(b[tail..].as_chunks::<4>().0)
                .filter(|(x, y)| x != y)
                .count()
                > NO_EDITS.columns.len()
        } else {
            // Different byte lengths can shift the entire suffix.
            a[..8] != b[..8] && a[len / 2..len / 2 + 8] != b[len / 2..len / 2 + 8]
        };
        if unlikely {
            return None;
        }
    }
    let mut edits = NO_EDITS;
    let mut n = 0;
    let mut x = 0;
    loop {
        // Equal bytes end on the same scalar boundary in both texts.
        let mut same = common_prefix(old.as_bytes(), new.as_bytes());
        if same == old.len() && same == new.len() {
            return Some(edits);
        }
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
                if a == CONTINUATION || c == CONTINUATION {
                    return None;
                }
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
pub(super) fn common_prefix(a: &[u8], b: &[u8]) -> usize {
    let (a_words, _) = a.as_chunks::<8>();
    let (b_words, _) = b.as_chunks::<8>();
    for (i, (&x, &y)) in a_words.iter().zip(b_words).enumerate() {
        let bits = u64::from_le_bytes(x) ^ u64::from_le_bytes(y);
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
