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
    Styled(Span),
    // Copies of a non-empty styled record identical to the row before them.
    Again(Span, u32),
}

impl Row<'_> {
    fn count(&self) -> usize {
        match self {
            Row::Again(_, n) => *n as usize,
            _ => 1,
        }
    }
}

// Printable ASCII text and its style runs, both scratch ranges. Narrow
// offsets keep a row of a large plain batch as small as the others.
#[derive(Clone, Copy)]
struct Span {
    text: (u32, u32),
    runs: (u32, u32),
}

impl Span {
    fn new(text: Range<usize>, runs: Range<usize>) -> Self {
        let narrow = |r: Range<usize>| (r.start as u32, r.end as u32);
        Self {
            text: narrow(text),
            runs: narrow(runs),
        }
    }

    fn text(self) -> Range<usize> {
        self.text.0 as usize..self.text.1 as usize
    }

    fn runs(self) -> Range<usize> {
        self.runs.0 as usize..self.runs.1 as usize
    }
}

// The previous styled record: its bytes, start pen, rows and end pen.
type Previous<'a> = (&'a [u8], u16, Span, u16);

// A style run whose pen is an id in the state's pen table.
#[derive(Clone, Copy)]
pub(super) struct IdRun {
    start: u16,
    end: u16,
    pen: u16,
}

// The style runs of a batch. Rows take theirs from the pen table one
// row at a time, so a batch never holds a style per run.
#[derive(Clone, Copy, Default)]
pub(super) struct BatchRuns<'a> {
    ids: &'a [IdRun],
    pens: Option<&'a super::super::pens::Pens>,
}

impl BatchRuns<'_> {
    fn fill(&self, range: Range<usize>, out: &mut Vec<Run>) {
        out.clear();
        let Some(pens) = self.pens else {
            return;
        };
        out.extend(self.ids[range].iter().map(|r| {
            let pen = pens.pen(r.pen);
            Run {
                start: r.start,
                end: r.end,
                flags: pen.flags,
                style: pen.style.clone(),
            }
        }));
    }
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
        // Unified Han ideographs are independent double-width scalars.
        let width = if matches!(c, '\u{4e00}'..='\u{9fff}') {
            2
        } else {
            if clustered && !independent(c) {
                out.truncate(start);
                return None;
            }
            c.width().unwrap_or(0).min(2)
        };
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

fn reuse_encoded(
    prev: &str,
    record: &[u8],
    range: &Range<usize>,
    used: u16,
    scratch: &mut String,
) -> Option<Row<'static>> {
    if record.len() != prev.len() {
        return None;
    }
    if record == prev.as_bytes() {
        return Some(Row::Encoded(range.clone(), used));
    }
    let prefix = prev.bytes().take_while(u8::is_ascii).count();
    if prefix == 0
        || record[prefix..] != prev.as_bytes()[prefix..]
        || !record[..prefix].iter().all(|b| (32..127).contains(b))
    {
        return None;
    }
    let start = scratch.len();
    scratch.push_str(str::from_utf8(&record[..prefix]).ok()?);
    scratch.extend_from_within(range.start + prefix..range.end);
    Some(Row::Encoded(start..scratch.len(), used))
}

// The number of whole copies of a nonempty record at the start of rest.
// Past the first, the input repeats if it equals itself one record
// earlier, so compare long blocks instead of one record at a time.
fn copies(record: &[u8], rest: &[u8]) -> usize {
    let n = record.len();
    if !rest.starts_with(record) {
        return 0;
    }
    1 + reflow::common_prefix(rest, &rest[n..]) / n
}

