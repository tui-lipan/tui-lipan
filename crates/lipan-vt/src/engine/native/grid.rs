//! Only the live rows are edited. Scrolling recycles their buffers while
//! appending text and non-default style runs to a separate history ring.
use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::VecDeque;
use std::rc::Rc;

use super::{Cell, CellAttrs, CellColor, PromptAnchor, ResizeOutcome, ResizeRequest, Style};

mod bulk;
mod glyphs;
pub(super) mod recovery;
mod reflow;
pub(super) mod snapshot;

pub(super) struct Grid {
    pub(super) rows: usize,
    pub(super) cols: usize,
    pub(super) x: usize,
    pub(super) y: usize,
    pub(super) pending_wrap: bool,
    pub(super) offset: usize,
    limit: usize,
    live: VecDeque<Line>,
    history: VecDeque<Saved>,
    // Initial hard lines known to fit in a given width.
    prefix: Prefix,
    dictionary: glyphs::Dictionary,
    // The full line that the newest record (or its patch) refers to.
    // A miss swaps out the predictor and reuses its buffer for the next
    // blank live row. Invalidate it on any other change to the back.
    predictor: Option<Line>,
    hydration_cache: Option<snapshot::HydrationCache>,
    // A renderer reading each batch benefits from decoding straight
    // into the recycled cell buffers. This hint affects storage only.
    live_rows_read: std::cell::Cell<bool>,
}

#[derive(Default)]
struct Prefix {
    len: usize,
    width: usize,
}

struct Line {
    // Keep an archive-ready copy while appending. Other edits invalidate
    // the copy via line_mut.
    cached: Option<Cached>,
    cells: Vec<Cell>,
    wrapped: bool,
}

// One scalar per column, including CONTINUATION for a wide spacer.
// Only ASCII rows can contain styles, so run boundaries are byte offsets.
#[derive(Default)]
struct Cached {
    text: LiveText,
    runs: Vec<Run>,
    used: usize,
    // An encoded run on a blank line can go straight to history. Until
    // somebody reads or edits it, the backing cells remain blank.
    deferred: Option<OnceCell<Vec<Cell>>>,
}

// A short ASCII append needs only a byte copy. Validate the complete
// row on export. Already encoded Unicode runs stay valid strings so
// archiving them needs no further pass over their bytes.
enum LiveText {
    Ascii(Vec<u8>),
    Encoded(String),
}

impl Default for LiveText {
    fn default() -> Self {
        Self::Ascii(Vec::new())
    }
}

impl LiveText {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Ascii(b) => b,
            Self::Encoded(s) => s.as_bytes(),
        }
    }

    fn text(&self) -> &str {
        match self {
            Self::Ascii(b) => str::from_utf8(b).expect("only ASCII bytes in a live ASCII row"),
            Self::Encoded(s) => s,
        }
    }

    fn clear(&mut self) -> &mut Vec<u8> {
        if let Self::Encoded(text) = self {
            *self = Self::Ascii(std::mem::take(text).into_bytes());
        }
        let Self::Ascii(bytes) = self else {
            unreachable!()
        };
        bytes.clear();
        bytes
    }

    fn append_encoded(&mut self, text: &str) -> &mut String {
        if let Self::Ascii(bytes) = self {
            let s = String::from_utf8(std::mem::take(bytes))
                .expect("only ASCII bytes in a live ASCII row");
            *self = Self::Encoded(s);
        }
        let Self::Encoded(s) = self else {
            unreachable!()
        };
        s.push_str(text);
        s
    }
}

// Keep only the style prefix that ends before the new suffix.
fn trim_runs(runs: &mut Vec<Run>, start: usize) {
    while runs.last().is_some_and(|r| usize::from(r.start) >= start) {
        runs.pop();
    }
    if let Some(last) = runs.last_mut() {
        last.end = last.end.min(start as u16);
    }
}

// A deletion maps both run endpoints through the same cut. An
// insertion inside a styled span would split it, so use cells there.
#[inline(never)]
fn shift_runs(runs: &mut Vec<Run>, x: usize, n: usize, cols: usize, right: bool) -> bool {
    let first = runs.partition_point(|r| usize::from(r.end) <= x);
    if first == runs.len() {
        return true;
    }
    if right {
        if usize::from(runs[first].start) < x {
            return false;
        }
        trim_runs(runs, cols - n);
        for run in &mut runs[first..] {
            run.start += n as u16;
            run.end += n as u16;
        }
    } else {
        let shift = |v: u16| {
            if v <= x as u16 {
                v
            } else {
                v.saturating_sub(n as u16).max(x as u16)
            }
        };
        runs.retain_mut(|r| {
            r.start = shift(r.start);
            r.end = shift(r.end);
            r.start < r.end
        });
    }
    true
}

impl Cached {
    fn materialize(&mut self, cells: &mut Vec<Cell>) {
        let Some(view) = self.deferred.take() else {
            return;
        };
        if let Some(view) = view.into_inner() {
            *cells = view;
        } else if let LiveText::Encoded(text) = &self.text {
            decode_text(text, cells);
        } else {
            // The recycled backing cells are still blank.
            for (cell, b) in cells.iter_mut().zip(self.text.bytes().iter().copied()) {
                cell.c = char::from(b);
            }
            for run in &self.runs {
                for cell in &mut cells[usize::from(run.start)..usize::from(run.end)] {
                    cell.flags = run.flags;
                    cell.style.clone_from(&run.style);
                }
            }
        }
    }
}

impl Line {
    fn new(cols: usize) -> Self {
        Self {
            cached: None,
            cells: vec![Cell::default(); cols],
            wrapped: false,
        }
    }

    fn view(&self) -> &[Cell] {
        if let Some(record) = &self.cached
            && let Some(view) = &record.deferred
        {
            return view.get_or_init(|| match &record.text {
                LiveText::Ascii(bytes) => ascii_cells(bytes, &record.runs, self.cells.len()),
                LiveText::Encoded(text) => {
                    let mut cells = vec![Cell::default(); self.cells.len()];
                    decode_text(text, &mut cells);
                    cells
                }
            });
        }
        &self.cells
    }

    // Deferred ASCII cannot contain wide cells. Avoid expanding it for
    // cursor damage on every read. Encoded rows can contain wide pairs.
    fn width_cells(&self) -> &[Cell] {
        if matches!(
            &self.cached,
            Some(Cached {
                text: LiveText::Encoded(_),
                deferred: Some(_),
                ..
            })
        ) {
            self.view()
        } else {
            &self.cells
        }
    }

    fn edit(&mut self) -> &mut Vec<Cell> {
        if let Some(record) = &mut self.cached {
            record.materialize(&mut self.cells);
        }
        self.cached = None;
        &mut self.cells
    }

