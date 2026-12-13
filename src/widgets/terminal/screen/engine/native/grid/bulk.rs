//! Printable CRLF records that scroll out during one read never need a
//! live row. Only the visible suffix has to expand into editable cells.
use super::super::{ModeFlags, State};
use super::{Content, Grid, NO_EDITS, Run, Saved};

impl State {
    pub(in super::super) fn ingest_lines(&mut self, bytes: &[u8]) -> usize {
        if self.insert
            || self.top != 0
            || self.bottom != self.screen.grid.rows
            || self.flags.contains(ModeFlags::ALT_SCREEN)
            || !self.flags.contains(ModeFlags::LINE_WRAP)
            || self.screen.charsets[self.screen.charset]
            || self.screen.pen.flags != 0
            || self.screen.pen.style.is_some()
        {
            return 0;
        }

        let Ok(input) = str::from_utf8(bytes) else {
            return 0;
        };
        let mut consumed = 0;
        let mut blank_bottom = false;
        let mut batch = Vec::new();
        let cols = self.screen.grid.cols;
        for record in input.split_inclusive('\n') {
            let Some(mut line) = record.strip_suffix("\r\n") else {
                break;
            };
            if !line.bytes().all(|b| (32..127).contains(&b)) {
                break;
            }
            consumed += record.len();
            // The first line can start anywhere, even on a wide spacer.
            // Use normal editing until a scroll leaves a known blank row.
            if !blank_bottom {
                self.print_ascii(line.as_bytes());
                self.relative(0, -(self.screen.grid.x as isize));
                blank_bottom = self.screen.grid.y + 1 == self.bottom;
                self.index(true);
                continue;
            }

            if let Some(&last) = line.as_bytes().last() {
                self.last = Some(char::from(last));
            }
            loop {
                let (part, rest) = line.split_at(line.len().min(cols));
                batch.push((part, !rest.is_empty()));
                if batch.len() == 512 {
                    self.append_lines(&batch);
                    batch.clear();
                }
                if rest.is_empty() {
                    break;
                }
                line = rest;
            }
        }
        if !batch.is_empty() {
            self.append_lines(&batch);
        }
        consumed
    }

    fn append_lines(&mut self, batch: &[(&str, bool)]) {
        // The bottom line is blank both before and after the batch. The
        // priming scroll has already marked the entire screen damaged.
        let visible = batch.len().min(self.bottom - 1);
        let (history, live) = batch.split_at(batch.len() - visible);
        self.scroll(0, self.bottom, visible, true);
        let grid = &mut self.screen.grid;
        self.step.evicted += grid.archive(history);
        for (y, &(text, wrapped)) in (self.bottom - 1 - visible..).zip(live) {
            let row = &mut grid.live[y];
            let cached = row.ascii.get_or_insert_default();
            cached.text.clear();
            cached.text.push_str(text);
            for (cell, b) in row.cells.iter_mut().zip(text.bytes()) {
                cell.c = char::from(b);
            }
            row.wrapped = wrapped;
        }
    }
}

impl Grid {
    fn archive(&mut self, rows: &[(&str, bool)]) -> usize {
        if rows.is_empty() || self.limit == 0 {
            return rows.len();
        }
        let evicted = (self.history.len() + rows.len()).saturating_sub(self.limit);
        for &(text, wrapped) in rows {
            self.save_ascii(text, &[], wrapped);
        }
        if self.offset > 0 {
            self.offset = (self.offset + rows.len()).min(self.history.len());
        }
        evicted
    }

    pub(super) fn save_ascii(&mut self, text: &str, runs: &[Run], wrapped: bool) {
        self.predictor = None;
        // Styled spaces must survive archiving.
        let styled = runs.last().map_or(0, |run| usize::from(run.end));
        let text = &text[..text.trim_end_matches(' ').len().max(styled)];
        let patch = self
            .history
            .back_mut()
            .and_then(|prev| prev.patch_ascii(text, runs, wrapped));
        let mut slot = self.history_slot();
        if let Some(patch) = patch {
            self.history.push_back(patch);
            return;
        }
        slot.used = text.len() as u16;
        slot.wrapped = wrapped;
        if !matches!(slot.data, Content::Full(_)) {
            slot.data = Content::default();
        }
        if let Content::Full(record) = &mut slot.data {
            record.runs.clear();
            record.runs.extend_from_slice(runs);
            record.text.clear();
            record.text.push_str(text);
        }
        self.history.push_back(slot);
    }
}

impl Saved {
    fn patch_ascii(&mut self, text: &str, runs: &[Run], wrapped: bool) -> Option<Self> {
        let base = match &self.data {
            Content::Full(record) => record,
            Content::Patch { base, .. } => base.as_ref(),
        };
        // One scalar per used column, so equal byte and column counts
        // also establish that the previous base is ASCII.
        if text.is_empty()
            || text.len() != usize::from(self.used)
            || base.text.len() != text.len()
            || !base.has_runs(runs)
        {
            return None;
        }
        let mut edits = NO_EDITS;
        let mut n = 0;
        for (i, (a, b)) in base.text.bytes().zip(text.bytes()).enumerate() {
            if a != b {
                if a == super::CONTINUATION as u8 {
                    return None;
                }
                *edits.columns.get_mut(n)? = i as u16;
                edits.chars[n] = char::from(b);
                n += 1;
            }
        }
        Some(self.patched(edits, wrapped))
    }
}
