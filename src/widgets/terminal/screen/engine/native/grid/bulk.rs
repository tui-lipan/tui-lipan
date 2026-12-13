//! Printable CRLF records that scroll out during one read never need a
//! live row. Only the visible suffix has to expand into editable cells.
use super::super::{ModeFlags, State};
use super::{CONTINUATION, Content, Grid, NO_EDITS, Record, Run, Saved, decode_text, reflow};
use unicode_width::UnicodeWidthChar;

enum Row<'a> {
    Ascii(&'a str, bool),
    Encoded(String, u16),
}

// Encode hard lines directly in the history format. Width-changing
// marks, controls, and wraps needing padding stay on the editing path.
fn encode(line: &str, cols: usize) -> Option<Row<'_>> {
    if line.len() > cols * 4 {
        return None;
    }
    let trimmed = line.trim_end_matches(' ');
    // A one- or two-byte scalar never needs a wide continuation. Avoid
    // reserving and freeing padding across a whole batch of narrow rows.
    let extra = if trimmed.as_bytes().iter().any(|&byte| byte >= 0xe0) {
        trimmed.len() / 3
    } else {
        0
    };
    let mut text = String::with_capacity(trimmed.len() + extra);
    let mut used = 0;
    for c in trimmed.chars() {
        let width = c.width()?.min(2);
        if width == 0 {
            return None;
        }
        used += width;
        text.push(c);
        if width == 2 {
            text.push(CONTINUATION);
        }
    }
    // Trimmed blanks still count towards soft wrap.
    (used + (line.len() - trimmed.len()) <= cols).then_some(Row::Encoded(text, used as u16))
}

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

        let mut consumed = 0;
        let mut blank_bottom = false;
        let mut batch = Vec::new();
        let cols = self.screen.grid.cols;
        // Bound temporary storage even for very wide windows. Each
        // encoded column needs at most four UTF-8 bytes.
        let batch_size = (65536 / cols).min(512);
        for end in memchr::memchr_iter(b'\n', bytes) {
            let Some(record) = bytes[consumed..end].strip_suffix(b"\r") else {
                break;
            };
            let Ok(mut line) = str::from_utf8(record) else {
                break;
            };
            let ascii = line.is_ascii();
            if ascii && !line.bytes().all(|b| (32..127).contains(&b)) {
                break;
            }
            // The first line can start anywhere, even on a wide spacer.
            // Use normal editing until a scroll leaves a known blank row.
            if !blank_bottom {
                if ascii {
                    self.print_ascii(record);
                } else if line.chars().any(char::is_control) {
                    break;
                } else {
                    self.print_unicode(line);
                }
                self.relative(0, -(self.screen.grid.x as isize));
                blank_bottom = self.screen.grid.y + 1 == self.bottom;
                self.index(true);
                consumed = end + 1;
                continue;
            }

            let last = line.chars().next_back();
            if ascii {
                loop {
                    let (part, rest) = line.split_at(line.len().min(cols));
                    batch.push(Row::Ascii(part, !rest.is_empty()));
                    if rest.is_empty() {
                        break;
                    }
                    if batch.len() == batch_size {
                        self.append_lines(&mut batch);
                        batch.clear();
                    }
                    line = rest;
                }
            } else {
                if self.grapheme_clustering {
                    break;
                }
                let Some(row) = encode(line, cols) else {
                    break;
                };
                batch.push(row);
            }
            if batch.len() == batch_size {
                self.append_lines(&mut batch);
                batch.clear();
            }
            self.last = last.or(self.last);
            consumed = end + 1;
        }
        if !batch.is_empty() {
            self.append_lines(&mut batch);
        }
        consumed
    }

    fn append_lines(&mut self, batch: &mut [Row<'_>]) {
        // The bottom line is blank both before and after the batch. The
        // priming scroll has already marked the entire screen damaged.
        let visible = batch.len().min(self.bottom - 1);
        let (history, live) = batch.split_at_mut(batch.len() - visible);
        self.scroll(0, self.bottom, visible, true);
        let grid = &mut self.screen.grid;
        self.step.evicted += grid.archive(history);
        for (y, saved) in (self.bottom - 1 - visible..).zip(live) {
            let row = &mut grid.live[y];
            let (text, wrapped) = match saved {
                Row::Ascii(text, wrapped) => (*text, *wrapped),
                Row::Encoded(text, _) => {
                    row.ascii = None;
                    decode_text(text, &mut row.cells);
                    continue;
                }
            };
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
    fn archive(&mut self, rows: &mut [Row<'_>]) -> usize {
        if rows.is_empty() || self.limit == 0 {
            return rows.len();
        }
        let evicted = (self.history.len() + rows.len()).saturating_sub(self.limit);
        for saved in &mut *rows {
            match saved {
                Row::Ascii(text, wrapped) => self.save_ascii(text, &[], *wrapped),
                Row::Encoded(text, used) => {
                    self.save_encoded(std::mem::take(text), *used);
                }
            }
        }
        if self.offset > 0 {
            self.offset = (self.offset + rows.len()).min(self.history.len());
        }
        evicted
    }

    fn save_encoded(&mut self, mut text: String, used: u16) {
        self.predictor = None;
        let patch = self.history.back_mut().and_then(|prev| {
            if prev.used != used {
                return None;
            }
            let edits = reflow::diff(prev.base(), &text, &[])?;
            Some(prev.patched(edits, false))
        });
        self.history_slot();
        self.history.push_back(patch.unwrap_or_else(|| {
            // Encoding reserves room for wide continuations. Return the
            // unused space on retained rows of mostly narrow characters.
            text.shrink_to_fit();
            Saved {
                used,
                wrapped: false,
                data: Content::Full(Record {
                    text,
                    runs: Vec::new(),
                }),
            }
        }));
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
    pub(super) fn base(&self) -> &Record {
        match &self.data {
            Content::Full(record) => record,
            Content::Patch { base, .. } => base,
        }
    }

    fn patch_ascii(&mut self, text: &str, runs: &[Run], wrapped: bool) -> Option<Self> {
        let base = self.base();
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
                *edits.columns.get_mut(n)? = i as u16;
                edits.chars[n] = char::from(b);
                n += 1;
            }
        }
        Some(self.patched(edits, wrapped))
    }
}

#[cfg(test)]
mod tests {
    use crate::{TerminalEngineKind, TerminalScreen};

    #[test]
    fn unicode_history_matches_fragmented_edits_through_restore_and_resize() {
        // Start with an occupied grid and a control prefix. Cross the batch
        // boundary and vary both the UTF-8 length and the width layout.
        let mut input = String::from("\x1b[H\x1b7\x1b[0m");
        for i in 0..540 {
            input.push_str(["plain", "文書一 ", "文書é  ", "文書ü", "🌊日", "漢⼀", "🖋"][i % 7]);
            input.push_str("\r\n");
        }
        let run = |tail: &str, size| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 8, 39);
            s.process_bytes("start\r\n漢字".as_bytes());
            for chunk in format!("{input}{tail}").as_bytes().chunks(size) {
                s.process_bytes(chunk);
            }
            s.process_bytes(b"\x1b[2b\x1b[6n");
            let replay = s.export_replay_bytes();
            let mut restored = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 8, 39);
            restored.process_bytes(&replay);
            assert_eq!(restored.export_replay_bytes(), replay);
            restored.resize(5, 3);
            restored.resize(4, 8);
            (
                replay,
                restored.export_replay_bytes(),
                s.scrollback_lineage().evicted_lines,
                s.drain_responses(),
            )
        };
        for tail in [
            "漢字\r\n",
            "漢字     \r\n",
            "e\u{301}漢\r\n",
            "漢\t字\r\n",
            "語\x1b[1m \r\n",
        ] {
            let expected = run(tail, 1);
            for size in [1031, usize::MAX] {
                assert_eq!(run(tail, size), expected, "tail {tail:?}, read {size}");
            }
        }
    }
}