    fn detach_wrap(&mut self) {
        self.wrapped = false;
        if let Some(last) = self.cells.last_mut() {
            last.flags &= !CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();
        }
    }

    fn erase(&mut self, blank: &Cell) {
        if let Some(record) = &mut self.cached
            && *blank == Cell::default()
        {
            if record.deferred.take().is_some() {
                record.runs.clear();
            } else if record.runs.is_empty() {
                if record.text.bytes().len() == record.used {
                    for cell in &mut self.cells[..record.used] {
                        cell.c = ' ';
                    }
                } else {
                    for cell in &mut self.cells[..record.used] {
                        cell.c = ' ';
                        cell.flags = 0;
                    }
                }
            } else {
                let mut pos = 0;
                for run in record.runs.drain(..) {
                    let start = usize::from(run.start);
                    let end = usize::from(run.end);
                    for cell in &mut self.cells[pos..start] {
                        cell.c = ' ';
                    }
                    if run.style.is_some() {
                        for cell in &mut self.cells[start..end] {
                            *cell = Cell::default();
                        }
                    } else {
                        for cell in &mut self.cells[start..end] {
                            cell.c = ' ';
                            cell.flags = 0;
                        }
                    }
                    pos = end;
                }
                for cell in &mut self.cells[pos..record.used] {
                    cell.c = ' ';
                }
            }
            record.text.clear();
            record.used = 0;
        } else {
            blank.fill_blanks(&mut self.cells);
            self.cached = (*blank == Cell::default()).then(Cached::default);
        }
        self.wrapped = false;
    }

    // Insert into deferred ASCII without rotating a full row of cells.
    // The suffix already has default styling, as do the inserted bytes.
    fn insert_ascii(&mut self, x: usize, bytes: &[u8]) -> bool {
        let Some(Cached {
            text: LiveText::Ascii(text),
            used,
            runs,
            deferred,
        }) = &mut self.cached
        else {
            return false;
        };
        if !runs.is_empty() || (*used > 0 && deferred.is_none()) {
            return false;
        }
        let end = x + bytes.len();
        let keep = used.saturating_sub(x).min(self.cells.len() - end);
        text.resize(end + keep, b' ');
        text.copy_within(x..x + keep, end);
        text[x..end].copy_from_slice(bytes);
        *used = text.len();
        *deferred = Some(OnceCell::new());
        self.wrapped = false;
        true
    }

    // Shift only the occupied suffix. Implicit blanks need no storage.
    fn shift_ascii(&mut self, x: usize, n: usize, right: bool) -> bool {
        let Some(Cached {
            text: LiveText::Ascii(text),
            used,
            runs,
            deferred,
        }) = &mut self.cached
        else {
            return false;
        };
        if x >= *used {
            self.wrapped = false;
            return true;
        }
        if deferred.is_none() {
            if !runs.is_empty() {
                return false;
            }
            // A previous read may have expanded a plain ASCII prefix.
            // Restore the blank backing cells once for subsequent edits.
            for c in &mut self.cells[..*used] {
                c.c = ' ';
            }
        }
        if !runs.is_empty() && !shift_runs(runs, x, n, self.cells.len(), right) {
            return false;
        }
        self.wrapped = false;
        let end = x + n;
        if right {
            let keep = (*used - x).min(self.cells.len() - end);
            text.resize(end + keep, b' ');
            text.copy_within(x..x + keep, end);
            text[x..end].fill(b' ');
        } else {
            let keep = used.saturating_sub(end);
            if keep != 0 {
                text.copy_within(end.., x);
            }
            text.truncate(x + keep);
        }
        *used = text.len();
        *deferred = Some(OnceCell::new());
        true
    }

    /// On a multibyte row a column index need not be a byte offset.
    fn print_cached(&mut self, x: usize, bytes: &[u8], pen: &Cell) -> bool {
        let Some(Cached {
            text,
            runs,
            used,
            deferred,
        }) = &mut self.cached
        else {
            return false;
        };
        let styled = pen.flags != 0 || pen.style.is_some();
        let end = x + bytes.len();
        match text {
            LiveText::Encoded(s) => {
                if styled || x < *used {
                    return false;
                }
                s.extend(std::iter::repeat_n(' ', x - *used));
                s.push_str(str::from_utf8(bytes).expect("ASCII run"));
            }
            LiveText::Ascii(text) => {
                if x < *used && (styled || !runs.is_empty()) {
                    // A status update can replace its last colored field
                    // in place, even when a read splits that field.
                    let Some(view) = deferred else {
                        return false;
                    };
                    if let Some(last) = runs.last()
                        && end < usize::from(last.end)
                    {
                        if !styled {
                            // A gap opened by ICH can precede a styled suffix.
                            let index = runs.partition_point(|r| usize::from(r.end) <= x);
                            if usize::from(runs[index].start) < end {
                                return false;
                            }
                        } else if x < usize::from(last.start) || !last.matches_pen(pen) {
                            return false;
                        }
                        view.take();
                        text[x..end].copy_from_slice(bytes);
                        return true;
                    }
                    view.take();
                    trim_runs(runs, x);
                }
                if x >= *used {
                    if x > *used {
                        text.resize(x, b' ');
                    }
                    text.extend_from_slice(bytes);
                } else {
                    if text.len() < end {
                        text.resize(end, b' ');
                    }
                    text[x..end].copy_from_slice(bytes);
                }
            }
        }
        // At the left margin even a short styled run can start a log
        // line. Keep its style once per run until a cell read or edit.
        // Keep short labels elsewhere in the existing cell buffer.
        let min_span = if x == 0 { 2 } else { 24 };
        if *used == 0 && (bytes.len() >= min_span || (styled && x == 0)) {
            *deferred = Some(OnceCell::new());
        }
        if styled {
            if let Some(last) = runs.last_mut()
                && usize::from(last.end) == x
                && last.matches_pen(pen)
            {
                last.end = end as u16;
            } else {
                runs.push(Run {
                    start: x as u16,
                    end: end as u16,
                    flags: pen.flags,
                    style: pen.style.clone(),
                });
            }
        }
        *used = (*used).max(end);
        if let Some(view) = deferred {
            let Some(cells) = view.take() else {
                return true;
            };
            // A reader already expanded the prefix. Keep appending in place.
            self.cells = cells;
            *deferred = None;
        }
        let cells = &mut self.cells[x..end];
        if styled {
            let flags = pen.flags;
            if let Some(style) = &pen.style {
                for (cell, &b) in cells.iter_mut().zip(bytes) {
                    cell.c = char::from(b);
                    cell.flags = flags;
                    cell.style = Some(Rc::clone(style));
                }
            } else {
                for (cell, &b) in cells.iter_mut().zip(bytes) {
                    cell.c = char::from(b);
                    cell.flags = flags;
                }
            }
        } else {
            for (cell, &b) in cells.iter_mut().zip(bytes) {
                cell.c = char::from(b);
            }
        }
        true
    }
}