impl State {
    // Reuse a printable CRLF record only if it starts and ends with
    // the default pen. Copy the exact cells from its first occurrence, including
    // cluster widths, wrap padding and the background left by autowrap.
    pub(in super::super) fn repeat_record<'a>(
        &mut self,
        record: &[u8],
        rest: &'a [u8],
        first: usize,
    ) -> &'a [u8] {
        let grid = &self.screen.grid;
        if self.insert
            || self.top != 0
            || self.bottom != grid.rows
            || self.flags.contains(ModeFlags::ALT_SCREEN)
            || self.screen.charsets[self.screen.charset]
            || self.screen.pen != super::Cell::default()
        {
            return rest;
        }
        // Every soft wrap since the preceding CRLF added or evicted one
        // row. Keep the entire source visible while scrolling in copies.
        let height = grid.history.len() + self.step.evicted - first + 1;
        if height > grid.rows / 2 {
            return rest;
        }
        let count = copies(record, rest);
        let total = count * height;
        let visible = total.min(grid.rows - height);
        self.copy_rows(height, visible);

        // Align the bottom of the viewport when the record height does
        // not divide it. Whole cycles now leave every visible cell intact.
        let partial = (total - visible) % height;
        if partial != 0 {
            self.copy_rows(height, partial);
        }
        let archived = total - visible - partial;
        if archived > 0 {
            let grid = &mut self.screen.grid;
            self.step.evicted += (grid.history.len() + archived).saturating_sub(grid.limit);
            if grid.limit != 0 {
                grid.predictor = None;
                let mut period: Vec<_> = grid
                    .live
                    .iter()
                    .take(height)
                    .map(|row| {
                        let mut saved = Saved::default();
                        saved.write(row.view(), row.wrapped);
                        saved
                    })
                    .collect();
                // Only the last history window survives. Keep whole
                // periods so a partial first row stays aligned.
                let periods = (archived / height).min(grid.limit.div_ceil(height));
                for _ in 0..periods {
                    for row in &mut period {
                        let copy = row.patched(NO_EDITS, row.wrapped);
                        grid.history_slot();
                        grid.push_history(copy);
                    }
                }
                if grid.offset > 0 {
                    grid.offset = (grid.offset + archived).min(grid.history.len());
                }
            }
        }
        &rest[record.len() * count..]
    }

    fn copy_rows(&mut self, height: usize, n: usize) {
        self.scroll(0, self.bottom, n, true);
        let grid = &mut self.screen.grid;
        let (prefix, dest) = grid.live.make_contiguous().split_at_mut(grid.rows - n);
        let source = &prefix[prefix.len() - height..];
        for (row, src) in dest.iter_mut().zip(source.iter().cycle()) {
            row.cells.clone_from_slice(src.view());
            row.wrapped = src.wrapped;
            row.cached = None;
        }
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
        let mut previous: Option<(&str, usize)> = None;
        for end in memchr::memchr_iter(b'\n', bytes) {
            let Some(record) = bytes[consumed..end].strip_suffix(b"\r") else {
                break;
            };
            // A changing ASCII timestamp or counter before the same Unicode
            // message does not change any column widths. The preceding row
            // already validated the suffix, including any trimmed blanks.
            if let Some((prev, index)) = previous.take()
                && let Some(Row::Encoded(range, used)) = batch.get(index)
                && let Some(row) = reuse_encoded(prev, record, range, *used, &mut scratch)
            {
                batch.push(row);
                if batch.len() == batch_size {
                    self.append_lines(&batch, &scratch, &[], false);
                    batch.clear();
                    scratch.clear();
                } else {
                    previous = Some((prev, index));
                }
                // The final scalar (used by REP) is unchanged.
                consumed = end + 1;
                continue;
            }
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

            // The styled batcher can retain a run of identical records
            // as a single span. Reuse it for plain output when a new
            // batch starts with copies, including the CRLF boundary.
            if batch.is_empty()
                && ascii
                && !line.is_empty()
                && line.len() <= cols
                && bytes[end + 1..].starts_with(&bytes[consumed..=end])
            {
                return consumed + self.ingest_styled(&bytes[consumed..]);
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
                        self.append_lines(&batch, &scratch, &[], false);
                        batch.clear();
                        scratch.clear();
                    }
                    line = rest;
                }
            } else {
                let Some(row) = encode(line, cols, &mut scratch, self.grapheme_clustering) else {
                    break;
                };
                previous = Some((line, batch.len()));
                batch.push(row);
            }
            if batch.len() == batch_size {
                self.append_lines(&batch, &scratch, &[], false);
                batch.clear();
                scratch.clear();
            }
            self.last = last.or(self.last);
            consumed = end + 1;
        }
        if !batch.is_empty() {
            self.append_lines(&batch, &scratch, &[], false);
        }
        consumed
    }

    /// At CRLF on a freshly scrolled blank bottom row, consume complete
    /// records of printable ASCII and plain SGR that fit one row. Rows that
    /// scroll out within this read go straight to history; only the visible
    /// suffix becomes live cells. Returns the bytes consumed. The cheap
    /// rejections stay inline; the batch itself is kept out of line, where
    /// it does not slow the per-record loop of `ingest_runs`.
    #[inline]
    pub(in super::super) fn ingest_styled(&mut self, bytes: &[u8]) -> usize {
        // Most rejections are Unicode records. Test the next one word-wise first.
        if memchr::memchr(b'\n', bytes).is_none_or(|end| !bytes[..end].is_ascii()) {
            return 0;
        }
        let g = &self.screen.grid;
        let pad = super::CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();
        if self.insert
            || self.top != 0
            || self.bottom != g.rows
            || self.flags.contains(ModeFlags::ALT_SCREEN)
            || !self.flags.contains(ModeFlags::LINE_WRAP)
            || self.screen.charsets[self.screen.charset]
            || g.rows < 2
            || g.x != 0
            || g.pending_wrap
            || g.y + 1 != g.rows
            || g.live[g.y]
                .cached
                .as_ref()
                .is_none_or(|c| c.used != 0 || !c.text.is_empty() || !c.runs.is_empty())
            || g.live[g.y - 1].cells[g.cols - 1].flags & pad != 0
            // The interned SGR reset fast path assumes an unprotected pen.
            || self.screen.pen.flags & super::CellAttrs::PROTECTED.bits() != 0
            || !self.pen_scrolls_blank()
        {
            return 0;
        }
        self.styled_batch(bytes)
    }

    #[inline(never)]
    fn styled_batch(&mut self, bytes: &[u8]) -> usize {
        let cols = self.screen.grid.cols;
        let batch_size = (65536 / cols).min(512);
        self.pens.trim();
        let Some(mut pen) = self.pens.id(&self.screen.pen) else {
            return 0;
        };
        let mut consumed = 0;
        let mut batch = Vec::new();
        let mut scratch = Vec::new();
        let mut runs: Vec<IdRun> = Vec::new();
        // The previous record, the pen it started from, its row and end pen.
        let mut previous: Option<Previous<'_>> = None;
        // Scratch holds only printable ASCII. Cache hits do not update the
        // screen's pen, and scrolling in blank rows reads it.
        let flush =
            |state: &mut Self, pen: u16, batch: &[Row<'_>], scratch: &[u8], runs: &[IdRun]| {
                state.screen.pen.clone_from(state.pens.pen(pen));
                let text = str::from_utf8(scratch).expect("printable ASCII");
                state.append_lines(batch, text, runs, true);
                // Nothing holds an id now but the current pen. Bound the
                // table within one large read, not only between reads.
                if state.pens.trim() {
                    return state
                        .pens
                        .id(&state.screen.pen)
                        .expect("an empty pen table has room");
                }
                pen
            };
        // Search from the last record consumed: runs of copies skip ahead.
        while let Some(end) = memchr::memchr(b'\n', &bytes[consumed..]).map(|i| consumed + i) {
            let Some(line) = bytes[consumed..end].strip_suffix(b"\r") else {
                break;
            };
            if let Some((raw, from, span, to)) = previous
                && raw == line
                && from == pen
            {
                // Count the whole run of copies at once, as repeat_record does.
                let record = &bytes[consumed..=end];
                let mut more = if from == to {
                    copies(record, &bytes[end + 1..]).min(u32::MAX as usize - 1)
                } else {
                    0
                };
                if span.text().is_empty() {
                    // Blank rows are cheap to archive, but keep them in the batch.
                    more = more.min(batch_size - 1 - batch.len());
                    for _ in 0..=more {
                        batch.push(Row::Styled(span));
                    }
                } else {
                    batch.push(Row::Again(span, 1 + more as u32));
                }
                pen = to;
                consumed = end + 1 + more * record.len();
                if batch.len() == batch_size {
                    pen = flush(self, pen, &batch, &scratch, &runs);
                    batch.clear();
                    scratch.clear();
                    runs.clear();
                    previous = None;
                }
                continue;
            } else {
                let start = pen;
                let (t0, r0) = (scratch.len(), runs.len());
                match self.styled_line(line, cols, &mut scratch, &mut runs, &mut pen) {
                    Some(last) => {
                        if let Some(b) = last {
                            self.last = Some(char::from(b));
                        }
                    }
                    None => {
                        scratch.truncate(t0);
                        runs.truncate(r0);
                        pen = start;
                        break;
                    }
                }
                let span = Span::new(t0..scratch.len(), r0..runs.len());
                batch.push(Row::Styled(span));
                previous = Some((line, start, span, pen));
            }
            consumed = end + 1;
            if batch.len() == batch_size {
                pen = flush(self, pen, &batch, &scratch, &runs);
                batch.clear();
                scratch.clear();
                runs.clear();
                previous = None;
            }
        }
        if !batch.is_empty() {
            pen = flush(self, pen, &batch, &scratch, &runs);
        }
        self.screen.pen.clone_from(self.pens.pen(pen));
        // An idle pane keeps no more pens than the next batch would.
        self.pens.release();
        consumed
    }

    /// Apply one plain SGR to an interned pen. A miss materializes the pen
    /// and dispatches exactly as `apply_sgr` would. None if the table is full.
    #[inline]
    fn sgr_id(&mut self, from: u16, params: &[u8], key: Option<u64>) -> Option<u16> {
        if let Some(key) = key {
            // A batch starts without a hyperlink and plain SGR cannot
            // open one. A standalone reset restores pen zero.
            let to = if key == 0 || key == u64::from(b'0') {
                Some(0)
            } else {
                self.pens.get(from, key)
            };
            if to.is_some() {
                self.dcs.cancel_pending();
                return to;
            }
        }
        self.materialize_sgr(from, params, key)
    }

    // Keep style construction and interning out of the scan for cached runs.
    #[inline(never)]
    fn materialize_sgr(&mut self, from: u16, params: &[u8], key: Option<u64>) -> Option<u16> {
        self.screen.pen.clone_from(self.pens.pen(from));
        self.apply_sgr(params);
        let to = self.pens.id(&self.screen.pen)?;
        let linked = |c: &super::Cell| c.style.as_ref().is_some_and(|s| s.link.is_some());
        if let Some(key) = key
            && !linked(self.pens.pen(from))
            && !linked(&self.screen.pen)
        {
            self.pens.put(from, key, to);
        }
        Some(to)
    }

    // Parse one record as print_ascii and SGR dispatch would build it on a
    // blank cached row. Returns the last printed byte, or None when the
    // record needs the editing path (the caller restores the pen).
    fn styled_line(
        &mut self,
        mut line: &[u8],
        cols: usize,
        scratch: &mut Vec<u8>,
        runs: &mut Vec<IdRun>,
        pen: &mut u16,
    ) -> Option<Option<u8>> {
        let base = scratch.len();
        let first = runs.len();
        let mut last = None;
        loop {
            // Validate and find the next escape in one pass. Segments
            // between SGRs are short, so a scalar loop beats a SIMD call.
            let n = line
                .iter()
                .position(|b| !(32..127).contains(b))
                .unwrap_or(line.len());
            if n > 0 {
                let x = scratch.len() - base;
                let end = x + n;
                if end > cols {
                    return None;
                }
                if n <= 8 {
                    // Avoid a memcpy call for the one-cell runs of per-cell styling.
                    for &b in &line[..n] {
                        scratch.push(b);
                    }
                } else {
                    scratch.extend_from_slice(&line[..n]);
                }
                if *pen != 0 {
                    if let Some(prev) = runs[first..].last_mut()
                        && usize::from(prev.end) == x
                        && prev.pen == *pen
                    {
                        prev.end = end as u16;
                    } else {
                        runs.push(IdRun {
                            start: x as u16,
                            end: end as u16,
                            pen: *pen,
                        });
                    }
                }
                last = Some(line[n - 1]);
            }
            if n == line.len() {
                break;
            }
            // Measure the SGR and pack its short key in one pass.
            let rest = line[n..].strip_prefix(b"\x1b[")?;
            let mut key = 0u64;
            let mut i = 0;
            while let Some(&b) = rest.get(i)
                && matches!(b, b'0'..=b'9' | b';' | b':')
            {
                if i < super::super::pens::SHORT {
                    key |= u64::from(b) << (8 * i);
                }
                i += 1;
            }
            if rest.get(i) != Some(&b'm') {
                return None;
            }
            let key = (i <= super::super::pens::SHORT).then_some(key);
            *pen = self.sgr_id(*pen, &rest[..i], key)?;
            line = &rest[i + 1..];
        }
        let p = self.pens.pen(*pen);
        p.style
            .as_ref()
            .is_none_or(|s| s.bg == super::super::CellColor::BACKGROUND && s.link.is_none())
            .then_some(last)
    }

    fn append_lines(&mut self, batch: &[Row<'_>], scratch: &str, ids: &[IdRun], styled: bool) {
        // The bottom line is blank both before and after the batch. The
        // priming scroll has already marked the entire screen damaged.
        let total: usize = batch.iter().map(Row::count).sum();
        let visible = total.min(self.bottom - 1);
        // Split at the first visible row, possibly inside a run of copies.
        let (mut split, mut partial) = (0, total - visible);
        while split < batch.len() && partial >= batch[split].count() {
            partial -= batch[split].count();
            split += 1;
        }
        self.scroll(0, self.bottom, visible, true);
        let grid = &mut self.screen.grid;
        let runs = BatchRuns {
            ids,
            pens: styled.then_some(&self.pens),
        };
        self.step.evicted += grid.archive(&batch[..split], scratch, runs);
        if partial > 0
            && let Row::Again(span, _) = batch[split]
        {
            let copies = Row::Again(span, partial as u32);
            self.step.evicted += grid.archive(&[copies], scratch, runs);
        }
        let live = batch[split..].iter().enumerate().flat_map(|(i, row)| {
            std::iter::repeat_n(row, row.count() - if i == 0 { partial } else { 0 })
        });
        let mut styles = Vec::new();
        for (y, saved) in (self.bottom - 1 - visible..).zip(live) {
            let row = &mut grid.live[y];
            let (text, wrapped) = match saved {
                Row::Ascii(text, wrapped) => (*text, *wrapped),
                Row::Styled(span) | Row::Again(span, _) => {
                    let text = &scratch[span.text()];
                    runs.fill(span.runs(), &mut styles);
                    for (cell, b) in row.cells.iter_mut().zip(text.bytes()) {
                        cell.c = char::from(b);
                    }
                    for run in &styles {
                        for cell in &mut row.cells[usize::from(run.start)..usize::from(run.end)] {
                            cell.flags = run.flags;
                            cell.style.clone_from(&run.style);
                        }
                    }
                    let cached = row.cached.get_or_insert_default();
                    cached.used = text.len();
                    cached.text.clear();
                    cached.text.push_str(text);
                    cached.runs.clear();
                    cached.runs.append(&mut styles);
                    row.wrapped = false;
                    continue;
                }
                Row::Encoded(range, used) => {
                    // The live suffix often scrolls out on the very next read.
                    // Keep the encoding so scrolling can skip cell comparisons.
                    let text = &scratch[range.clone()];
                    let cached = row.cached.get_or_insert_default();
                    cached.used = usize::from(*used);
                    cached.text.clear();
                    cached.text.push_str(text);
                    decode_text(text, &mut row.cells);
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
    // Leave overstrikes, wraps and uncertain cluster boundaries to editing.
    pub(in super::super) fn append_letters(&mut self, text: &str) -> Option<usize> {
        let line = &mut self.live[self.y];
        let cached = line.cached.as_mut()?;
        if self.pending_wrap
            || self.x != cached.used
            || !cached.runs.is_empty()
            || text.is_empty()
            || text.len() > (self.cols - self.x) * 2
            || !narrow_letters(text)
            || cached
                .text
                .chars()
                .next_back()
                .is_some_and(|c| !independent(c))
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

    fn archive(&mut self, rows: &[Row<'_>], scratch: &str, runs: BatchRuns<'_>) -> usize {
        let total: usize = rows.iter().map(Row::count).sum();
        if rows.is_empty() || self.limit == 0 {
            return total;
        }
        let evicted = (self.history.len() + total).saturating_sub(self.limit);
        let mut styles = Vec::new();
        for saved in rows {
            match saved {
                Row::Ascii(text, wrapped) => self.save_ascii(text, &[], *wrapped),
                Row::Styled(span) => {
                    runs.fill(span.runs(), &mut styles);
                    self.save_ascii(&scratch[span.text()], &styles, false);
                }
                // As in repeat_record: the previous row already holds this
                // record, so share its base and edits.
                Row::Again(span, n) => {
                    // Evictions and display offsets use the full count.
                    // Identical rows beyond the retention limit can never
                    // be observed between records in the same read.
                    let count = (*n as usize).min(self.limit);
                    if !self.repeat_previous(count) {
                        runs.fill(span.runs(), &mut styles);
                        for _ in 0..count {
                            self.save_ascii(&scratch[span.text()], &styles, false);
                        }
                    }
                }
                Row::Encoded(range, used) => {
                    self.save_encoded(&scratch[range.clone()], *used, false)
                }
            }
        }
        if self.offset > 0 {
            self.offset = (self.offset + total).min(self.history.len());
        }
        evicted
    }

    /// Reuse a single base and edit list for an entire run. Evict once
    /// before appending, including when the base itself leaves history.
    fn repeat_previous(&mut self, count: usize) -> bool {
        let Some(prev) = self.history.back_mut() else {
            return false;
        };
        let edits = match &prev.data {
            Content::Full(_) => NO_EDITS,
            Content::Patch { edits, .. } => *edits,
            Content::Packed(_) => return false,
        };
        let saved = prev.patched(edits, false);
        let Content::Patch { base, .. } = saved.data else {
            unreachable!("patched rows share a record");
        };
        self.predictor = None;
        let evict = (self.history.len() + count).saturating_sub(self.limit);
        // The copies fit exactly when the preceding row was in the
        // known prefix. Otherwise evictions only shorten that prefix.
        if self.prefix.len == self.history.len() {
            self.prefix.len += count - evict;
        } else {
            self.prefix.len = self.prefix.len.saturating_sub(evict);
        }
        self.history.drain(..evict);
        if self.history.len() + count > self.history.capacity() {
            let additional = count
                .max(self.history.len())
                .min(self.limit - self.history.len());
            self.history.reserve_exact(additional);
        }
        // The preceding row already accounted for this width.
        self.history.extend((0..count).map(|_| Saved {
            data: Content::Patch {
                base: base.clone(),
                edits,
            },
            used: saved.used,
            wrapped: false,
        }));
        true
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
        let text = if styled >= text.len() {
            text
        } else {
            &text[..styled + text[styled..].trim_end_matches(' ').len()]
        };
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
        // Repeat the first message after changing the prefix. Include
        // controls and a same-length non-ASCII prefix between matches.
        for _ in 0..16 {
            for prefix in ["00", "01", "00", "é", "12", "ZZ"] {
                input.push_str(&format!("{prefix}世界  \r\n"));
            }
        }
        input.push_str("\x07X世界  \r\n\x1b[2bX");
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
    fn repeated_log_lines_keep_their_edits_when_the_base_leaves_history() {
        let mut bytes = String::new();
        for (job, copies) in [(0, 7), (1, 25), (2, 1024), (3, 5)] {
            bytes.push_str(&format!("\x1b[32mworker {job} finished\x1b[m\r\n").repeat(copies));
        }
        let run = |read| {
            let mut s = TerminalScreen::with_engine(TerminalEngineKind::Native, 3, 40, 23);
            s.process_bytes(b"old\r\nlines\r\nhere\r\n");
            s.set_scrollback(1);
            for part in bytes.as_bytes().chunks(read) {
                s.process_bytes(part);
            }
            let original = s.text_lines(0, 23);
            s.resize(3, 10);
            (
                s.export_replay_bytes(),
                s.scrollback_lineage(),
                s.scrollback_offset(),
                original,
            )
        };
        let single = run(1);
        assert!(single.3[0].starts_with("worker 2"));
        assert!(single.3[22].starts_with("worker 3"));
        for chunk in [512, 4096, bytes.len()] {
            assert_eq!(single, run(chunk), "read size {chunk}");
        }
    }

    #[test]
    fn copies_counts_whole_records_only() {
        use super::copies;
        let record = b"ab\x1b[31mc\r\n";
        let mut rest = record.repeat(70_000);
        assert_eq!(copies(record, &rest), 70_000);
        rest.truncate(rest.len() - 1);
        assert_eq!(copies(record, &rest), 69_999);
        rest[record.len() * 40_000 + 3] = b'x';
        assert_eq!(copies(record, &rest), 40_000);
        assert_eq!(copies(record, b"ab"), 0);
    }

    #[test]
    fn many_pens_in_one_read_stay_bounded() {
        // 6,500 records of ten truecolor pens each: about 65,000 distinct
        // pens in a single read, near the id limit.
        let mut bytes = Vec::new();
        for i in 0..6_500u32 {
            for j in 0..10u32 {
                let c = i * 10 + j;
                let (r, g, b) = (c & 0xff, (c >> 8) & 0xff, (c >> 16) & 0xff);
                bytes.extend(format!("\x1b[38;2;{r};{g};{b}mx").bytes());
            }
            bytes.extend(b"\x1b[m\r\n");
        }
        let feed = |chunk: usize| {
            let mut screen = TerminalScreen::with_engine(TerminalEngineKind::Native, 4, 40, 100);
            for part in bytes.chunks(chunk) {
                screen.process_bytes(part);
            }
            screen
        };
        let mut whole = feed(usize::MAX);
        let crate::widgets::terminal::screen::engine::Engine::Native(engine) = &whole.engine else {
            unreachable!("a Native screen");
        };
        let keep = super::super::super::pens::Pens::KEEP;
        let (held, slots) = engine.state.pens.size();
        assert!(
            held <= keep && slots <= 2 * keep,
            "{held} pens, {slots} slots"
        );
        // Small reads take the scalar path: the result must not depend on it.
        let mut small = feed(15);
        assert_eq!(whole.export_replay_bytes(), small.export_replay_bytes());
    }

    #[test]
    fn batch_rows_stay_small() {
        // Plain batches hold thousands of rows. Styled spans must not
        // widen every row of them.
        assert!(std::mem::size_of::<super::Row<'_>>() <= 24);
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
        assert_eq!(grid.archive(&rows, &scratch, Default::default()), 4);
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
