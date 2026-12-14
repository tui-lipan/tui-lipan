//! Printable CRLF records that scroll out during one read never need a
//! live row. Only the visible suffix has to expand into editable cells.
use super::super::{ModeFlags, State, independent};
use super::{CONTINUATION, Content, Grid, NO_EDITS, Record, Run, Saved, decode_text, reflow};
use std::ops::Range;

use unicode_width::UnicodeWidthChar;

// Encoded rows are byte ranges of one scratch buffer shared by the batch.
// Archiving copies them into the evicted slot's storage, as scrolling
// does. Rows stay in history order in memory after rollover and a batch
// allocates nothing per row.
enum Row<'a> {
    Ascii(&'a str, bool),
    Encoded(Range<usize>, u16),
}

// The input is already valid UTF-8. Besides printable ASCII and
// continuation bytes, accept only complete blocks of narrow letters:
// U+00C0–02FF and U+0380–047F. In particular C2 includes C1 and
// soft hyphen, CC/CD and D2 include combining marks. Use a reduction
// so the compiler can check multiple bytes at a time.
fn narrow_letters(text: &str) -> bool {
    text.as_bytes().first().is_some_and(|&b| b < 0xe0)
        && text.bytes().fold(true, |valid, b| {
            valid & matches!(b, b' '..=b'~' | 0x80..=0xbf | 0xc3..=0xcb | 0xce..=0xd1)
        })
}

// Encode hard lines directly in the history format. Width-changing
// marks, controls, and wraps needing padding stay on the editing path.
fn encode(line: &str, cols: usize, out: &mut String, clustered: bool) -> Option<Row<'static>> {
    if line.len() > cols * 4 {
        return None;
    }
    let trimmed = line.trim_end_matches(' ');
    let start = out.len();
    // A row of single-column letters needs no continuation markers.
    // Copy its UTF-8 once instead of looking up and re-encoding each
    // scalar. Exclude controls, soft hyphen and combining marks.
    if narrow_letters(trimmed) {
        let used = trimmed.chars().count();
        if used + (line.len() - trimmed.len()) > cols {
            return None;
        }
        out.push_str(trimmed);
        return Some(Row::Encoded(start..out.len(), used as u16));
    }
    let mut used = 0;
    for c in trimmed.chars() {
        if clustered && !independent(c) {
            out.truncate(start);
            return None;
        }
        let width = c.width().unwrap_or(0).min(2);
        if width == 0 {
            out.truncate(start);
            return None;
        }
        used += width;
        out.push(c);
        if width == 2 {
            out.push(CONTINUATION);
        }
    }
    // Trimmed blanks still count towards soft wrap.
    if used + (line.len() - trimmed.len()) > cols {
        out.truncate(start);
        return None;
    }
    Some(Row::Encoded(start..out.len(), used as u16))
}

// No side effects besides painting. The ordinary parser has already
// interpreted every SGR, including extended colors and unknown parameters.
fn styled_columns(mut bytes: &[u8]) -> Option<usize> {
    let mut cols = 0;
    while let Some((&b, rest)) = bytes.split_first() {
        match b {
            b' '..=b'~' => {
                cols += 1;
                bytes = rest;
            }
            0x1b => {
                let params = rest.strip_prefix(b"[")?;
                let end = params
                    .iter()
                    .position(|b| !matches!(b, b'0'..=b'9' | b';' | b':'))?;
                bytes = params[end..].strip_prefix(b"m")?;
            }
            _ => return None,
        }
    }
    Some(cols)
}