// One scalar per column including wide spacers. All column bounds fit
// u16 because the public dimensions are u16, including an exclusive end.
#[derive(Default)]
struct Saved {
    data: Content,
    used: u16,
    wrapped: bool,
}

// Keep edits inline so a line differing only in a counter, timestamp
// or other short field does not own any heap allocation. Patches always
// refer directly to the base record, never another patch.
enum Content {
    Full(Record),
    Packed(glyphs::Packed),
    Patch { base: Rc<Record>, edits: Edits },
}

impl Default for Content {
    fn default() -> Self {
        Self::Full(Record::default())
    }
}

// Six column/value pairs fit beside the base pointer without making
// a patch larger than a full record. Column u16::MAX is never addressable.
#[derive(Clone, Copy, Debug)]
struct Edits {
    columns: [u16; 6],
    chars: [char; 6],
}
const NO_EDITS: Edits = Edits {
    columns: [u16::MAX; 6],
    chars: [' '; 6],
};

#[derive(Default)]
struct Record {
    text: String,
    runs: Vec<Run>,
}

#[derive(Clone)]
struct Run {
    style: Option<Rc<Style>>,
    start: u16,
    end: u16,
    flags: u16,
}

impl Run {
    fn matches_pen(&self, pen: &Cell) -> bool {
        self.flags == pen.flags
            && self.style.as_ref().map(Rc::as_ptr) == pen.style.as_ref().map(Rc::as_ptr)
    }

    fn changes_text(&self) -> bool {
        self.flags & (CellAttrs::HIDDEN | CellAttrs::SPACERS).bits() != 0
            || self.style.as_ref().is_some_and(|s| !s.combining.is_empty())
    }
}

// Single-column grids cannot fit a wide glyph. Keep its two cell
// positions as a replacement character and a blank, as on Alacritty.
fn narrow(cell: &mut Cell) {
    if cell.flags & CellAttrs::WIDE_CHAR.bits() != 0 {
        use unicode_width::UnicodeWidthChar;
        cell.c = char::REPLACEMENT_CHARACTER;
        // A flag's second indicator or a joined emoji cannot stand on
        // its own after the glyph is replaced. Keep ordinary accents.
        if let Some(style) = &mut cell.style
            && style
                .combining
                .iter()
                .any(|c| c.width().is_some_and(|width| width != 0))
        {
            Rc::make_mut(style).combining.clear();
        }
    }
    cell.flags &=
        !(CellAttrs::WIDE_CHAR | CellAttrs::WIDE_CHAR_SPACER | CellAttrs::LEADING_WIDE_CHAR_SPACER)
            .bits();
}

fn used_columns(cells: &[Cell]) -> usize {
    cells
        .iter()
        .rposition(|cell| cell.c != ' ' || cell.flags != 0 || cell.style.is_some())
        .map_or(0, |i| i + 1)
}

// NUL is a control, never a printable terminal cell. In an archived
// row it stands for the trailing blank of a two-column glyph. This keeps
// the scalar-to-column correspondence and leaves style runs independent
// of width, even in a paragraph mixing single- and double-width text.
// Keep explicit flags for malformed pairs and spacers modified by HT.
const CONTINUATION: char = '\0';

// Only regional indicators and skin tones need DEC 2027 checks on
// unmarked cells. Keep image placeholders on the redacting text path.
fn simple_text(text: &str) -> bool {
    memchr::memchr2_iter(0xf0, 0xf4, text.as_bytes()).all(|i| {
        !matches!(
            text[i..].chars().next(),
            Some('\u{1f1e6}'..='\u{1f1ff}' | '\u{1f3fb}'..='\u{1f3ff}' | '\u{100000}'..)
        )
    })
}

impl<'a> super::TextCache<'a> {
    // A nonempty text identifies its record, and with it the runs.
    fn plain_runs(&mut self, text: &'a str, runs: &[Run]) -> bool {
        if let Some((seen, plain)) = self.plain
            && !text.is_empty()
            && std::ptr::eq(seen, text)
        {
            return plain;
        }
        let plain = !runs.iter().any(Run::changes_text);
        self.plain = Some((text, plain));
        plain
    }

    fn push_patch(&mut self, base: &'a str, edits: &Edits, out: &mut String) -> bool {
        if self.base.is_none_or(|old| !std::ptr::eq(old, base)) {
            self.base = Some(base);
            self.text.clear();
            self.offsets.clear();
            // Keep mode-sensitive glyphs, image placeholders and trailing
            // whitespace on the ordinary path. Only implicit spacers vanish.
            if !base.ends_with([' ', '\t']) && simple_text(base) {
                for c in base.chars() {
                    self.offsets.push(self.text.len());
                    if c != CONTINUATION {
                        self.text.push(c);
                    }
                }
                self.offsets.push(self.text.len());
            }
        }
        if self.offsets.is_empty() {
            return false;
        }
        let start = out.len();
        let mut from = 0;
        for (&col, &c) in edits.columns.iter().zip(&edits.chars) {
            if col == u16::MAX {
                break;
            }
            if !c.is_ascii_graphic() {
                out.truncate(start);
                return false;
            }
            let col = usize::from(col);
            out.push_str(&self.text[from..self.offsets[col]]);
            out.push(c);
            from = self.offsets[col + 1];
        }
        out.push_str(&self.text[from..]);
        true
    }
}

// The same compact ASCII runs back both live redraws and archived rows.
fn ascii_cells(bytes: &[u8], runs: &[Run], cols: usize) -> Vec<Cell> {
    let mut cells = Vec::with_capacity(cols);
    let mut pos = 0;
    for run in runs {
        let start = usize::from(run.start);
        let end = usize::from(run.end);
        cells.extend(bytes[pos..start].iter().map(|&c| Cell {
            c: char::from(c),
            ..Cell::default()
        }));
        cells.extend(bytes[start..end].iter().map(|&c| Cell {
            c: char::from(c),
            flags: run.flags,
            style: run.style.clone(),
        }));
        pos = end;
    }
    cells.extend(bytes[pos..].iter().map(|&c| Cell {
        c: char::from(c),
        ..Cell::default()
    }));
    cells.resize(cols, Cell::default());
    cells
}

fn decode_text(text: &str, cells: &mut [Cell]) {
    for (x, c) in text.chars().enumerate() {
        if c == CONTINUATION {
            if let Some(lead) = cells[..x].last_mut() {
                lead.flags |= CellAttrs::WIDE_CHAR.bits();
            }
            cells[x].flags |= CellAttrs::WIDE_CHAR_SPACER.bits();
            cells[x].c = ' ';
        } else {
            cells[x].c = c;
        }
    }
}

