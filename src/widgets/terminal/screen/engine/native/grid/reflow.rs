//! Stream the affected logical lines through one output row. Cold rows
//! that still fit and do not belong to a wrapped line move as-is. The
//! queue stays bounded even when a wide history shrinks to one column.
use super::{
    Cell, CellAttrs, Content, Grid, Line, PromptAnchor, Record, ResizeOutcome, ResizeRequest,
    Saved, VecDeque,
};

#[derive(Clone, Copy)]
enum Target {
    Cursor,
    Prompt,
    Image(usize),
}

struct Reflow {
    cols: usize,
    capacity: usize,
    output: VecDeque<Saved>,
    current: Vec<Cell>,
    plain: Vec<u8>,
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

    // A hard line of unstyled ASCII can be split and joined directly
    // in the archive. Keep a partial row when the next input continues
    // it, and switch to cells if a run, wide glyph or anchor appears.
    fn append_plain(&mut self, row: &Saved, width: usize) -> bool {
        let (record, edits) = match &row.data {
            Content::Full(record) => (record, None),
            Content::Patch { base, edits } => (base.as_ref(), Some(edits)),
        };
        let used = usize::from(row.used);
        if !record.runs.is_empty()
            || record.text.len() != used
            || edits.is_some_and(|e| e.chars.iter().any(|c| !c.is_ascii()))
        {
            return false;
        }
        let start = self.plain.len();
        self.plain.extend_from_slice(record.text.as_bytes());
        if let Some(edits) = edits {
            for (&x, &c) in edits.columns.iter().zip(&edits.chars) {
                if x == u16::MAX {
                    break;
                }
                self.plain[start + usize::from(x)] = c as u8;
            }
        }
        if row.wrapped {
            self.plain.resize(start + width, b' ');
        }
        let mut read = 0;
        while self.plain.len() - read > self.cols {
            self.emit_plain(read, read + self.cols, true);
            read += self.cols;
        }
        if row.wrapped {
            self.plain.drain(..read);
        } else {
            self.emit_plain(read, self.plain.len(), false);
            self.plain.clear();
        }
        true
    }

    fn emit_plain(&mut self, start: usize, end: usize, wrapped: bool) {
        let bytes = &self.plain[start..end];
        let used = bytes.iter().rposition(|b| *b != b' ').map_or(0, |i| i + 1);
        let text = String::from_utf8_lossy(&bytes[..used]).into_owned();
        self.push(Saved {
            data: Content::Full(Record {
                text,
                runs: Vec::new(),
            }),
            used: used as u16,
            wrapped,
        });
    }

    fn append(&mut self, index: usize, row: Saved, width: usize) {
        let marked = self.marks.last().is_some_and(|p| p.0 == index);
        let used = usize::from(row.used);
        if !marked && self.current.is_empty() {
            if self.plain.is_empty() && !row.wrapped && used <= self.cols {
                self.push(row);
                return;
            }
            if self.append_plain(&row, width) {
                return;
            }
        }
        self.current.extend(self.plain.drain(..).map(|b| Cell {
            c: char::from(b),
            ..Cell::default()
        }));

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
            plain: Vec::new(),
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
        if !flow.plain.is_empty() {
            flow.emit_plain(0, flow.plain.len(), false);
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