impl State {
    // At CRLF on a freshly scrolled line. Repeated, self-contained styled
    // records end with the same cursor, REP operand and pen as the first.
    pub(in super::super) fn repeat_styled<'a>(
        &mut self,
        record: &[u8],
        rest: &'a [u8],
    ) -> &'a [u8] {
        let grid = &self.screen.grid;
        if self.insert
            || self.top != 0
            || self.bottom != grid.rows
            || self.flags.contains(ModeFlags::ALT_SCREEN)
            || self.screen.charsets[self.screen.charset]
            || self.screen.pen != super::Cell::default()
            || grid
                .live
                .back()
                .and_then(|line| line.cached.as_ref())
                .is_none_or(|c| c.runs.is_empty())
            || styled_columns(&record[..record.len() - 2]).is_none_or(|cols| cols > grid.cols)
        {
            return rest;
        }
        let count = rest
            .chunks_exact(record.len())
            .take_while(|&r| r == record)
            .count();
        let visible = count.min(grid.rows - 1);
        self.scroll(0, self.bottom, visible, true);
        let grid = &mut self.screen.grid;
        let mut rows = grid.live.iter_mut().skip(grid.rows - visible - 1);
        let source = rows.next().expect("scroll kept the last painted line");
        let cached = source.cached.as_ref().expect("checked before scrolling");
        for row in rows {
            row.cells.clone_from_slice(&source.cells);
            let dst = row.cached.get_or_insert_default();
            dst.used = cached.used;
            dst.text.clone_from(&cached.text);
            dst.runs.clone_from(&cached.runs);
        }
        // Once the viewport is full, each additional scroll archives
        // the same line and leaves every visible cell unchanged.
        let archived = count - visible;
        if archived > 0 {
            self.step.evicted += (grid.history.len() + archived).saturating_sub(grid.limit);
            if grid.limit != 0 {
                let text = cached.text.clone();
                let runs = cached.runs.clone();
                grid.save_ascii(&text, &runs, false);
                for _ in 1..archived {
                    let prev = grid.history.back_mut().expect("just saved a row");
                    let edits = match &prev.data {
                        Content::Patch { edits, .. } => *edits,
                        _ => NO_EDITS,
                    };
                    let copy = prev.patched(edits, false);
                    grid.history_slot();
                    grid.push_history(copy);
                }
                if grid.offset > 0 {
                    grid.offset = (grid.offset + archived).min(grid.history.len());
                }
            }
        }
        &rest[record.len() * count..]
    }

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
        let mut scratch = String::new();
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
            // Check every byte of a printable row in a reduction so LLVM
            // can validate several columns at once.
            if ascii
                && !line
                    .bytes()
                    .fold(true, |valid, b| valid & (32..127).contains(&b))
            {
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
                        self.append_lines(&batch, &scratch);
                        batch.clear();
                        scratch.clear();
                    }
                    line = rest;
                }
            } else {
                let Some(row) = encode(line, cols, &mut scratch, self.grapheme_clustering) else {
                    break;
                };
                batch.push(row);
            }
            if batch.len() == batch_size {
                self.append_lines(&batch, &scratch);
                batch.clear();
                scratch.clear();
            }
            self.last = last.or(self.last);
            consumed = end + 1;
        }
        if !batch.is_empty() {
            self.append_lines(&batch, &scratch);
        }
        consumed
    }

    fn append_lines(&mut self, batch: &[Row<'_>], scratch: &str) {
        // The bottom line is blank both before and after the batch. The
        // priming scroll has already marked the entire screen damaged.
        let visible = batch.len().min(self.bottom - 1);
        let (history, live) = batch.split_at(batch.len() - visible);
        self.scroll(0, self.bottom, visible, true);
        let grid = &mut self.screen.grid;
        self.step.evicted += grid.archive(history, scratch);
        for (y, saved) in (self.bottom - 1 - visible..).zip(live) {
            let row = &mut grid.live[y];
            let (text, wrapped) = match saved {
                Row::Ascii(text, wrapped) => (*text, *wrapped),
                Row::Encoded(range, _) => {
                    row.cached = None;
                    decode_text(&scratch[range.clone()], &mut row.cells);
                    continue;
                }
            };
            let cached = row.cached.get_or_insert_default();
            cached.used = text.len();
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
    // At the end of a cached unstyled row, every preceding cell is a
    // single-column letter or ASCII. The next such run cannot join one
    // of them even in mode 2027. Leave overstrikes and wraps to editing.
    pub(in super::super) fn append_letters(&mut self, text: &str) -> Option<usize> {
        let line = &mut self.live[self.y];
        let cached = line.cached.as_mut()?;
        if self.pending_wrap
            || self.x != cached.used
            || !cached.runs.is_empty()
            || text.is_empty()
            || text.len() > (self.cols - self.x) * 2
            || !narrow_letters(text)
        {
            return None;
        }
        let end = self.x + text.chars().count();
        let cells = line.cells.get_mut(self.x..end)?;
        for (cell, c) in cells.iter_mut().zip(text.chars()) {
            cell.c = c;
        }
        cached.text.push_str(text);
        cached.used = end;
        Some(end)
    }

    fn archive(&mut self, rows: &[Row<'_>], scratch: &str) -> usize {
        if rows.is_empty() || self.limit == 0 {
            return rows.len();
        }
        let evicted = (self.history.len() + rows.len()).saturating_sub(self.limit);
        for saved in rows {
            match saved {
                Row::Ascii(text, wrapped) => self.save_ascii(text, &[], *wrapped),
                Row::Encoded(range, used) => {
                    self.save_encoded(&scratch[range.clone()], *used, false)
                }
            }
        }
        if self.offset > 0 {
            self.offset = (self.offset + rows.len()).min(self.history.len());
        }
        evicted
    }

    pub(super) fn save_encoded(&mut self, text: &str, used: u16, wrapped: bool) {
        self.predictor = None;
        let patch = self.history.back_mut().and_then(|prev| {
            if prev.used != used {
                return None;
            }
            let edits = reflow::diff(prev.base()?, text, &[])?;
            Some(prev.patched(edits, wrapped))
        });
        let mut slot = self.history_slot();
        if let Some(patch) = patch {
            self.push_history(patch);
            return;
        }
        slot.fill(text, &[], used, wrapped);
        self.push_history(slot);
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
            self.push_history(patch);
            return;
        }
        slot.fill(text, runs, text.len() as u16, wrapped);
        self.push_history(slot);
    }
}

impl Saved {
    // Overwrite a recycled slot in place. Its buffers keep their position
    // in memory, which follows history order once the limit is reached.
    fn fill(&mut self, text: &str, runs: &[Run], used: u16, wrapped: bool) {
        self.used = used;
        self.wrapped = wrapped;
        if !matches!(self.data, Content::Full(_)) {
            self.data = Content::default();
        }
        if let Content::Full(record) = &mut self.data {
            record.runs.clear();
            record.runs.extend_from_slice(runs);
            record.text.clear();
            // Rows of varying byte length must not double a recycled buffer.
            record.text.reserve_exact(text.len());
            record.text.push_str(text);
        }
    }

    pub(super) fn base(&self) -> Option<&Record> {
        match &self.data {
            Content::Full(record) => Some(record),
            Content::Patch { base, .. } => Some(base),
            Content::Packed(_) => None,
        }
    }

    fn patch_ascii(&mut self, text: &str, runs: &[Run], wrapped: bool) -> Option<Self> {
        let base = self.base()?;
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
        let (old, new) = (base.text.as_bytes(), text.as_bytes());
        // Long unchanged spans can be compared a word at a time. Here
        // a byte offset also gives the edit column, even in a styled row.
        let mut i = 0;
        let mut n = 0;
        while i < new.len() {
            i += reflow::common_prefix(&old[i..], &new[i..]);
            if i == new.len() {
                break;
            }
            *edits.columns.get_mut(n)? = i as u16;
            edits.chars[n] = char::from(new[i]);
            n += 1;
            i += 1;
        }
        Some(self.patched(edits, wrapped))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Content, Grid};
    use super::encode;
    use crate::{TerminalEngineKind, TerminalScreen};

    #[test]
    fn narrow_letters_are_independent_single_columns() {
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthChar;

        for c in char::MIN..='\u{7ff}' {
            let text = format!("a{c}{c}b");
            if super::narrow_letters(&text) {
                assert_eq!(c.width(), Some(1), "{c:?}");
                assert_eq!(text.graphemes(true).count(), 4, "{c:?}");
            }
        }
    }

    #[test]
    fn clustered_history_preserves_boundaries_and_rep_after_bulk_input() {
        // Mix simple rows with rules that need the preceding glyph, including
        // a Hangul trailing jamo, a voicing mark and a regional indicator.
        let mut input = "\x1b[?2027h".to_owned();
        for tail in ["가\u{11a8}", "か\u{3099}", "А\u{483}", "🇺🇸", "👩🏿‍🦯", "終"]
        {
            for _ in 0..40 {
                input.push_str("Привет! Ω\r\nカタカナ。\r\n한글─│╯\r\n😀🦀\r\n");
            }
            input.push_str(tail);
            input.push_str("\r\n\x1b[2b\r\n");
        }
        let run = |read| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 12, 1000);
            for chunk in input.as_bytes().chunks(read) {
                s.process_bytes(chunk);
            }
            let replay = s.export_replay_bytes();
            s.resize(4, 5);
            (replay, s.export_replay_bytes(), s.capture_frame())
        };
        let expected = run(1);
        for size in [1031, usize::MAX] {
            assert_eq!(run(size), expected, "read {size}");
        }
    }

    #[test]
    fn narrow_runs_keep_column_offsets_across_edits_and_reflow() {
        let run = |read: usize, erase: bool| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 18, 18);
            s.process_bytes(b"\x1b[?2027h\r\n\r\n\r\n");
            for suffix in [
                "  ",
                "  ",
                "\x1b[2b",
                "\x1b[16Gx",
                "\x1b[4GX",
                "\x1b[32m x \x1b[m",
                "\u{483}",
                "1234567",
                "123456  X",
                "1234567X",
                "а",
                "б",
            ] {
                // Erasing a fresh blank row takes it through ordinary cell editing.
                if erase {
                    s.process_bytes(b"\x1b[K");
                }
                let line = format!("éź привет Ω{suffix}\r\n");
                for part in line.as_bytes().chunks(read) {
                    s.process_bytes(part);
                }
            }
            let replay = s.export_replay_bytes();
            s.resize(4, 9);
            (replay, s.export_replay_bytes(), s.capture_frame())
        };
        let expected = run(1, true);
        for size in [1, 16, 17, 18, 19, 20, 64] {
            assert_eq!(run(size, false), expected, "read {size}");
        }
    }

    #[test]
    fn ascii_history_tracks_changes_across_word_and_row_boundaries() {
        let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 2, 35, 40);
        let mut rows = vec!["a".repeat(35); 32];
        for (row, changes) in rows.iter_mut().zip((0..=7).cycle()) {
            for i in [0, 7, 8, 15, 16, 34, 24].into_iter().take(changes) {
                row.replace_range(i..=i, "z");
            }
        }
        screen.process_bytes(rows.join("\r\n").as_bytes());
        assert_eq!(screen.text_lines(0, rows.len()), rows);
    }

    #[test]
    fn rolled_over_batches_reuse_evicted_storage_without_growth() {
        // Each row after the limit lands in a slot one scalar too small.
        // Amortized growth would double that slot on every rollover.
        let chars = [20, 30, 25, 22, 21, 31, 26, 23];
        let mut scratch = String::new();
        let rows: Vec<_> = chars
            .iter()
            .map(|&n| encode(&"ü".repeat(n), 40, &mut scratch, false).unwrap())
            .collect();
        let mut grid = Grid::new(2, 40, 4);
        assert_eq!(grid.archive(&rows, &scratch), 4);
        assert_eq!(grid.history.len(), 4);
        for (saved, &n) in grid.history.iter().zip(&chars[4..]) {
            let Content::Full(record) = &saved.data else {
                panic!("distinct widths cannot share a record");
            };
            assert_eq!(record.text, "ü".repeat(n));
            assert_eq!(record.text.capacity(), record.text.len());
        }
    }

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