// Implicit wide pairs occupy two columns but contribute one glyph.
// Check for width overrides before removing the stored spacers.
fn plain_snapshot_text(text: &str) -> bool {
    text.char_indices().all(|(i, c)| {
        #[cfg(feature = "image-placeholders")]
        if c == super::super::super::PLACEHOLDER {
            return false;
        }
        let wide = text.as_bytes().get(i + c.len_utf8()) == Some(&(CONTINUATION as u8));
        !super::super::needs_scalar_layout(c, wide)
    })
}

impl Record {
    fn has_runs(&self, runs: &[Run]) -> bool {
        self.runs.len() == runs.len()
            && self.runs.iter().zip(runs).all(|(a, b)| {
                a.start == b.start
                    && a.end == b.end
                    && a.flags == b.flags
                    && a.style.as_ref().map(Rc::as_ptr) == b.style.as_ref().map(Rc::as_ptr)
            })
    }

    // Keep explicit widths, protection, annotations and tabs on cells.
    fn push_styled(&self, out: &mut String, cache: &mut super::TextCache<'_>) -> bool {
        let special = (CellAttrs::WIDE_CHAR | CellAttrs::SPACERS | CellAttrs::PROTECTED).bits();
        if self.text.ends_with(' ')
            || !simple_text(&self.text)
            || self.runs.iter().any(|r| {
                r.flags & special != 0
                    || r.style
                        .as_ref()
                        .is_some_and(|s| s.link.is_some() || !s.combining.is_empty())
            })
        {
            return false;
        }
        // Each stored scalar occupies one column, including implicit
        // spacers. Convert run boundaries to byte offsets in one pass.
        let ascii = self.text.is_ascii();
        let mut chars = self.text.chars();
        let mut col = 0;
        let mut split_pair = false;
        let mut byte_offset = |end: u16| {
            if ascii {
                return usize::from(end);
            }
            if end > col {
                chars.nth(usize::from(end - col - 1));
                col = end;
            }
            split_pair |= chars.as_str().starts_with(CONTINUATION);
            self.text.len() - chars.as_str().len()
        };
        let runs = self.runs.iter().map(|run| {
            let cell = Cell {
                c: ' ',
                flags: run.flags,
                style: run.style.clone(),
            };
            (byte_offset(run.start)..byte_offset(run.end), cell)
        });
        let wide = !ascii && self.text.contains(CONTINUATION);
        cache.sgr.push_runs(out, &self.text, runs, |out, span| {
            if wide {
                for part in span.split(CONTINUATION) {
                    out.push_str(part);
                }
            } else {
                out.push_str(span);
            }
        }) && !split_pair
    }

    fn write(&mut self, cells: &[Cell]) {
        let used = cells.len();
        self.text.clear();
        self.runs.clear();
        // Leave enough extra room for a Unicode status glyph in an ASCII log.
        if used > 0 {
            self.text.reserve(used + 3);
        }
        let wide = CellAttrs::WIDE_CHAR.bits();
        let spacer = CellAttrs::WIDE_CHAR_SPACER.bits();
        let width = wide | spacer | CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();
        // Copy ordinary spans in one pass per style, including accented
        // text. Only a wide pair needs separate flags for its two cells.
        let mut start = 0;
        while start < used {
            let first = &cells[start];
            // Only encode pairs with a multibyte lead. Then equal byte
            // and column counts prove a record contains no markers.
            if first.flags & width == wide
                && !first.c.is_ascii()
                && let Some(next) = cells.get(start + 1)
                && next.c == ' '
                && next.flags & width == spacer
            {
                self.text.push(first.c);
                self.text.push(CONTINUATION);
                self.push_run(start, start + 1, first.flags & !wide, &first.style);
                self.push_run(start + 1, start + 2, next.flags & !spacer, &next.style);
                start += 2;
            } else {
                let style = first.style.as_ref().map(Rc::as_ptr);
                let end = cells[start + 1..]
                    .iter()
                    .position(|cell| {
                        cell.flags != first.flags || cell.style.as_ref().map(Rc::as_ptr) != style
                    })
                    .map_or(used, |n| start + 1 + n);
                self.text
                    .extend(cells[start..end].iter().map(|cell| cell.c));
                self.push_run(start, end, first.flags, &first.style);
                start = end;
            }
        }
    }

    #[inline]
    fn push_run(&mut self, start: usize, end: usize, flags: u16, style: &Option<Rc<Style>>) {
        if flags == 0 && style.is_none() {
            return;
        }
        if let Some(last) = self.runs.last_mut()
            && usize::from(last.end) == start
            && last.flags == flags
            && last.style.as_ref().map(Rc::as_ptr) == style.as_ref().map(Rc::as_ptr)
        {
            last.end = end as u16;
        } else {
            self.runs.push(Run {
                start: start as u16,
                end: end as u16,
                flags,
                style: style.clone(),
            });
        }
    }

    fn decode(&self, cols: usize, used: u16) -> Line {
        // With one byte per column there are no implicit wide pairs.
        // Build cells in one pass over the runs instead of filling the
        // whole line with blanks, overlaying styles and decoding text.
        if self.text.len() == usize::from(used) {
            let cells = ascii_cells(self.text.as_bytes(), &self.runs, cols);
            return Line {
                cells,
                wrapped: false,
                cached: None,
            };
        }
        let mut line = Line::new(cols);
        for run in &self.runs {
            for cell in &mut line.cells[usize::from(run.start)..usize::from(run.end)] {
                cell.style.clone_from(&run.style);
                cell.flags = run.flags;
            }
        }
        decode_text(&self.text, &mut line.cells);
        line
    }
}

impl Saved {
    fn write(&mut self, cells: &[Cell], wrapped: bool) {
        self.write_trimmed(&cells[..used_columns(cells)], wrapped);
    }

    fn write_trimmed(&mut self, cells: &[Cell], wrapped: bool) {
        self.used = cells.len() as u16;
        self.wrapped = wrapped;
        if !matches!(self.data, Content::Full(_)) {
            self.data = Content::default();
        }
        if let Content::Full(data) = &mut self.data {
            data.write(cells);
        }
    }

    fn decode(&self, cols: usize, dictionary: &glyphs::Dictionary) -> Line {
        let mut line = match &self.data {
            Content::Packed(row) => row.decode(cols, dictionary),
            Content::Full(data) => data.decode(cols, self.used),
            Content::Patch { base, edits } => {
                let mut line = base.decode(cols, self.used);
                for (col, c) in edits.columns.into_iter().zip(edits.chars) {
                    if col == u16::MAX {
                        break;
                    }
                    line.cells[usize::from(col)].c = c;
                }
                line
            }
        };
        line.wrapped = self.wrapped;
        line
    }

    fn patch(&mut self, old: &Line, new: &Line, used: usize) -> Option<Self> {
        if used == 0 || usize::from(self.used) != used {
            return None;
        }
        let mut edits = NO_EDITS;
        let mut n = 0;
        for (i, (a, b)) in old.cells[..used].iter().zip(&new.cells).enumerate() {
            if a.flags != b.flags
                || a.style.as_ref().map(Rc::as_ptr) != b.style.as_ref().map(Rc::as_ptr)
            {
                return None;
            }
            if a.c != b.c {
                // A tab can replace a blank spacer without changing its flags.
                // Do not turn a marker pair into an all-ASCII record
                // when reflow later materializes the edits.
                if a.flags & CellAttrs::WIDE_CHAR_SPACER.bits() != 0
                    || (a.flags & CellAttrs::WIDE_CHAR.bits() != 0 && b.c.is_ascii())
                {
                    return None;
                }
                *edits.columns.get_mut(n)? = i as u16;
                edits.chars[n] = b.c;
                n += 1;
            }
        }
        Some(self.patched(edits, new.wrapped))
    }

    #[inline]
    fn patched(&mut self, edits: Edits, wrapped: bool) -> Self {
        let base = match &mut self.data {
            Content::Full(record) => {
                let base = Rc::new(std::mem::take(record));
                self.data = Content::Patch {
                    base: base.clone(),
                    edits: NO_EDITS,
                };
                base
            }
            Content::Patch { base, .. } => base.clone(),
            Content::Packed(_) => unreachable!("packed rows have no patch predictor"),
        };
        Self {
            used: self.used,
            wrapped,
            data: Content::Patch { base, edits },
        }
    }
}

impl Grid {
    pub(super) fn new(rows: usize, cols: usize, limit: usize) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        Self {
            rows,
            cols,
            x: 0,
            y: 0,
            pending_wrap: false,
            offset: 0,
            limit,
            // Fresh live rows have the same empty text as erased rows.
            live: (0..rows)
                .map(|_| Line {
                    cached: Some(Cached::default()),
                    ..Line::new(cols)
                })
                .collect(),
            history: VecDeque::new(),
            prefix: Prefix::default(),
            dictionary: glyphs::Dictionary::default(),
            predictor: None,
            hydration_cache: None,
            live_rows_read: std::cell::Cell::new(false),
        }
    }

    pub(super) fn history_size(&self) -> usize {
        self.history.len()
    }

    pub(super) fn row(&self, absolute: usize) -> Cow<'_, [Cell]> {
        if let Some(row) = self.history.get(absolute) {
            return Cow::Owned(row.decode(self.cols, &self.dictionary).cells);
        }
        self.live_rows_read.set(true);
        Cow::Borrowed(self.line(absolute - self.history.len()))
    }

    // A snapshot can read a row's text directly when it needs neither
    // annotations nor per-cell layout. ASCII run offsets are byte offsets.
    pub(super) fn visit_snapshot_runs<'a>(
        &'a self,
        absolute: usize,
        cols: u16,
        scratch: &mut String,
        cache: &mut super::TextCache<'a>,
        mut visit: impl FnMut(&str, CellColor, CellColor, CellAttrs),
    ) -> Option<bool> {
        let (text, runs, used, edits, wrapped) = if let Some(row) = self.history.get(absolute) {
            let (record, edits) = match &row.data {
                Content::Full(record) => (record, None),
                Content::Patch { base, edits } => (base.as_ref(), Some(edits)),
                Content::Packed(_) => return None,
            };
            (
                record.text.as_str(),
                &record.runs,
                usize::from(row.used),
                edits,
                row.wrapped,
            )
        } else {
            // Live ASCII appends already have the same text and run
            // boundaries as history. Edits invalidate the cached record.
            let line = self.live.get(absolute - self.history.len())?;
            let record = line.cached.as_ref()?;
            if record.text.bytes().len() != record.used {
                return None;
            }
            (
                record.text.text(),
                &record.runs,
                record.used,
                None,
                line.wrapped,
            )
        };
        if self.cols != usize::from(cols)
            || runs.iter().any(|r| {
                r.changes_text()
                    || r.flags & (CellAttrs::WIDE_CHAR | CellAttrs::ALL_UNDERLINES).bits() != 0
                    || r.style.as_ref().is_some_and(|s| s.link.is_some())
            })
        {
            return None;
        }
        scratch.clear();
        // The snapshot owns this cache for one walk. Validate each
        // Unicode base once. Only printable ASCII edits are applied by
        // push_patch, so they cannot introduce a width override.
        let shared = text.len() != used
            && runs.is_empty()
            && edits.is_some_and(|edits| {
                (cache.base.is_some_and(|prev| std::ptr::eq(prev, text))
                    || plain_snapshot_text(text))
                    && cache.push_patch(text, edits, scratch)
            });
        if !shared {
            reflow::append_edited(scratch, text, used, edits);
            if scratch.len() != used {
                if !runs.is_empty() || !plain_snapshot_text(scratch) {
                    return None;
                }
                if scratch.contains(CONTINUATION) {
                    scratch.retain(|c| c != CONTINUATION);
                }
            }
        }
        scratch.extend(std::iter::repeat_n(' ', self.cols - used));
        let mut pos = 0;
        for run in runs {
            let start = usize::from(run.start);
            if start > pos {
                visit(
                    &scratch[pos..start],
                    CellColor::FOREGROUND,
                    CellColor::BACKGROUND,
                    CellAttrs::empty(),
                );
            }
            pos = usize::from(run.end);
            visit(
                &scratch[start..pos],
                run.style.as_ref().map_or(CellColor::FOREGROUND, |s| s.fg),
                run.style.as_ref().map_or(CellColor::BACKGROUND, |s| s.bg),
                CellAttrs::from_bits_truncate(run.flags),
            );
        }
        if pos < scratch.len() {
            visit(
                &scratch[pos..],
                CellColor::FOREGROUND,
                CellColor::BACKGROUND,
                CellAttrs::empty(),
            );
        }
        Some(wrapped)
    }

    pub(super) fn replay_patch(&self, i: usize) -> Option<super::ReplayPatch<'_>> {
        let row = self.history.get(i)?;
        let Content::Patch { base, edits } = &row.data else {
            return None;
        };
        if row.wrapped || base.runs.is_empty() || base.text.is_empty() {
            return None;
        }
        let count = edits.columns.partition_point(|&x| x != u16::MAX);
        Some(super::ReplayPatch {
            base: &base.text,
            columns: &edits.columns[..count],
            chars: &edits.chars[..count],
        })
    }

    pub(super) fn push_scalar_row<'a>(
        &'a self,
        absolute: usize,
        out: &mut String,
        cache: &mut super::TextCache<'a>,
    ) -> Option<(&'a str, bool)> {
        let row = self.history.get(absolute)?;
        let record = match &row.data {
            Content::Full(record) => record,
            Content::Patch { base, .. } => base.as_ref(),
            Content::Packed(_) => return None,
        };
        // Explicit widths and multi-scalar cells need individual positions.
        // Ordinary wide pairs are already represented in the text itself.
        if !cache.plain_runs(&record.text, &record.runs)
            || record
                .runs
                .iter()
                .any(|r| r.flags & CellAttrs::WIDE_CHAR.bits() != 0)
        {
            return None;
        }
        self.push_saved_text(absolute, out, false, cache)
            .then_some((&record.text, row.wrapped))
    }

    pub(super) fn push_saved_text<'a>(
        &'a self,
        absolute: usize,
        out: &mut String,
        replay: bool,
        cache: &mut super::TextCache<'a>,
    ) -> bool {
        let Some(row) = self.history.get(absolute) else {
            return false;
        };
        let (record, edits) = match &row.data {
            Content::Packed(row) => {
                if replay {
                    return false;
                }
                row.push_text(out, &self.dictionary);
                return true;
            }
            Content::Full(data) => (data, &NO_EDITS),
            Content::Patch { base, edits } => (base.as_ref(), edits),
        };
        // A replay must reproduce every pen change, link and soft wrap.
        // Plain text export can retain text from a larger set of records.
        if replay && row.wrapped {
            return false;
        }
        if replay && !record.runs.is_empty() {
            return matches!(row.data, Content::Full(_)) && record.push_styled(out, cache);
        }
        let used = usize::from(row.used);
        if record.text.len() != used {
            let text = &record.text;
            if !row.wrapped
                && record.runs.is_empty()
                && matches!(row.data, Content::Patch { .. })
                && cache.push_patch(text, edits, out)
            {
                return true;
            }
            if !replay
                && (!record.runs.is_empty() || edits.columns[0] != u16::MAX)
                && !text.contains(CONTINUATION)
                && !record.runs.iter().any(Run::changes_text)
            {
                // Styling and links alone do not affect plain text. Patches
                // address columns, so advance through the base in UTF-8.
                let start = out.len();
                reflow::append_edited(out, text, used, Some(edits));
                if row.wrapped {
                    out.extend(std::iter::repeat_n(' ', self.cols - used));
                } else if out[start..].ends_with([' ', '\t']) {
                    out.truncate(start);
                    return false;
                }
                #[cfg(feature = "image-placeholders")]
                if out[start..].contains(super::super::super::PLACEHOLDER) {
                    out.truncate(start);
                    return false;
                }
                return true;
            }
            // A full, unstyled row already contains the output UTF-8.
            // Remove only implicit wide spacers. Explicit spacers, marks,
            // redaction and edits in column coordinates still need cells.
            if !record.runs.is_empty()
                || edits.columns[0] != u16::MAX
                || row.wrapped
                || text.ends_with([' ', '\t'])
                || !simple_text(text)
            {
                return false;
            }
            if text.contains(CONTINUATION) {
                for part in text.split(CONTINUATION) {
                    out.push_str(part);
                }
            } else {
                out.push_str(text);
            }
            return true;
        }
        // In ASCII records column offsets are byte offsets. Patches of one
        // base share its runs, so check them once per base.
        if !cache.plain_runs(&record.text, &record.runs) {
            return false;
        }
        let start = out.len();
        let mut from = 0;
        for (col, c) in edits.columns.into_iter().zip(edits.chars) {
            if col == u16::MAX {
                break;
            }
            if !c.is_ascii() {
                out.truncate(start);
                return false;
            }
            let col = usize::from(col);
            out.push_str(&record.text[from..col]);
            out.push(c);
            from = col + 1;
        }
        out.push_str(&record.text[from..]);
        if row.wrapped {
            out.extend(std::iter::repeat_n(' ', self.cols - used));
        } else if out[start..].ends_with([' ', '\t']) {
            out.truncate(start);
            return false;
        }
        true
    }

    pub(super) fn wrapped(&self, absolute: usize) -> bool {
        if let Some(row) = self.history.get(absolute) {
            return row.wrapped;
        }
        self.live[absolute - self.history.len()].wrapped
    }

    pub(super) fn line_mut(&mut self, y: usize) -> &mut [Cell] {
        self.live[y].edit()
    }
    pub(super) fn line(&self, y: usize) -> &[Cell] {
        self.live[y].view()
    }

    pub(super) fn starts_wide(&self, y: usize) -> bool {
        let row = &self.live[y];
        if let Some(Cached {
            text: LiveText::Encoded(text),
            deferred: Some(_),
            ..
        }) = &row.cached
        {
            // Column zero is wide exactly when its scalar has a spacer.
            // Avoid expanding a deferred line for the wrap padding check.
            return text.chars().nth(1) == Some(CONTINUATION);
        }
        row.width_cells()[0].flags & CellAttrs::WIDE_CHAR.bits() != 0
    }

    #[inline]
    pub(super) fn cursor_on_spacer(&self) -> bool {
        self.live[self.y].width_cells()[self.x].flags & CellAttrs::WIDE_CHAR_SPACER.bits() != 0
    }

    pub(super) fn line_has_content(&self, y: usize) -> bool {
        use super::CellRead;
        let row = &self.live[y];
        if let Some(record) = &row.cached
            && record.deferred.is_some()
            && record.text.bytes().iter().any(|&b| b != b' ')
        {
            return true;
        }
        row.view().iter().any(|cell| !cell.is_empty())
    }

    pub(super) fn shift_ascii(&mut self, n: usize, right: bool) -> bool {
        self.live[self.y].shift_ascii(self.x, n, right)
    }

    pub(super) fn shift_cells(&mut self, n: usize, right: bool, blank: Cell) {
        use super::CellRead;
        let (x, end) = (self.x, self.cols);
        let line = &mut self.live[self.y];
        line.wrapped = false;
        let row = line.edit();
        // Break both cuts before moving cells. Once the two surviving halves
        // of *different* glyphs meet they look like a valid wide pair.
        let cut = if right { end - n } else { x + n };
        for col in [x, cut] {
            if col > 0 && col < end && row[col].attrs().contains(CellAttrs::WIDE_CHAR_SPACER) {
                blank.fill_blanks(&mut row[col - 1..=col]);
            }
        }
        if row[end - 1]
            .attrs()
            .contains(CellAttrs::LEADING_WIDE_CHAR_SPACER)
        {
            row[end - 1] = blank.clone();
        }
        // A medium-sized gap can be expensive to rotate on a wide row.
        // Discard it first and move the surviving suffix once within the
        // existing allocation. Small rotations are cheap, and filling a
        // colored gap in place lets us reuse the background references.
        // The crossover was 17 cells in the 80- and 240-column probes.
        if blank.style.is_none() && n > 16 && n <= (end - x) / 3 {
            if right {
                row.truncate(end - n);
                row.splice(x..x, std::iter::repeat_n(blank, n));
            } else {
                row.drain(x..x + n);
                row.resize(end, blank);
            }
            return;
        }
        if right {
            row[x..].rotate_right(n);
            blank.fill_blanks(&mut row[x..x + n]);
        } else {
            row[x..].rotate_left(n);
            blank.fill_blanks(&mut row[end - n..]);
        }
    }

    pub(super) fn insert_ascii(&mut self, bytes: &[u8]) -> bool {
        self.live[self.y].insert_ascii(self.x, bytes)
    }

    // A resize or a previous Unicode edit can leave an ASCII line
    // stored as cells. EL gives us a short, known prefix to recover.
    // Bound the extra scan by the size of the erase itself.
    #[inline(never)]
    pub(super) fn cache_erased_line(&mut self, y: usize, start: usize) {
        let row = &mut self.live[y];
        if start > self.cols - start {
            return;
        }
        let prefix = &row.cells[..start];
        let width = (CellAttrs::WIDE_CHAR | CellAttrs::SPACERS).bits();
        if prefix.iter().any(|c| {
            !(' '..='~').contains(&c.c)
                || c.flags & width != 0
                || c.style.as_ref().is_some_and(|s| !s.combining.is_empty())
        }) {
            return;
        }
        let mut record = Record::default();
        record.write(prefix);
        row.cells[..start].fill(Cell::default());
        row.cached = Some(Cached {
            text: LiveText::Ascii(record.text.into_bytes()),
            used: start,
            runs: record.runs,
            deferred: Some(OnceCell::new()),
        });
    }

    // EL after a short log line often clears only the untouched suffix.
    // A shorter redraw can truncate deferred ASCII without creating cells.
    pub(super) fn erase_cached(&mut self, y: usize, start: usize, end: usize) -> bool {
        let row = &mut self.live[y];
        let Some(record) = &mut row.cached else {
            return false;
        };
        if start < record.used {
            if end < record.used {
                return false;
            }
            let (LiveText::Ascii(bytes), Some(view)) = (&mut record.text, &mut record.deferred)
            else {
                return false;
            };
            view.take();
            bytes.truncate(start);
            record.used = start;
            trim_runs(&mut record.runs, start);
        }
        if end == self.cols {
            row.wrapped = false;
        }
        true
    }

    pub(super) fn erase_line(&mut self, y: usize, blank: &Cell) {
        self.live[y].erase(blank);
    }

    #[inline]
    pub(super) fn print_cached(&mut self, y: usize, x: usize, bytes: &[u8], pen: &Cell) -> bool {
        debug_assert!(bytes.is_ascii());
        self.live[y].print_cached(x, bytes, pen)
    }

    /// Replacing the leading wide glyph turns its previous row's wrap
    /// padding into a real space. The previous row may be in scrollback.
    pub(super) fn repair_wrap_padding(&mut self, y: usize) -> bool {
        let pad = CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();
        let last = self.cols - 1;
        if y != 0 {
            let previous = &mut self.live[y - 1].cells[last];
            if previous.flags & pad == 0 {
                return false;
            }
            previous.flags &= !pad;
            return true;
        }

        let Some(row) = self.history.back_mut() else {
            return false;
        };
        let record = match &row.data {
            Content::Packed(_) => return false,
            Content::Full(record) => record,
            Content::Patch { base, .. } => base.as_ref(),
        };
        if !record
            .runs
            .last()
            .is_some_and(|run| usize::from(run.end) == self.cols && run.flags & pad != 0)
        {
            return false;
        }
        // Detach this one row only. Other patches may still refer to its base.
        let mut line = row.decode(self.cols, &self.dictionary);
        line.cells[last].flags &= !pad;
        row.write(&line.cells, line.wrapped);
        self.predictor = Some(line);
        true
    }

    /// The continuation on row y has moved out of the region. End the
    /// logical line even when its prefix is already in scrollback.
    pub(super) fn detach_wrap_before(&mut self, y: usize) -> bool {
        if y != 0 {
            let previous = &mut self.live[y - 1];
            let wrapped = previous.wrapped;
            previous.detach_wrap();
            return wrapped;
        }
        let Some(row) = self.history.back_mut() else {
            return false;
        };
        let wrapped = std::mem::take(&mut row.wrapped);
        if wrapped {
            self.repair_wrap_padding(0);
        }
        wrapped
    }

    pub(super) fn set_wrapped(&mut self, y: usize, wrapped: bool) {
        self.live[y].wrapped = wrapped;
    }

    #[inline]
    fn extend_prefix(&mut self, len: usize, used: u16, wrapped: bool) {
        if self.prefix.len == len && !wrapped {
            self.prefix.len += 1;
            self.prefix.width = self.prefix.width.max(usize::from(used));
        }
    }

    fn push_history(&mut self, row: Saved) {
        self.extend_prefix(self.history.len(), row.used, row.wrapped);
        self.history.push_back(row);
    }

    // Only the first too-wide or wrapped row and its successors may
    // change. Eviction can leave the width bound loose, so rescan on
    // demand when the new width is below it.
    fn history_needs_reflow(&mut self, cols: usize) -> bool {
        if self.prefix.width > cols {
            self.prefix = Prefix::default();
        }
        for row in self.history.range(self.prefix.len..) {
            if row.wrapped || usize::from(row.used) > cols {
                return true;
            }
            self.prefix.len += 1;
            self.prefix.width = self.prefix.width.max(usize::from(row.used));
        }
        false
    }

    #[inline]
    fn history_slot(&mut self) -> Saved {
        let saved = if self.history.len() == self.limit {
            self.prefix.len = self.prefix.len.saturating_sub(1);
            self.history.pop_front().unwrap_or_default()
        } else {
            Saved::default()
        };
        // Cap growth at the configured retention limit even when
        // the next geometric allocation would overshoot it.
        if self.history.len() == self.history.capacity() {
            let additional = self
                .history
                .len()
                .max(16)
                .min(self.limit - self.history.len());
            self.history.reserve_exact(additional);
        }
        saved
    }

    pub(super) fn scroll_up(
        &mut self,
        top: usize,
        bottom: usize,
        count: usize,
        blank: &Cell,
    ) -> usize {
        let bottom = bottom.min(self.rows);
        let count = count.min(bottom.saturating_sub(top));
        if count == 0 {
            return 0;
        }
        if top != 0 {
            self.live.make_contiguous()[top..bottom].rotate_left(count);
            for row in self.live.range_mut(bottom - count..bottom) {
                row.erase(blank);
            }
            return 0;
        }
        let evicted = (self.history.len() + count).saturating_sub(self.limit);
        for _ in 0..count {
            let Some(mut row) = self.live.pop_front() else {
                break;
            };
            if self.limit > 0
                && let Some(record) = &row.cached
            {
                let text = record.text.text();
                if record.used == text.len() {
                    self.save_ascii(text, &record.runs, row.wrapped);
                } else {
                    let text = text.trim_end_matches(' ');
                    let trimmed = record.text.bytes().len() - text.len();
                    self.save_encoded(text, (record.used - trimmed) as u16, row.wrapped);
                }
            } else if self.limit > 0 {
                let used = used_columns(&row.cells);
                let patch = self
                    .predictor
                    .as_ref()
                    .and_then(|base| self.history.back_mut()?.patch(base, &row, used));
                let mut saved = self.history_slot();
                if let Some(patch) = patch {
                    self.push_history(patch);
                } else if !row.wrapped && self.pack(&mut saved, &row.cells[..used]) {
                    self.push_history(saved);
                    self.predictor = None;
                } else {
                    saved.write_trimmed(&row.cells[..used], row.wrapped);
                    self.push_history(saved);
                    std::mem::swap(
                        &mut row,
                        self.predictor.get_or_insert_with(|| Line::new(self.cols)),
                    );
                }
            }
            row.erase(blank);
            if bottom == self.rows {
                self.live.push_back(row);
            } else {
                self.live.insert(bottom - 1, row);
            }
        }
        if self.offset > 0 {
            self.offset = (self.offset + count).min(self.history.len());
        }
        evicted
    }

    pub(super) fn scroll_down(&mut self, top: usize, bottom: usize, count: usize, blank: &Cell) {
        let bottom = bottom.min(self.rows);
        let count = count.min(bottom.saturating_sub(top));
        if count == 0 {
            return;
        }
        // Reverse index at the top margin can rotate the live ring
        // without moving all the rows in a full-screen viewport.
        if top == 0 && bottom == self.rows {
            self.live.rotate_right(count);
        } else {
            self.live.make_contiguous()[top..bottom].rotate_right(count);
        }
        for row in self.live.range_mut(top..top + count) {
            row.erase(blank);
        }
        // The row that used to continue the last surviving line was lost.
        // Never join it to unrelated text below the scroll region on reflow.
        self.live[bottom - 1].detach_wrap();
    }

    pub(super) fn clear_history(&mut self) -> usize {
        self.offset = 0;
        let old = self.history.len();
        self.history = VecDeque::new();
        self.prefix = Prefix::default();
        self.dictionary = glyphs::Dictionary::default();
        self.predictor = None;
        self.hydration_cache = None;
        old
    }

    pub(super) fn resize(&mut self, request: &ResizeRequest<'_>, alternate: bool) -> ResizeOutcome {
        self.predictor = None;
        let rows = usize::from(request.rows.max(1));
        let cols = usize::from(request.cols.max(1));
        let mut prompt = request
            .prompt
            .filter(|p| !alternate && p.absolute_line < self.history.len() + self.rows);
        let distance = prompt.map_or(0, |p| {
            (self.history.len() + self.y).saturating_sub(p.absolute_line)
        });
        if let Some(mark) = prompt {
            self.clear_prompt(mark);
            self.pending_wrap = false;
        }
        let mut evicted = 0;
        if rows > self.rows {
            let pull = (rows - self.rows).min(self.history.len());
            for old in self.history.drain(self.history.len() - pull..).rev() {
                self.live
                    .push_front(old.decode(self.cols, &self.dictionary));
            }
            self.prefix.len = self.prefix.len.min(self.history.len());
            self.y += pull;
            self.offset = self.offset.saturating_sub(pull);
            self.live.resize_with(rows, || Line::new(self.cols));
        } else if rows < self.rows {
            let scroll = (self.y + 1).saturating_sub(rows);
            evicted = self.scroll_up(0, self.rows, scroll, &Cell::default());
            self.y -= scroll;
            self.live.truncate(rows);
            self.live[rows - 1].detach_wrap();
        }
        self.rows = rows;
        self.predictor = None;
        self.hydration_cache = None;
        let mut relocated = None;
        if cols != self.cols {
            for line in &mut self.live {
                line.edit();
            }
            let reflow = !alternate
                && (self.history_needs_reflow(cols)
                    || prompt.map_or(self.x + usize::from(self.pending_wrap), |p| p.column) > cols
                    || self
                        .live
                        .iter()
                        .any(|r| r.wrapped || used_columns(&r.cells) > cols));
            if reflow {
                let result = self.reflow(request, prompt, distance, evicted);
                evicted += result.evicted;
                prompt = result.prompt;
                relocated = result.relocated;
            } else {
                for row in &mut self.live {
                    if alternate {
                        // This grid is cropped, not reflowed. Remove the pad
                        // while it is still at the original right margin.
                        row.detach_wrap();
                    }
                    row.cells.resize(cols, Cell::default());
                    if alternate {
                        if cols == 1 {
                            narrow(&mut row.cells[0]);
                        } else if let Some(last) = row.cells.last_mut()
                            && last.flags & CellAttrs::WIDE_CHAR.bits() != 0
                        {
                            *last = Cell::default();
                        }
                    }
                }
                if let Some(anchor) = &mut prompt {
                    anchor.column = anchor.column.min(cols - 1);
                } else if !alternate {
                    self.x += usize::from(self.pending_wrap);
                    self.pending_wrap = self.x == cols;
                }
                self.x = self.x.min(cols - 1);
            }
            self.cols = cols;
        }
        ResizeOutcome {
            evicted,
            prompt,
            relocated,
        }
    }

    fn clear_prompt(&mut self, mark: PromptAnchor) {
        let start = mark.column.min(self.cols);
        for (i, row) in self.history.iter_mut().enumerate().skip(mark.absolute_line) {
            if mark.absolute_line == i && start > 0 {
                let line = row.decode(self.cols, &self.dictionary);
                row.write(&line.cells[..start], false);
            } else {
                *row = Saved::default();
            }
        }
        for (y, row) in self
            .live
            .iter_mut()
            .enumerate()
            .skip(mark.absolute_line.saturating_sub(self.history.len()))
        {
            let col = if y + self.history.len() == mark.absolute_line {
                start
            } else {
                0
            };
            row.edit()[col..].fill(Cell::default());
            row.wrapped = false;
        }
    }
}
#[cfg(test)]
mod tests;
