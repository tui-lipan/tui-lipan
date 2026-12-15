//! Hardened, versioned binary snapshot codec for `NativeEngine` scrollback history (`TLNH` v1).
//!
//! Preserves Native's already-compressed in-memory history records (`Full`, `Packed`, and `Patch`
//! referencing shared `Rc<Record>` bases and deduplicated `Rc<Style>` tables) so attaching clients
//! avoid VT escape expansion and full VT re-parsing.
//!
//! Decoding validates the entire payload atomically into a `Send`-safe [`DecodedHistorySnapshot`]
//! so callers can decode off the UI thread and then prepend the validated rows onto a live
//! `NativeEngine` grid either atomically or in bounded slices without stalling interactive input.

use std::io::{self, Write};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use rustc_hash::FxHashMap;
use smallvec::SmallVec;
use unicode_segmentation::GraphemeCursor;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::super::super::{CellAttrs, CellColor, NamedColor};
use super::super::{Cell, Style};
use super::glyphs::{Dictionary, Packed};
use super::{CONTINUATION, Content, Edits, Grid, NO_EDITS, Record, Run, Saved};

const HISTORY_MAGIC: &[u8; 4] = b"TLNH";
const HISTORY_VERSION: u8 = 1;
const VT_HISTORY_MAGIC: &[u8; 4] = b"TLVH";
const VT_HISTORY_VERSION: u8 = 1;
const VT_HISTORY_HEADER_LEN: usize = 12;

// Explicit hard caps prevent malformed or hostile payloads from triggering excessive allocations.
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024 * 1024;
const MAX_SNAPSHOT_COLS: usize = 4096;
const MAX_STYLES: usize = 65_536;
const MAX_BASES: usize = 65_536;
const MAX_HISTORY_ROWS: usize = 250_000;
const MAX_LINK_BYTES: usize = 16 * 1024;
const MAX_COMBINING: usize = 1024;
const MAX_PACKED_COMBINING: usize = 8;
const CLUSTER_WIDTH_CONTEXT: usize = 32;
const WIDTH_FLAG_BITS: u16 = CellAttrs::WIDE_CHAR.bits()
    | CellAttrs::WIDE_CHAR_SPACER.bits()
    | CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();

// Minimum encoded byte size per table entry, checked against remaining payload bytes before
// calling `Vec::with_capacity` so a tiny wire header cannot pre-allocate large vectors.
const MIN_STYLE_ENTRY_BYTES: usize = 9;
const MIN_DICT_ENTRY_BYTES: usize = 11;
const MIN_BASE_ENTRY_BYTES: usize = 6;
const MIN_ROW_ENTRY_BYTES: usize = 3;
const MIN_RUN_ENTRY_BYTES: usize = 10;

const ROW_FULL_PLAIN: u8 = 0;
const ROW_FULL_STYLED: u8 = 1;
const ROW_PACKED: u8 = 2;
const ROW_PATCH_ASCII_SAME: u8 = 3;
const ROW_PATCH_ASCII: u8 = 4;
const ROW_PATCH_UNICODE: u8 = 5;
const ROW_WRAPPED_BIT: u8 = 0x80;

static NEXT_SNAPSHOT_ID: AtomicU64 = AtomicU64::new(1);

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

#[inline]
fn is_control_char(c: char) -> bool {
    let cp = c as u32;
    cp < 0x20 || cp == 0x7f || (0x80..=0x9f).contains(&cp)
}

/// Cells in `Record::text` and `Edits` may hold literal `'\t'` (preserved for tab copy/selection)
/// in addition to printable non-control characters. All other C0, DEL, and C1 controls are
/// rejected (`CONTINUATION` `'\0'` is handled explicitly in [`validate_record_text`]).
#[inline]
fn is_forbidden_cell_char(c: char) -> bool {
    c != '\t' && is_control_char(c)
}

#[inline]
fn is_valid_dict_char(c: char) -> bool {
    !is_control_char(c)
}

fn validate_control_free_str(s: &str, msg: &'static str) -> io::Result<()> {
    if s.chars().any(is_control_char) {
        return Err(invalid(msg));
    }
    Ok(())
}

/// Validate that a cell's base character, combining marks, and wide/narrow classification obey
/// `NativeEngine`'s printing and grapheme-clustering width invariants.
///
/// Rejects width mismatches that would cause a decoded row to render wider or narrower than the
/// grid columns (for example a CJK/emoji character without `WIDE_CHAR`, a narrow character paired
/// with `CONTINUATION`/`WIDE_CHAR`, or non-joining printable characters smuggled into `combining`).
fn validate_cell_width(c: char, combining: &[char], is_wide: bool) -> io::Result<()> {
    if c == '\t' {
        if is_wide || combining.iter().any(|m| m.width() != Some(0)) {
            return Err(invalid("invalid width or combining marks on tab cell"));
        }
        return Ok(());
    }
    if is_forbidden_cell_char(c) {
        return Err(invalid("control character in cell text"));
    }
    let base_w = if c.is_ascii() {
        1
    } else {
        match c.width() {
            Some(1) => 1,
            Some(2) => 2,
            _ => return Err(invalid("invalid base character display width")),
        }
    };
    let is_regional_indicator = matches!(c, '\u{1f1e6}'..='\u{1f1ff}');

    if combining.is_empty() {
        let ok = if is_wide {
            base_w == 2 || is_regional_indicator
        } else {
            base_w == 1
        };
        return if ok {
            Ok(())
        } else {
            Err(invalid("cell display width does not match cell flags"))
        };
    }

    // Fast path: plain combining diacritics (U+0300..=U+036F) are always zero-width and never
    // alter cell display width.
    if combining
        .iter()
        .all(|m| matches!(m, '\u{0300}'..='\u{036f}'))
    {
        let ok = if is_wide {
            base_w == 2 || is_regional_indicator
        } else {
            base_w == 1
        };
        return if ok {
            Ok(())
        } else {
            Err(invalid("cell display width does not match cell flags"))
        };
    }

    // Scalar mode (DEC 2027 off): any sequence of zero-width marks preserves `base_w`.
    let all_zero_width = combining.iter().all(|m| m.width() == Some(0));
    if all_zero_width && is_wide == (base_w == 2) {
        return Ok(());
    }

    // Mode 2027 (grapheme clustering): every non-zero-width mark must join into the same extended
    // grapheme cluster (matching `edit/cluster.rs`), and the resulting cluster width (measured
    // over `c` + up to `CLUSTER_WIDTH_CONTEXT` marks) must match `is_wide`.
    let mut buf = String::with_capacity(4 + combining.len() * 4);
    buf.push(c);
    let mut prefix_end = 0usize;
    for (idx, &m) in combining.iter().enumerate() {
        let boundary = buf.len();
        buf.push(m);
        if m.width() != Some(0)
            && GraphemeCursor::new(boundary, buf.len(), true).is_boundary(&buf, 0) != Ok(false)
        {
            return Err(invalid("non-joining character in cell combining marks"));
        }
        if idx + 1 == CLUSTER_WIDTH_CONTEXT {
            prefix_end = buf.len();
        }
    }
    let measured = if combining.len() > CLUSTER_WIDTH_CONTEXT {
        &buf[..prefix_end]
    } else {
        buf.as_str()
    };
    let cluster_wide = measured.width() >= 2 || is_regional_indicator;
    if is_wide == cluster_wide {
        Ok(())
    } else {
        Err(invalid("clustered cell width does not match cell flags"))
    }
}

/// Validate every cell in a decoded `Record` (`text` + `runs`) against `NativeEngine` invariants:
/// - exact scalar count == `used` (and `used <= cols`);
/// - no C0/DEL/C1 controls except `'\t'` and properly paired `CONTINUATION` (`'\0'`);
/// - at most one width bit (`WIDE_CHAR`, `WIDE_CHAR_SPACER`, `LEADING_WIDE_CHAR_SPACER`) per cell;
/// - every wide glyph (implicit via `CONTINUATION` or explicit via `WIDE_CHAR` + `WIDE_CHAR_SPACER`)
///   forms a valid pair within `0..used` whose lead matches [`validate_cell_width`];
/// - `LEADING_WIDE_CHAR_SPACER` only appears at `cols - 1` on a blank/tab cell with no combining marks.
fn validate_record_cells(
    text: &str,
    used: u16,
    cols: u16,
    runs: &[OwnedRun],
    styles: &[OwnedStyle],
) -> io::Result<()> {
    let used_usize = usize::from(used);
    if used > cols {
        return Err(invalid("row used columns exceed snapshot width"));
    }
    let wide_bit = CellAttrs::WIDE_CHAR.bits();
    let spacer_bit = CellAttrs::WIDE_CHAR_SPACER.bits();
    let leading_bit = CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();

    let mut run_idx = 0usize;
    let mut run_info_at = |col: usize| -> (u16, &[char]) {
        while run_idx < runs.len() && usize::from(runs[run_idx].end) <= col {
            run_idx += 1;
        }
        if let Some(run) = runs.get(run_idx)
            && usize::from(run.start) <= col
            && col < usize::from(run.end)
        {
            let combining = if run.style_id == 0 {
                &[][..]
            } else {
                styles[run.style_id as usize - 1].combining.as_slice()
            };
            (run.flags & WIDTH_FLAG_BITS, combining)
        } else {
            (0, &[][..])
        }
    };

    let mut chars = text.chars().peekable();
    let mut col = 0usize;
    while let Some(c) = chars.next() {
        if col >= used_usize {
            return Err(invalid("row text exceeds used column count"));
        }
        let (width_bits, combining) = run_info_at(col);
        if width_bits.count_ones() > 1 {
            return Err(invalid("conflicting width flags on cell"));
        }
        if c == CONTINUATION {
            return Err(invalid("invalid wide continuation placement"));
        }
        if chars.peek() == Some(&CONTINUATION) {
            // Implicit wide pair encoded by `Record::write`: non-ASCII lead + `CONTINUATION`,
            // with width flags stripped from both cells' runs.
            if c.is_ascii() || width_bits != 0 {
                return Err(invalid("invalid wide continuation lead"));
            }
            validate_cell_width(c, combining, true)?;
            let _ = chars.next();
            col += 1;
            if col >= used_usize {
                return Err(invalid("row text exceeds used column count"));
            }
            let (next_width_bits, next_combining) = run_info_at(col);
            if next_width_bits != 0 || !next_combining.is_empty() {
                return Err(invalid("invalid attributes on wide continuation spacer"));
            }
        } else if width_bits == wide_bit {
            // Explicit wide pair (e.g. ASCII keycap or tab over wide spacer): must pair with an
            // explicit `WIDE_CHAR_SPACER` blank/tab cell immediately to its right.
            validate_cell_width(c, combining, true)?;
            let Some(next_c) = chars.next() else {
                return Err(invalid("unpaired wide cell at end of row"));
            };
            col += 1;
            if col >= used_usize {
                return Err(invalid("row text exceeds used column count"));
            }
            let (next_width_bits, next_combining) = run_info_at(col);
            if (next_c != ' ' && next_c != '\t')
                || next_width_bits != spacer_bit
                || !next_combining.is_empty()
            {
                return Err(invalid("wide cell missing valid spacer"));
            }
        } else if width_bits == spacer_bit {
            return Err(invalid("unpaired wide spacer cell"));
        } else if width_bits == leading_bit {
            if col + 1 != usize::from(cols) || (c != ' ' && c != '\t') || !combining.is_empty() {
                return Err(invalid("invalid leading wide char spacer"));
            }
        } else {
            validate_cell_width(c, combining, false)?;
        }
        col += 1;
    }
    if col != used_usize {
        return Err(invalid("row text scalar count does not match used columns"));
    }
    Ok(())
}

/// Inspect a `Base` record's cell role at a sorted set of patch edit columns and validate each
/// replacement scalar against `NativeEngine`'s `Saved::patch` and display-width invariants.
fn validate_patch_edits(
    base: &OwnedRecord,
    styles: &[OwnedStyle],
    edits: &Edits,
    count: usize,
) -> io::Result<()> {
    let wide_bit = CellAttrs::WIDE_CHAR.bits();
    let spacer_bits = (CellAttrs::WIDE_CHAR_SPACER | CellAttrs::LEADING_WIDE_CHAR_SPACER).bits();

    let run_at = |col: u16| -> (u16, &[char]) {
        let idx = base.runs.partition_point(|r| r.end <= col);
        if let Some(run) = base.runs.get(idx)
            && run.start <= col
            && col < run.end
        {
            let combining = if run.style_id == 0 {
                &[][..]
            } else {
                styles[run.style_id as usize - 1].combining.as_slice()
            };
            (run.flags & WIDTH_FLAG_BITS, combining)
        } else {
            (0, &[][..])
        }
    };

    if !base.has_continuation {
        for i in 0..count {
            let col = edits.columns[i];
            let new_c = edits.chars[i];
            let (width_bits, combining) = run_at(col);
            if width_bits & spacer_bits != 0 {
                return Err(invalid("patch edit targets wide spacer"));
            }
            let is_wide = width_bits == wide_bit;
            if is_wide && new_c.is_ascii() {
                return Err(invalid("patch edit violates wide glyph pair invariant"));
            }
            validate_cell_width(new_c, combining, is_wide)?;
        }
        return Ok(());
    }

    let mut col_idx = 0usize;
    let mut edit_idx = 0usize;
    let mut chars = base.text.chars().peekable();
    while let Some(c) = chars.next() {
        let next_is_cont = chars.peek() == Some(&CONTINUATION);
        if edit_idx < count && usize::from(edits.columns[edit_idx]) == col_idx {
            let new_c = edits.chars[edit_idx];
            let (width_bits, combining) = run_at(edits.columns[edit_idx]);
            if c == CONTINUATION || width_bits & spacer_bits != 0 {
                return Err(invalid("patch edit targets wide spacer"));
            }
            let is_wide = next_is_cont || width_bits == wide_bit;
            if is_wide && new_c.is_ascii() {
                return Err(invalid("patch edit violates wide glyph pair invariant"));
            }
            validate_cell_width(new_c, combining, is_wide)?;
            edit_idx += 1;
            if edit_idx == count {
                break;
            }
        }
        col_idx += 1;
    }
    Ok(())
}

fn named_to_u8(n: NamedColor) -> u8 {
    match n {
        NamedColor::Black => 0,
        NamedColor::Red => 1,
        NamedColor::Green => 2,
        NamedColor::Yellow => 3,
        NamedColor::Blue => 4,
        NamedColor::Magenta => 5,
        NamedColor::Cyan => 6,
        NamedColor::White => 7,
        NamedColor::BrightBlack => 8,
        NamedColor::BrightRed => 9,
        NamedColor::BrightGreen => 10,
        NamedColor::BrightYellow => 11,
        NamedColor::BrightBlue => 12,
        NamedColor::BrightMagenta => 13,
        NamedColor::BrightCyan => 14,
        NamedColor::BrightWhite => 15,
        NamedColor::Foreground => 16,
        NamedColor::Background => 17,
        NamedColor::Cursor => 18,
        NamedColor::DimBlack => 19,
        NamedColor::DimRed => 20,
        NamedColor::DimGreen => 21,
        NamedColor::DimYellow => 22,
        NamedColor::DimBlue => 23,
        NamedColor::DimMagenta => 24,
        NamedColor::DimCyan => 25,
        NamedColor::DimWhite => 26,
        NamedColor::BrightForeground => 27,
        NamedColor::DimForeground => 28,
    }
}

fn u8_to_named(v: u8) -> io::Result<NamedColor> {
    Ok(match v {
        0 => NamedColor::Black,
        1 => NamedColor::Red,
        2 => NamedColor::Green,
        3 => NamedColor::Yellow,
        4 => NamedColor::Blue,
        5 => NamedColor::Magenta,
        6 => NamedColor::Cyan,
        7 => NamedColor::White,
        8 => NamedColor::BrightBlack,
        9 => NamedColor::BrightRed,
        10 => NamedColor::BrightGreen,
        11 => NamedColor::BrightYellow,
        12 => NamedColor::BrightBlue,
        13 => NamedColor::BrightMagenta,
        14 => NamedColor::BrightCyan,
        15 => NamedColor::BrightWhite,
        16 => NamedColor::Foreground,
        17 => NamedColor::Background,
        18 => NamedColor::Cursor,
        19 => NamedColor::DimBlack,
        20 => NamedColor::DimRed,
        21 => NamedColor::DimGreen,
        22 => NamedColor::DimYellow,
        23 => NamedColor::DimBlue,
        24 => NamedColor::DimMagenta,
        25 => NamedColor::DimCyan,
        26 => NamedColor::DimWhite,
        27 => NamedColor::BrightForeground,
        28 => NamedColor::DimForeground,
        _ => return Err(invalid("unknown named color")),
    })
}

fn encode_color(c: CellColor, out: &mut Vec<u8>) {
    match c {
        CellColor::Named(NamedColor::Foreground) => out.push(0),
        CellColor::Named(NamedColor::Background) => out.push(1),
        CellColor::Named(n) => {
            out.push(2);
            out.push(named_to_u8(n));
        }
        CellColor::Indexed(i) => {
            out.push(3);
            out.push(i);
        }
        CellColor::Rgb(r, g, b) => {
            out.push(4);
            out.extend_from_slice(&[r, g, b]);
        }
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.bytes.len().saturating_sub(self.pos)
    }

    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| invalid("snapshot offset overflow"))?;
        let slice = self
            .bytes
            .get(self.pos..end)
            .ok_or_else(|| invalid("truncated snapshot"))?;
        self.pos = end;
        Ok(slice)
    }

    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> io::Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn u32(&mut self) -> io::Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn color(&mut self) -> io::Result<CellColor> {
        Ok(match self.u8()? {
            0 => CellColor::FOREGROUND,
            1 => CellColor::BACKGROUND,
            2 => CellColor::Named(u8_to_named(self.u8()?)?),
            3 => CellColor::Indexed(self.u8()?),
            4 => {
                let rgb = self.take(3)?;
                CellColor::Rgb(rgb[0], rgb[1], rgb[2])
            }
            _ => return Err(invalid("unknown color tag")),
        })
    }

    fn char(&mut self) -> io::Result<char> {
        char::from_u32(self.u32()?).ok_or_else(|| invalid("invalid char scalar"))
    }
}

/// `Send`-safe owned style decoded from a `TLNH` payload.
#[derive(Clone, Debug)]
struct OwnedStyle {
    fg: CellColor,
    bg: CellColor,
    underline: Option<CellColor>,
    link: Option<String>,
    combining: SmallVec<[char; 4]>,
}

impl OwnedStyle {
    fn to_rc(&self) -> Rc<Style> {
        Rc::new(Style {
            fg: self.fg,
            bg: self.bg,
            underline: self.underline,
            link: self.link.as_deref().map(Rc::<str>::from),
            combining: self.combining.clone(),
        })
    }
}

#[derive(Clone, Copy, Debug)]
struct OwnedRun {
    style_id: u32,
    start: u16,
    end: u16,
    flags: u16,
}

#[derive(Clone, Debug)]
struct OwnedRecord {
    text: String,
    runs: Vec<OwnedRun>,
    used: u16,
    has_continuation: bool,
    pure_narrow_ascii_patchable: bool,
}

impl OwnedRecord {
    fn to_record(&self, styles: &[Rc<Style>]) -> Record {
        Record {
            text: self.text.clone(),
            runs: self
                .runs
                .iter()
                .map(|r| Run {
                    style: if r.style_id == 0 {
                        None
                    } else {
                        Some(Rc::clone(&styles[r.style_id as usize - 1]))
                    },
                    start: r.start,
                    end: r.end,
                    flags: r.flags,
                })
                .collect(),
        }
    }

    fn into_record(self, styles: &[Rc<Style>]) -> Record {
        Record {
            text: self.text,
            runs: self
                .runs
                .into_iter()
                .map(|r| Run {
                    style: if r.style_id == 0 {
                        None
                    } else {
                        Some(Rc::clone(&styles[r.style_id as usize - 1]))
                    },
                    start: r.start,
                    end: r.end,
                    flags: r.flags,
                })
                .collect(),
        }
    }
}

#[derive(Clone, Debug)]
struct OwnedGlyph {
    c: char,
    flags: u16,
    style_id: u32,
}

impl OwnedGlyph {
    fn to_cell(&self, styles: &[Rc<Style>]) -> Cell {
        Cell {
            c: self.c,
            flags: self.flags,
            style: if self.style_id == 0 {
                None
            } else {
                Some(Rc::clone(&styles[self.style_id as usize - 1]))
            },
        }
    }
}

#[derive(Debug)]
enum OwnedRowData {
    Full(OwnedRecord),
    Packed(Vec<u8>),
    Patch { base_idx: u32, edits: Edits },
}

#[derive(Debug)]
struct OwnedRow {
    data: OwnedRowData,
    used: u16,
    wrapped: bool,
}

impl OwnedRow {
    fn work_units(&self) -> usize {
        match &self.data {
            OwnedRowData::Full(rec) => 1 + rec.runs.len() / 8,
            OwnedRowData::Packed(_) | OwnedRowData::Patch { .. } => 1,
        }
    }
}

/// A validated, `Send`-safe binary history snapshot ready to prepend onto a `NativeEngine` grid.
#[derive(Debug)]
pub(in crate::widgets::terminal::screen) struct DecodedHistorySnapshot {
    id: u64,
    cols: u16,
    styles: Vec<OwnedStyle>,
    dict: Vec<Option<OwnedGlyph>>,
    bases: Vec<OwnedRecord>,
    rows: Vec<OwnedRow>,
}

// Compile-time guarantee that decoded history snapshots can move across threads for off-UI-thread
// decoding.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<DecodedHistorySnapshot>();
};

impl DecodedHistorySnapshot {
    /// Decode and fully validate a `TLNH` v1 or `TLVH` v1 history snapshot payload.
    ///
    /// Performs all bounds, allocation-cap, UTF-8, control-character, column-width, wide-spacer,
    /// dictionary, run, and patch checks atomically before returning.
    pub(in crate::widgets::terminal::screen) fn decode(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > MAX_SNAPSHOT_BYTES {
            return Err(invalid("snapshot exceeds maximum size"));
        }
        let mut cur = Cursor::new(bytes);
        let magic = cur.take(4)?;
        if magic == VT_HISTORY_MAGIC {
            return Self::decode_tlvh(&mut cur);
        }
        if magic != HISTORY_MAGIC {
            return Err(invalid("bad TLNH magic"));
        }
        let version = cur.u8()?;
        if version != HISTORY_VERSION {
            return Err(invalid("unsupported TLNH version"));
        }
        let _flags = cur.u8()?;
        let cols = cur.u16()?;
        if cols == 0 || usize::from(cols) > MAX_SNAPSHOT_COLS {
            return Err(invalid("invalid snapshot column width"));
        }
        let row_count = cur.u32()? as usize;
        if row_count > MAX_HISTORY_ROWS {
            return Err(invalid("too many history rows in snapshot"));
        }

        let styles = decode_style_table(&mut cur)?;
        let dict = decode_dictionary(&mut cur, &styles)?;
        let bases = decode_bases(&mut cur, &styles, cols)?;

        if row_count > cur.remaining() / MIN_ROW_ENTRY_BYTES {
            return Err(invalid("truncated history row table"));
        }
        let mut rows = Vec::with_capacity(row_count);
        let mut last_base: Option<u32> = None;
        for _ in 0..row_count {
            let row = decode_row(&mut cur, &styles, &dict, &bases, cols, &mut last_base)?;
            rows.push(row);
        }
        if cur.remaining() != 0 {
            return Err(invalid("trailing bytes in history snapshot"));
        }

        Ok(Self {
            id: NEXT_SNAPSHOT_ID.fetch_add(1, Ordering::Relaxed),
            cols,
            styles,
            dict,
            bases,
            rows,
        })
    }

    /// Decode a `TLVH` v1 VT-encoded scrollback history payload into a `Send`-safe snapshot by
    /// replaying into a fresh 1-row `NativeEngine` off the UI thread.
    fn decode_tlvh(cur: &mut Cursor<'_>) -> io::Result<Self> {
        use super::super::super::{
            AnchorKind, CursorAnchor, EngineAnchor, EngineConfig, EngineCursorShape,
            EngineCursorStyle, EngineObserver, GridStep, ModeFlags, TerminalEngine,
        };
        use super::super::NativeEngine;

        struct NoAnchor;
        impl EngineAnchor for NoAnchor {
            fn kind(&self) -> AnchorKind {
                AnchorKind::Order
            }
        }
        struct NoObserver;
        impl EngineObserver for NoObserver {
            type Anchor = NoAnchor;
            fn respond(&mut self, _: Vec<u8>) {}
            fn grid_step(&mut self, _: GridStep) {}
            fn osc(&mut self, _: &[&[u8]]) {}
            fn xtversion_query(&mut self) {}
            fn pointer_reset(&mut self) {}
            fn alternate_screen(&mut self, _: bool) {}
            fn ordered_reply(&mut self, _: Vec<u8>) {}
            fn wants_anchor(&self) -> bool {
                false
            }
            fn take_anchor(&mut self) -> Option<Self::Anchor> {
                None
            }
            fn anchor(&mut self, _: Self::Anchor, _: Option<CursorAnchor>) {}
        }

        let version = cur.u8()?;
        if version != VT_HISTORY_VERSION {
            return Err(invalid("unsupported TLVH version"));
        }
        let flags = cur.u8()?;
        if flags != 0 {
            return Err(invalid("unsupported TLVH flags"));
        }
        let cols = cur.u16()?;
        if cols == 0 || usize::from(cols) > MAX_SNAPSHOT_COLS {
            return Err(invalid("invalid snapshot column width"));
        }
        let row_count = cur.u32()? as usize;
        if row_count > MAX_HISTORY_ROWS {
            return Err(invalid("too many history rows in snapshot"));
        }
        let vt_bytes = cur.take(cur.remaining())?;
        if row_count == 0 {
            if !vt_bytes.is_empty() {
                return Err(invalid("trailing bytes in empty TLVH snapshot"));
            }
            return Ok(Self {
                id: NEXT_SNAPSHOT_ID.fetch_add(1, Ordering::Relaxed),
                cols,
                styles: Vec::new(),
                dict: Vec::new(),
                bases: Vec::new(),
                rows: Vec::new(),
            });
        }
        if vt_bytes.len() < row_count {
            return Err(invalid("truncated TLVH payload"));
        }
        // `vte` can print DEL (0x7f) into cells; reject it upfront so hostile TLVH payloads can
        // never leak control characters into decoded history.
        if memchr::memchr(0x7f, vt_bytes).is_some() {
            return Err(invalid("DEL byte in TLVH payload"));
        }

        // Capacity `row_count + 1` detects any hostile payload that produces extra scrollback rows
        // without silent eviction.
        let mut engine = NativeEngine::new(EngineConfig {
            rows: 1,
            cols,
            scrollback: row_count.saturating_add(1),
            default_cursor_style: EngineCursorStyle {
                shape: EngineCursorShape::Block,
                blinking: false,
            },
        });
        engine.feed(vt_bytes, &mut NoObserver);
        if engine.modes().contains(ModeFlags::ALT_SCREEN) || engine.sync_pending() {
            return Err(invalid("TLVH payload left engine in alt screen or sync"));
        }
        let grid = engine.into_primary_grid();
        if grid.cols != usize::from(cols) || grid.history.len() != row_count {
            return Err(invalid("TLVH row count or width mismatch"));
        }
        Self::from_grid(cols, grid)
    }

    fn from_grid(cols: u16, mut grid: Grid) -> io::Result<Self> {
        let mut style_map: FxHashMap<usize, u32> = FxHashMap::default();
        let mut styles: Vec<OwnedStyle> = Vec::new();
        let mut intern_style = |style: &Option<Rc<Style>>| -> io::Result<u32> {
            let Some(rc) = style else {
                return Ok(0);
            };
            let key = Rc::as_ptr(rc) as usize;
            if let Some(&id) = style_map.get(&key) {
                return Ok(id);
            }
            if styles.len() >= MAX_STYLES {
                return Err(invalid("TLVH style count exceeds cap"));
            }
            let id = (styles.len() + 1) as u32;
            style_map.insert(key, id);
            styles.push(OwnedStyle {
                fg: rc.fg,
                bg: rc.bg,
                underline: rc.underline,
                link: rc.link.as_deref().map(str::to_owned),
                combining: rc.combining.clone(),
            });
            Ok(id)
        };

        let mut dict: Vec<Option<OwnedGlyph>> = Vec::new();
        for (slot, cell) in grid.dictionary.entries() {
            let idx = usize::from(slot);
            if dict.len() <= idx {
                dict.resize(idx + 1, None);
            }
            let style_id = intern_style(&cell.style)?;
            dict[idx] = Some(OwnedGlyph {
                c: cell.c,
                flags: cell.flags,
                style_id,
            });
        }

        let mut base_map: FxHashMap<usize, u32> = FxHashMap::default();
        let mut bases: Vec<OwnedRecord> = Vec::new();
        let mut rows = Vec::with_capacity(grid.history.len());
        for saved in grid.history.drain(..) {
            let used = saved.used;
            let wrapped = saved.wrapped;
            let data = match saved.data {
                Content::Full(rec) => {
                    let mut runs = Vec::with_capacity(rec.runs.len());
                    for r in rec.runs {
                        runs.push(OwnedRun {
                            style_id: intern_style(&r.style)?,
                            start: r.start,
                            end: r.end,
                            flags: r.flags,
                        });
                    }
                    OwnedRowData::Full(OwnedRecord {
                        text: rec.text,
                        runs,
                        used,
                        has_continuation: false,
                        pure_narrow_ascii_patchable: false,
                    })
                }
                Content::Packed(packed) => OwnedRowData::Packed(packed.codes().to_vec()),
                Content::Patch { base, edits } => {
                    let key = Rc::as_ptr(&base) as usize;
                    let base_idx = if let Some(&idx) = base_map.get(&key) {
                        idx
                    } else {
                        if bases.len() >= MAX_BASES {
                            return Err(invalid("TLVH base count exceeds cap"));
                        }
                        let idx = bases.len() as u32;
                        base_map.insert(key, idx);
                        let mut runs = Vec::with_capacity(base.runs.len());
                        for r in &base.runs {
                            runs.push(OwnedRun {
                                style_id: intern_style(&r.style)?,
                                start: r.start,
                                end: r.end,
                                flags: r.flags,
                            });
                        }
                        bases.push(OwnedRecord {
                            text: base.text.clone(),
                            runs,
                            used,
                            has_continuation: false,
                            pure_narrow_ascii_patchable: false,
                        });
                        idx
                    };
                    OwnedRowData::Patch { base_idx, edits }
                }
            };
            rows.push(OwnedRow {
                data,
                used,
                wrapped,
            });
        }

        Ok(Self {
            id: NEXT_SNAPSHOT_ID.fetch_add(1, Ordering::Relaxed),
            cols,
            styles,
            dict,
            bases,
            rows,
        })
    }

    pub(in crate::widgets::terminal::screen) fn remaining_rows(&self) -> usize {
        self.rows.len()
    }

    pub(in crate::widgets::terminal::screen) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// Materialized `Rc` tables cached on `Grid` across incremental hydration steps of one snapshot.
pub(super) struct HydrationCache {
    snapshot_id: u64,
    styles: Vec<Rc<Style>>,
    bases: Vec<Rc<Record>>,
    /// Maps incoming dictionary slot (`0..128`) -> target grid code (`128..256`), or `None` if a
    /// slot collided on a non-empty grid dictionary and must decode via `source_dict`.
    dict_remap: Option<[Option<u8>; 128]>,
    source_dict: Option<Dictionary>,
}

struct StyleInterner<'a> {
    by_ptr: FxHashMap<usize, u32>,
    by_val: FxHashMap<&'a Style, u32>,
    list: Vec<&'a Style>,
}

impl<'a> StyleInterner<'a> {
    fn new() -> Self {
        Self {
            by_ptr: FxHashMap::default(),
            by_val: FxHashMap::default(),
            list: Vec::new(),
        }
    }

    fn intern(&mut self, style: &'a Option<Rc<Style>>) -> Option<u32> {
        let Some(rc) = style else {
            return Some(0);
        };
        let ptr_key = Rc::as_ptr(rc) as usize;
        if let Some(&id) = self.by_ptr.get(&ptr_key) {
            return Some(id);
        }
        let val = rc.as_ref();
        if let Some(&id) = self.by_val.get(val) {
            self.by_ptr.insert(ptr_key, id);
            return Some(id);
        }
        if self.list.len() >= MAX_STYLES {
            return None;
        }
        let id = (self.list.len() + 1) as u32;
        self.list.push(val);
        self.by_val.insert(val, id);
        self.by_ptr.insert(ptr_key, id);
        Some(id)
    }

    fn encode_table(&self, out: &mut Vec<u8>) -> bool {
        out.extend_from_slice(&(self.list.len() as u32).to_le_bytes());
        for s in &self.list {
            encode_color(s.fg, out);
            encode_color(s.bg, out);
            match s.underline {
                None => out.push(0),
                Some(c) => {
                    out.push(1);
                    encode_color(c, out);
                }
            }
            match &s.link {
                None => out.extend_from_slice(&0u32.to_le_bytes()),
                Some(link) => {
                    let b = link.as_bytes();
                    if b.len() > MAX_LINK_BYTES || link.chars().any(is_control_char) {
                        return false;
                    }
                    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
                    out.extend_from_slice(b);
                }
            }
            if s.combining.len() > MAX_COMBINING {
                return false;
            }
            out.extend_from_slice(&(s.combining.len() as u16).to_le_bytes());
            for &c in &s.combining {
                out.extend_from_slice(&(c as u32).to_le_bytes());
            }
        }
        true
    }
}

fn decode_style_table(cur: &mut Cursor<'_>) -> io::Result<Vec<OwnedStyle>> {
    let count = cur.u32()? as usize;
    if count > MAX_STYLES || count > cur.remaining() / MIN_STYLE_ENTRY_BYTES {
        return Err(invalid("invalid style table count"));
    }
    let mut styles = Vec::with_capacity(count);
    for _ in 0..count {
        let fg = cur.color()?;
        let bg = cur.color()?;
        let underline = match cur.u8()? {
            0 => None,
            1 => Some(cur.color()?),
            _ => return Err(invalid("bad underline tag")),
        };
        let link_len = cur.u32()? as usize;
        if link_len > MAX_LINK_BYTES {
            return Err(invalid("link too long in snapshot"));
        }
        let link = if link_len == 0 {
            None
        } else {
            let s =
                std::str::from_utf8(cur.take(link_len)?).map_err(|_| invalid("bad link utf8"))?;
            validate_control_free_str(s, "control character in hyperlink")?;
            Some(s.to_string())
        };
        let comb_len = cur.u16()? as usize;
        if comb_len > MAX_COMBINING || comb_len > cur.remaining() / 4 {
            return Err(invalid("invalid combining mark count"));
        }
        let mut combining = SmallVec::with_capacity(comb_len);
        for _ in 0..comb_len {
            let c = cur.char()?;
            if is_control_char(c) {
                return Err(invalid("control character in combining marks"));
            }
            combining.push(c);
        }
        styles.push(OwnedStyle {
            fg,
            bg,
            underline,
            link,
            combining,
        });
    }
    Ok(styles)
}

fn decode_dictionary(
    cur: &mut Cursor<'_>,
    styles: &[OwnedStyle],
) -> io::Result<Vec<Option<OwnedGlyph>>> {
    let dict_count = usize::from(cur.u8()?);
    if dict_count > 128 || dict_count > cur.remaining() / MIN_DICT_ENTRY_BYTES {
        return Err(invalid("invalid dictionary entry count"));
    }
    if dict_count == 0 {
        return Ok(Vec::new());
    }
    let wide_bit = CellAttrs::WIDE_CHAR.bits();
    let mut slots: Vec<Option<OwnedGlyph>> = vec![None; 128];
    for _ in 0..dict_count {
        let slot = cur.u8()?;
        if slot >= 128 {
            return Err(invalid("dictionary slot out of range"));
        }
        if slots[usize::from(slot)].is_some() {
            return Err(invalid("duplicate dictionary slot"));
        }
        let c = cur.char()?;
        if !is_valid_dict_char(c) || c >= '\u{100000}' {
            return Err(invalid("invalid dictionary glyph char"));
        }
        let flags = cur.u16()?;
        if flags != 0 && flags != wide_bit {
            return Err(invalid("invalid dictionary glyph flags"));
        }
        let style_id = cur.u32()?;
        let combining: &[char] = if style_id != 0 {
            let style = styles
                .get(style_id as usize - 1)
                .ok_or_else(|| invalid("dictionary style_id out of range"))?;
            // Match `Grid::pack` invariants for packed glyph styles.
            if style.link.is_some()
                || style.combining.is_empty()
                || style.combining.len() > MAX_PACKED_COMBINING
                || style.fg != CellColor::FOREGROUND
                || style.bg != CellColor::BACKGROUND
                || style.underline.is_some()
            {
                return Err(invalid("invalid style on dictionary glyph"));
            }
            style.combining.as_slice()
        } else {
            &[]
        };
        validate_cell_width(c, combining, flags == wide_bit)?;
        slots[usize::from(slot)] = Some(OwnedGlyph { c, flags, style_id });
    }
    Ok(slots)
}

fn encode_record<'a>(rec: &'a Record, interner: &mut StyleInterner<'a>, out: &mut Vec<u8>) -> bool {
    let text = rec.text.as_bytes();
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(text);
    out.extend_from_slice(&(rec.runs.len() as u16).to_le_bytes());
    for run in &rec.runs {
        // TLNH v1 reserves bit 15. Fall back to the VT replay that
        // carries DECSCA instead of producing an incompatible snapshot.
        if run.flags & CellAttrs::PROTECTED.bits() != 0 {
            return false;
        }
        out.extend_from_slice(&run.start.to_le_bytes());
        out.extend_from_slice(&run.end.to_le_bytes());
        out.extend_from_slice(&run.flags.to_le_bytes());
        let Some(style_id) = interner.intern(&run.style) else {
            return false;
        };
        out.extend_from_slice(&style_id.to_le_bytes());
    }
    true
}

fn decode_runs(
    cur: &mut Cursor<'_>,
    styles: &[OwnedStyle],
    used: u16,
    cols: u16,
) -> io::Result<(Vec<OwnedRun>, bool)> {
    let run_count = usize::from(cur.u16()?);
    if run_count > usize::from(used) || run_count > cur.remaining() / MIN_RUN_ENTRY_BYTES {
        return Err(invalid("invalid style run count"));
    }
    let valid_bits = CellAttrs::from_bits_truncate(u16::MAX).bits() & !CellAttrs::PROTECTED.bits();
    let wide_bit = CellAttrs::WIDE_CHAR.bits();
    let mut runs = Vec::with_capacity(run_count);
    let mut prev_end = 0u16;
    let mut has_width_or_combining = false;
    for _ in 0..run_count {
        let start = cur.u16()?;
        let end = cur.u16()?;
        let flags = cur.u16()?;
        let style_id = cur.u32()?;
        if start >= end || end > used || start < prev_end {
            return Err(invalid("invalid or overlapping style run bounds"));
        }
        if flags & !valid_bits != 0 {
            return Err(invalid("unknown cell attribute bits in run"));
        }
        if flags & wide_bit != 0 && end >= cols {
            return Err(invalid("wide attribute at final column"));
        }
        let has_combining = if style_id != 0 {
            let style = styles
                .get(style_id as usize - 1)
                .ok_or_else(|| invalid("run style_id out of range"))?;
            !style.combining.is_empty()
        } else {
            false
        };
        if flags & WIDTH_FLAG_BITS != 0 || has_combining {
            has_width_or_combining = true;
        }
        prev_end = end;
        runs.push(OwnedRun {
            style_id,
            start,
            end,
            flags,
        });
    }
    Ok((runs, has_width_or_combining))
}

/// Fast-path validator for already-UTF-8-validated rows consisting solely of printable ASCII and
/// single-column 2-byte UTF-8 letters (matching `bulk::narrow_letters`), where every scalar has
/// display width 1, is non-control, and cannot be `CONTINUATION`.
#[inline]
fn is_narrow_utf8_exact(text: &str, used: u16) -> bool {
    let mut valid = true;
    let mut chars = 0usize;
    for &b in text.as_bytes() {
        valid &= matches!(b, b' '..=b'~' | 0x80..=0xbf | 0xc3..=0xcb | 0xce..=0xd1);
        chars += usize::from((b & 0xc0) != 0x80);
    }
    valid && chars == usize::from(used)
}

fn decode_record(
    cur: &mut Cursor<'_>,
    styles: &[OwnedStyle],
    used: Option<u16>,
    cols: u16,
    has_runs: bool,
) -> io::Result<OwnedRecord> {
    let text_len = cur.u32()? as usize;
    let max_text_bytes = usize::from(cols).saturating_mul(4);
    if text_len > max_text_bytes {
        return Err(invalid("row text byte length exceeds snapshot width"));
    }
    let text = std::str::from_utf8(cur.take(text_len)?)
        .map_err(|_| invalid("bad row text utf8"))?
        .to_string();
    let actual_used = match used {
        Some(u) => u,
        None => {
            let chars = text.chars().count();
            if chars > usize::from(cols) {
                return Err(invalid("base record exceeds snapshot width"));
            }
            chars as u16
        }
    };
    if actual_used > cols {
        return Err(invalid("row used columns exceed snapshot width"));
    }
    let (runs, has_width_or_combining) = if has_runs {
        decode_runs(cur, styles, actual_used, cols)?
    } else {
        (Vec::new(), false)
    };
    let is_ascii_exact = text.len() == usize::from(actual_used) && text.is_ascii();
    let has_continuation = if is_ascii_exact && !has_width_or_combining {
        if !text.bytes().all(|b| b == b'\t' || matches!(b, b' '..=b'~')) {
            return Err(invalid("control character in cell text"));
        }
        false
    } else if !has_width_or_combining && is_narrow_utf8_exact(&text, actual_used) {
        false
    } else {
        validate_record_cells(&text, actual_used, cols, &runs, styles)?;
        text.contains(CONTINUATION)
    };
    Ok(OwnedRecord {
        text,
        runs,
        used: actual_used,
        has_continuation,
        pure_narrow_ascii_patchable: !has_continuation && !has_width_or_combining,
    })
}

fn decode_bases(
    cur: &mut Cursor<'_>,
    styles: &[OwnedStyle],
    cols: u16,
) -> io::Result<Vec<OwnedRecord>> {
    let base_count = cur.u32()? as usize;
    if base_count > MAX_BASES || base_count > cur.remaining() / MIN_BASE_ENTRY_BYTES {
        return Err(invalid("invalid base record count"));
    }
    let mut bases = Vec::with_capacity(base_count);
    for _ in 0..base_count {
        bases.push(decode_record(cur, styles, None, cols, true)?);
    }
    Ok(bases)
}

fn decode_row(
    cur: &mut Cursor<'_>,
    styles: &[OwnedStyle],
    dict: &[Option<OwnedGlyph>],
    bases: &[OwnedRecord],
    cols: u16,
    last_base: &mut Option<u32>,
) -> io::Result<OwnedRow> {
    let tag_byte = cur.u8()?;
    let wrapped = tag_byte & ROW_WRAPPED_BIT != 0;
    let tag = tag_byte & !ROW_WRAPPED_BIT;
    let used = cur.u16()?;
    if used > cols {
        return Err(invalid("row used columns exceed snapshot width"));
    }
    let data = match tag {
        ROW_FULL_PLAIN => OwnedRowData::Full(decode_record(cur, styles, Some(used), cols, false)?),
        ROW_FULL_STYLED => OwnedRowData::Full(decode_record(cur, styles, Some(used), cols, true)?),
        ROW_PACKED => {
            if wrapped {
                return Err(invalid("packed row cannot be wrapped"));
            }
            let len = usize::from(cur.u16()?);
            if len > usize::from(used) {
                return Err(invalid("packed row code count exceeds used columns"));
            }
            let codes = cur.take(len)?;
            let wide_bit = CellAttrs::WIDE_CHAR.bits();
            let mut decoded_cols = 0usize;
            for &code in codes {
                if code < 128 {
                    if !matches!(code, b' '..=b'~') {
                        return Err(invalid("non-printable ASCII byte in packed row"));
                    }
                    decoded_cols += 1;
                } else {
                    let glyph = dict
                        .get(usize::from(code - 128))
                        .and_then(Option::as_ref)
                        .ok_or_else(|| invalid("packed row references missing dictionary slot"))?;
                    decoded_cols += if glyph.flags == wide_bit { 2 } else { 1 };
                }
                if decoded_cols > usize::from(used) {
                    return Err(invalid("packed row decoded width exceeds used columns"));
                }
            }
            if decoded_cols != usize::from(used) {
                return Err(invalid(
                    "packed row decoded width does not match used columns",
                ));
            }
            OwnedRowData::Packed(codes.to_vec())
        }
        ROW_PATCH_ASCII_SAME | ROW_PATCH_ASCII | ROW_PATCH_UNICODE => {
            let base_idx = if tag == ROW_PATCH_ASCII_SAME {
                last_base.ok_or_else(|| invalid("same-base patch without prior base"))?
            } else {
                let idx = cur.u32()?;
                *last_base = Some(idx);
                idx
            };
            let base = bases
                .get(base_idx as usize)
                .ok_or_else(|| invalid("patch base_idx out of range"))?;
            if base.used != used {
                return Err(invalid("patch used columns do not match base record"));
            }
            let count = usize::from(cur.u8()?);
            if count > 6 {
                return Err(invalid("patch edit count exceeds inline limit"));
            }
            let mut edits = NO_EDITS;
            let mut prev_col: Option<u16> = None;
            for i in 0..count {
                let col = cur.u16()?;
                if col >= used {
                    return Err(invalid("patch edit column out of bounds"));
                }
                if let Some(prev) = prev_col
                    && col <= prev
                {
                    return Err(invalid("patch edit columns must be strictly ascending"));
                }
                prev_col = Some(col);
                let ch = if tag == ROW_PATCH_UNICODE {
                    let c = cur.char()?;
                    if is_forbidden_cell_char(c) {
                        return Err(invalid("control character in patch edit"));
                    }
                    c
                } else {
                    let b = cur.u8()?;
                    if b != b'\t' && !matches!(b, b' '..=b'~') {
                        return Err(invalid("non-printable ASCII byte in patch edit"));
                    }
                    char::from(b)
                };
                edits.columns[i] = col;
                edits.chars[i] = ch;
            }
            // Match `Saved::patch` and cell-width invariants: never edit a spacer, never replace a
            // wide lead with an ASCII scalar, and keep every edited cell's display width valid.
            if count > 0 && (tag == ROW_PATCH_UNICODE || !base.pure_narrow_ascii_patchable) {
                validate_patch_edits(base, styles, &edits, count)?;
            }
            OwnedRowData::Patch { base_idx, edits }
        }
        _ => return Err(invalid("unknown history row tag")),
    };
    Ok(OwnedRow {
        data,
        used,
        wrapped,
    })
}

fn build_source_dictionary(dict: &[Option<OwnedGlyph>], styles: &[Rc<Style>]) -> Dictionary {
    let mut out = Dictionary::default();
    for (slot, entry) in dict.iter().enumerate() {
        if let Some(glyph) = entry {
            out.insert_slot(slot as u8, glyph.to_cell(styles));
        }
    }
    out
}

/// Bounded in-memory sink that aborts immediately with `ErrorKind::WriteZero` once output would
/// exceed `limit`, avoiding full VT serialization when binary `TLNH` is already much smaller.
pub(in super::super) struct BoundedVecWriter {
    buf: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl BoundedVecWriter {
    fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            limit,
            exceeded: false,
        }
    }
}

impl Write for BoundedVecWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.buf.len().saturating_add(bytes.len()) > self.limit {
            self.exceeded = true;
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "snapshot writer limit exceeded",
            ));
        }
        self.buf.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Grid {
    /// Export the entire scrollback history ring, choosing per pane between binary `TLNH` v1 and
    /// plain VT history (`TLVH` v1) by encoded size: `TLNH` is emitted only when it is more than
    /// 10% smaller than plain VT history (`tlnh_bytes * 10 < vt_bytes * 9`), avoiding wire bloat
    /// on non-repetitive Latin/CJK while preserving `TLNH` wins on dense, styled, wide, and emoji
    /// scrollback.
    ///
    /// Returns `Ok(false)` without writing to `writer` if the grid exceeds the snapshot format's
    /// safety bounds (so callers can fall back to full VT replay cleanly).
    pub(in super::super) fn write_history_snapshot_with_vt<W: Write>(
        &self,
        write_vt: impl FnOnce(&mut BoundedVecWriter) -> io::Result<()>,
        writer: &mut W,
    ) -> io::Result<bool> {
        if self.cols == 0 || self.cols > MAX_SNAPSHOT_COLS || self.history.len() > MAX_HISTORY_ROWS
        {
            return Ok(false);
        }
        if self.history.is_empty() {
            return self.write_tlnh_snapshot(writer);
        }

        // Fast path: plain unstyled `Content::Full` rows are always strictly larger in `TLNH`
        // (7-byte row header + NUL wide-continuation markers) than in plain VT (`TLVH`). When
        // there are no styled or patch rows and at most a handful of initial packed rows (e.g.
        // non-repetitive Latin/Han), skip `TLNH` encoding entirely and emit `TLVH` in one pass.
        let mut has_styled_or_patch = false;
        let mut packed_rows = 0usize;
        for saved in &self.history {
            match &saved.data {
                Content::Full(rec) if rec.runs.is_empty() => {}
                Content::Packed(_) => packed_rows += 1,
                Content::Full(_) | Content::Patch { .. } => {
                    has_styled_or_patch = true;
                    break;
                }
            }
        }
        if !has_styled_or_patch && packed_rows <= 8 && self.history.len() > packed_rows * 10 {
            let mut vt_sink = BoundedVecWriter::new(MAX_SNAPSHOT_BYTES);
            self.write_tlvh_header(&mut vt_sink)?;
            match write_vt(&mut vt_sink) {
                Ok(()) if memchr::memchr(0x7f, &vt_sink.buf[VT_HISTORY_HEADER_LEN..]).is_none() => {
                    writer.write_all(&vt_sink.buf)?;
                    return Ok(true);
                }
                Ok(()) => return Ok(false),
                Err(_) if vt_sink.exceeded => return Ok(false),
                Err(err) => return Err(err),
            }
        }

        // Otherwise encode `TLNH` first (enforcing all style/base/size safety caps), then race
        // plain VT history (`TLVH`) against a strict size cap (`tlnh_len * 10 / 9`). For
        // dense/wide/emoji scrollback, `TLVH` aborts after a few hundred rows (<0.2 ms) and `TLNH`
        // wins; if `TLVH` fits within the cap and contains no DEL bytes, emit `TLVH`.
        let mut tlnh_buf = Vec::new();
        if !self.write_tlnh_snapshot(&mut tlnh_buf)? {
            return Ok(false);
        }
        let vt_limit = tlnh_buf
            .len()
            .saturating_mul(10)
            .saturating_div(9)
            .min(MAX_SNAPSHOT_BYTES);

        if vt_limit >= VT_HISTORY_HEADER_LEN {
            let mut vt_sink = BoundedVecWriter::new(vt_limit);
            self.write_tlvh_header(&mut vt_sink)?;
            match write_vt(&mut vt_sink) {
                Ok(()) if memchr::memchr(0x7f, &vt_sink.buf[VT_HISTORY_HEADER_LEN..]).is_none() => {
                    writer.write_all(&vt_sink.buf)?;
                    return Ok(true);
                }
                Ok(()) => {}
                Err(_) if vt_sink.exceeded => {}
                Err(err) => return Err(err),
            }
        }

        writer.write_all(&tlnh_buf)?;
        Ok(true)
    }

    fn write_tlvh_header(&self, sink: &mut BoundedVecWriter) -> io::Result<()> {
        let mut header = [0u8; VT_HISTORY_HEADER_LEN];
        header[0..4].copy_from_slice(VT_HISTORY_MAGIC);
        header[4] = VT_HISTORY_VERSION;
        header[5] = 0; // reserved flags
        header[6..8].copy_from_slice(&(self.cols as u16).to_le_bytes());
        header[8..12].copy_from_slice(&(self.history.len() as u32).to_le_bytes());
        sink.write_all(&header)
    }

    /// Export the entire scrollback history ring in compact binary `TLNH` v1 format.
    ///
    /// Returns `Ok(false)` without writing to `writer` if the grid exceeds the binary format's
    /// safety bounds (so callers can fall back to VT replay cleanly).
    fn write_tlnh_snapshot<W: Write>(&self, writer: &mut W) -> io::Result<bool> {
        if self.cols == 0 || self.cols > MAX_SNAPSHOT_COLS || self.history.len() > MAX_HISTORY_ROWS
        {
            return Ok(false);
        }

        let mut interner = StyleInterner::new();
        let mut base_map: FxHashMap<usize, u32> = FxHashMap::default();
        let mut bases: Vec<&Record> = Vec::new();
        for saved in &self.history {
            if let Content::Patch { base, .. } = &saved.data {
                let key = Rc::as_ptr(base) as usize;
                if let std::collections::hash_map::Entry::Vacant(slot) = base_map.entry(key) {
                    if bases.len() >= MAX_BASES {
                        return Ok(false);
                    }
                    let id = bases.len() as u32;
                    slot.insert(id);
                    bases.push(base.as_ref());
                }
            }
        }

        let mut dict_buf = Vec::new();
        let mut dict_count = 0u8;
        for (slot, cell) in self.dictionary.entries() {
            dict_count += 1;
            dict_buf.push(slot);
            dict_buf.extend_from_slice(&(cell.c as u32).to_le_bytes());
            dict_buf.extend_from_slice(&cell.flags.to_le_bytes());
            let Some(style_id) = interner.intern(&cell.style) else {
                return Ok(false);
            };
            dict_buf.extend_from_slice(&style_id.to_le_bytes());
        }

        let mut bases_buf = Vec::with_capacity(bases.len() * 64);
        bases_buf.extend_from_slice(&(bases.len() as u32).to_le_bytes());
        for base in &bases {
            if !encode_record(base, &mut interner, &mut bases_buf) {
                return Ok(false);
            }
        }

        let mut rows_buf = Vec::with_capacity(self.history.len() * 32);
        let mut last_base: Option<u32> = None;
        for saved in &self.history {
            let wrap = if saved.wrapped { ROW_WRAPPED_BIT } else { 0 };
            match &saved.data {
                Content::Full(rec) if rec.runs.is_empty() => {
                    rows_buf.push(ROW_FULL_PLAIN | wrap);
                    rows_buf.extend_from_slice(&saved.used.to_le_bytes());
                    let text = rec.text.as_bytes();
                    rows_buf.extend_from_slice(&(text.len() as u32).to_le_bytes());
                    rows_buf.extend_from_slice(text);
                }
                Content::Full(rec) => {
                    rows_buf.push(ROW_FULL_STYLED | wrap);
                    rows_buf.extend_from_slice(&saved.used.to_le_bytes());
                    if !encode_record(rec, &mut interner, &mut rows_buf) {
                        return Ok(false);
                    }
                }
                Content::Packed(packed) => {
                    rows_buf.push(ROW_PACKED | wrap);
                    rows_buf.extend_from_slice(&saved.used.to_le_bytes());
                    let codes = packed.codes();
                    rows_buf.extend_from_slice(&(codes.len() as u16).to_le_bytes());
                    rows_buf.extend_from_slice(codes);
                }
                Content::Patch { base, edits } => {
                    let key = Rc::as_ptr(base) as usize;
                    let base_idx = base_map[&key];
                    let count = edits.columns.partition_point(|&c| c != u16::MAX);
                    let ascii_only = edits.chars[..count]
                        .iter()
                        .all(|&c| c == '\t' || matches!(c as u32, 0x20..=0x7e));
                    let same_base = last_base == Some(base_idx);
                    let tag = if ascii_only && same_base {
                        ROW_PATCH_ASCII_SAME
                    } else if ascii_only {
                        ROW_PATCH_ASCII
                    } else {
                        ROW_PATCH_UNICODE
                    };
                    rows_buf.push(tag | wrap);
                    rows_buf.extend_from_slice(&saved.used.to_le_bytes());
                    if tag != ROW_PATCH_ASCII_SAME {
                        rows_buf.extend_from_slice(&base_idx.to_le_bytes());
                        last_base = Some(base_idx);
                    }
                    rows_buf.push(count as u8);
                    for i in 0..count {
                        rows_buf.extend_from_slice(&edits.columns[i].to_le_bytes());
                        if ascii_only {
                            rows_buf.push(edits.chars[i] as u8);
                        } else {
                            rows_buf.extend_from_slice(&(edits.chars[i] as u32).to_le_bytes());
                        }
                    }
                }
            }
        }

        let mut header_and_styles = Vec::with_capacity(16 + interner.list.len() * 16);
        header_and_styles.extend_from_slice(HISTORY_MAGIC);
        header_and_styles.push(HISTORY_VERSION);
        header_and_styles.push(0); // reserved flags
        header_and_styles.extend_from_slice(&(self.cols as u16).to_le_bytes());
        header_and_styles.extend_from_slice(&(self.history.len() as u32).to_le_bytes());
        if !interner.encode_table(&mut header_and_styles) {
            return Ok(false);
        }
        header_and_styles.push(dict_count);

        let total_bytes = header_and_styles
            .len()
            .saturating_add(dict_buf.len())
            .saturating_add(bases_buf.len())
            .saturating_add(rows_buf.len());
        if total_bytes > MAX_SNAPSHOT_BYTES {
            return Ok(false);
        }

        writer.write_all(&header_and_styles)?;
        writer.write_all(&dict_buf)?;
        writer.write_all(&bases_buf)?;
        writer.write_all(&rows_buf)?;
        Ok(true)
    }

    /// Prepend up to `max_work` work units (newest rows first) from a background-decoded
    /// [`DecodedHistorySnapshot`] onto this grid's scrollback history.
    ///
    /// Pass `None` for `max_work` to apply the entire snapshot in a single atomic call.
    /// Returns the number of history rows prepended in this step.
    pub(in super::super) fn prepend_history_snapshot_step(
        &mut self,
        snapshot: &mut DecodedHistorySnapshot,
        max_work: Option<usize>,
    ) -> io::Result<usize> {
        if usize::from(snapshot.cols) != self.cols {
            return Err(invalid("snapshot column width does not match grid"));
        }
        if snapshot.rows.is_empty() || self.limit == 0 {
            snapshot.rows.clear();
            self.hydration_cache = None;
            return Ok(0);
        }
        let room = self.limit.saturating_sub(self.history.len());
        if room == 0 {
            snapshot.rows.clear();
            self.hydration_cache = None;
            return Ok(0);
        }

        self.predictor = None;

        // Materialize shared `Rc<Style>`, `Rc<Record>` bases, and dictionary once per snapshot id.
        let reuse_cache = self
            .hydration_cache
            .as_ref()
            .is_some_and(|cache| cache.snapshot_id == snapshot.id);
        if !reuse_cache {
            let styles: Vec<Rc<Style>> = snapshot.styles.iter().map(OwnedStyle::to_rc).collect();
            let bases: Vec<Rc<Record>> = snapshot
                .bases
                .iter()
                .map(|b| Rc::new(b.to_record(&styles)))
                .collect();
            let (dict_remap, source_dict) = if snapshot.dict.is_empty() {
                (None, None)
            } else if self.dictionary.is_empty() {
                self.dictionary = build_source_dictionary(&snapshot.dict, &styles);
                (None, None)
            } else {
                // Existing live history already populated `self.dictionary`: merge incoming slots
                // without clobbering existing codes, falling back to Full decoding only for any
                // slot that hits a full 4-way probe bucket.
                let mut remap = [None; 128];
                let mut had_collision = false;
                for (slot, entry) in snapshot.dict.iter().enumerate() {
                    if let Some(glyph) = entry {
                        let cell = glyph.to_cell(&styles);
                        match self.dictionary.intern_cell(&cell) {
                            Some(code) => remap[slot] = Some(code),
                            None => had_collision = true,
                        }
                    }
                }
                let src_dict =
                    had_collision.then(|| build_source_dictionary(&snapshot.dict, &styles));
                (Some(remap), src_dict)
            };
            self.hydration_cache = Some(HydrationCache {
                snapshot_id: snapshot.id,
                styles,
                bases,
                dict_remap,
                source_dict,
            });
        }

        // Select the newest slice `start..end` within `room` and `max_work`.
        let end = snapshot.rows.len();
        let budget = max_work.unwrap_or(usize::MAX).max(1);
        let mut start = end;
        let mut work = 0usize;
        let mut taken = 0usize;
        while start > 0 && taken < room {
            let row_work = snapshot.rows[start - 1].work_units();
            if taken > 0 && work.saturating_add(row_work) > budget {
                break;
            }
            start -= 1;
            taken += 1;
            work = work.saturating_add(row_work);
        }

        let cache = self
            .hydration_cache
            .as_ref()
            .expect("hydration cache initialized");
        let cols = self.cols;
        let mut converted = Vec::with_capacity(taken);
        for owned in snapshot.rows.drain(start..) {
            let data = match owned.data {
                OwnedRowData::Full(rec) => Content::Full(rec.into_record(&cache.styles)),
                OwnedRowData::Packed(mut codes) => {
                    if let Some(remap) = &cache.dict_remap {
                        let mut remapped_ok = true;
                        for code in &mut codes {
                            if *code >= 128 {
                                if let Some(target) = remap[usize::from(*code - 128)] {
                                    *code = target;
                                } else {
                                    remapped_ok = false;
                                    break;
                                }
                            }
                        }
                        if remapped_ok {
                            Content::Packed(Packed::from_codes(codes))
                        } else {
                            // Bucket collision on non-empty dictionary: expand this single row via
                            // the snapshot's own dictionary into a lossless `Record`.
                            let src = cache
                                .source_dict
                                .as_ref()
                                .expect("source_dict built on collision");
                            let line = Packed::from_codes(codes).decode(cols, src);
                            let mut rec = Record::default();
                            rec.write(&line.cells[..usize::from(owned.used)]);
                            Content::Full(rec)
                        }
                    } else {
                        Content::Packed(Packed::from_codes(codes))
                    }
                }
                OwnedRowData::Patch { base_idx, edits } => Content::Patch {
                    base: Rc::clone(&cache.bases[base_idx as usize]),
                    edits,
                },
            };
            let saved = Saved {
                data,
                used: owned.used,
                wrapped: owned.wrapped,
            };
            converted.push(saved);
        }

        if self.history.len() + converted.len() > self.history.capacity() {
            let extra = (self.history.len() + converted.len())
                .saturating_sub(self.history.capacity())
                .min(self.limit.saturating_sub(self.history.len()));
            self.history.reserve_exact(extra);
        }
        let prepended = converted.len();
        for saved in converted.into_iter().rev() {
            self.history_width = self.history_width.max(saved.required_width());
            self.history.push_front(saved);
        }

        // If the retention limit is now full or all rows were consumed, drop remaining older rows
        // and release cached Rc tables immediately.
        if snapshot.rows.is_empty() || self.history.len() >= self.limit {
            snapshot.rows.clear();
            self.hydration_cache = None;
        }
        Ok(prepended)
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;
    use crate::widgets::terminal::{TerminalEngineKind, TerminalHistorySnapshot, TerminalScreen};

    fn new_native(rows: u16, cols: u16, scrollback: usize) -> TerminalScreen {
        TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, scrollback)
    }

    fn export_snapshot(screen: &TerminalScreen) -> Vec<u8> {
        let mut buf = Vec::new();
        assert!(screen.write_history_snapshot(&mut buf).unwrap());
        buf
    }

    fn make_tlnh(cols: u16, dict: &[(u8, char, u16)], rows: &[Vec<u8>]) -> Vec<u8> {
        let mut b = b"TLNH\x01\x00".to_vec();
        b.extend_from_slice(&cols.to_le_bytes());
        b.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        b.extend_from_slice(&0u32.to_le_bytes()); // styles
        b.push(dict.len() as u8);
        for &(slot, c, flags) in dict {
            b.push(slot);
            b.extend_from_slice(&(c as u32).to_le_bytes());
            b.extend_from_slice(&flags.to_le_bytes());
            b.extend_from_slice(&0u32.to_le_bytes());
        }
        b.extend_from_slice(&0u32.to_le_bytes()); // bases
        for row in rows {
            b.extend_from_slice(row);
        }
        b
    }

    #[test]
    fn round_trip_preserves_ascii_cjk_emoji_styles_links_and_wraps() {
        let mut src = new_native(12, 80, 2000);
        src.process_bytes(b"\x1b[?2027h");
        for i in 0..120 {
            let line = match i % 6 {
                0 => format!("job {i:05} plain ascii log line\r\n"),
                1 => format!(
                    "\x1b[38;2;{};{};200mjob {i:05} styled\x1b[m\r\n",
                    i % 255,
                    (i * 3) % 255
                ),
                2 => format!("job {i:05} 漢字画像認識 テスト\r\n"),
                3 => format!("job {i:05} 👨‍👨‍👧‍👦 👩🏽‍🚀 🏳️‍🌈 ❤️‍🔥\r\n"),
                4 => format!("col1\tcol2\tjob {i:05}\r\n"),
                _ => format!(
                    "\x1b]8;;https://example.test/{i}\x1b\\link-{i}\x1b]8;;\x1b\\ {}\r\n",
                    "W".repeat(95)
                ),
            };
            src.process_bytes(line.as_bytes());
        }

        let mut vp = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        let snap_bytes = export_snapshot(&src);

        let mut dst = new_native(12, 80, 2000);
        dst.process_bytes(&vp);
        let mut decoded = TerminalHistorySnapshot::decode(&snap_bytes).unwrap();
        let prepended = dst.prepend_history_snapshot(&mut decoded, None).unwrap();
        assert_eq!(prepended, src.total_scrollback_rows());
        assert!(decoded.is_empty());
        assert_eq!(
            src.export_text(0, src.total_text_lines()),
            dst.export_text(0, dst.total_text_lines())
        );
        assert_eq!(src.snapshot(), dst.snapshot());
    }

    #[test]
    fn incremental_sliced_prepend_matches_atomic_prepend_even_with_live_scroll() {
        let mut src = new_native(10, 60, 500);
        for i in 0..250 {
            let line = format!("\x1b[3{}mjob {i:04} 漢字 🚀\x1b[m\r\n", i % 7);
            src.process_bytes(line.as_bytes());
        }
        let mut vp = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        let snap_bytes = export_snapshot(&src);

        let mut dst = new_native(10, 60, 500);
        dst.process_bytes(&vp);
        // Simulate live output scrolling while Phase 2 history arrives.
        src.process_bytes(b"live-after-1\r\nlive-after-2\r\n");
        dst.process_bytes(b"live-after-1\r\nlive-after-2\r\n");

        let mut decoded = TerminalHistorySnapshot::decode(&snap_bytes).unwrap();
        let mut steps = 0usize;
        let mut total_prepended = 0usize;
        while !decoded.is_empty() {
            let n = dst
                .prepend_history_snapshot(&mut decoded, Some(15))
                .unwrap();
            assert!(n > 0);
            total_prepended += n;
            steps += 1;
            // Live scrolling between hydration slices must preserve chronological order.
            if steps == 3 {
                src.process_bytes(b"mid-hydration-line\r\n");
                dst.process_bytes(b"mid-hydration-line\r\n");
            }
        }
        assert!(steps > 5, "expected multiple bounded slices, got {steps}");
        assert!(total_prepended > 200);
        assert_eq!(
            src.export_text(0, src.total_text_lines()),
            dst.export_text(0, dst.total_text_lines())
        );
    }

    #[test]
    fn dictionary_merge_preserves_existing_live_packed_emoji_rows() {
        let mut src = new_native(6, 50, 200);
        src.process_bytes(b"\x1b[?2027h");
        for i in 0..30 {
            src.process_bytes(format!("hist {i:02} 👨‍👨‍👧‍👦 👩🏽‍🚀 🏳️‍🌈\r\n").as_bytes());
        }
        let mut vp = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        let snap_bytes = export_snapshot(&src);

        let mut dst = new_native(6, 50, 200);
        dst.process_bytes(&vp);
        // Scroll DIFFERENT emoji into `dst`'s dictionary BEFORE prepending `snap_bytes`.
        for i in 0..10 {
            let line = format!("live {i:02} 🧑🏻‍💻 👨🏽‍🍳 👨🏻‍🚒\r\n");
            src.process_bytes(line.as_bytes());
            dst.process_bytes(line.as_bytes());
        }

        let mut decoded = TerminalHistorySnapshot::decode(&snap_bytes).unwrap();
        dst.prepend_history_snapshot(&mut decoded, None).unwrap();
        assert_eq!(
            src.export_text(0, src.total_text_lines()),
            dst.export_text(0, dst.total_text_lines())
        );
    }

    #[cfg(feature = "terminal-core-images")]
    #[test]
    fn viewport_and_history_snapshot_decline_screens_with_images_even_at_empty_scrollback() {
        let mut screen = new_native(6, 30, 100);
        screen.process_bytes(b"\x1b_Ga=T,f=24,s=1,v=1,t=d,i=7,c=2,r=2,q=2;gICA\x1b\\");
        assert!(screen.has_images());
        assert_eq!(screen.total_scrollback_rows(), 0);

        let mut vp = Vec::new();
        assert!(!screen.write_viewport_replay_bytes(&mut vp).unwrap());
        assert!(vp.is_empty());

        let mut hist = Vec::new();
        assert!(!screen.write_history_snapshot(&mut hist).unwrap());
        assert!(hist.is_empty());
    }

    /// Hostile `TLNH` payloads (including every `review_hostile` case) must be rejected cleanly
    /// with an error and must never panic or inject control characters into rendered or exported
    /// text.
    #[test]
    fn hostile_payloads_are_rejected_without_panicking_or_leaking_controls() {
        // 1. Plain full row whose text is longer than the grid is wide (`tlnh-full-overlong`).
        let mut long = vec![ROW_FULL_PLAIN];
        long.extend_from_slice(&40u16.to_le_bytes());
        long.extend_from_slice(&100u32.to_le_bytes());
        long.extend(std::iter::repeat_n(b'a', 100));

        // 2. Packed row of 40 codes naming a glyph flagged as wide (`tlnh-packed-wide`).
        let mut packed_wide = vec![ROW_PACKED];
        packed_wide.extend_from_slice(&40u16.to_le_bytes());
        packed_wide.extend_from_slice(&40u16.to_le_bytes());
        packed_wide.extend(std::iter::repeat_n(128u8, 40));

        // 3. Control characters including ESC/BEL stored as cell text (`tlnh-control-chars`).
        let mut esc = vec![ROW_FULL_PLAIN];
        esc.extend_from_slice(&9u16.to_le_bytes());
        esc.extend_from_slice(&9u32.to_le_bytes());
        esc.extend_from_slice(b"\x1b]0;pwn\x07A");

        // 4. UTF-8 byte count == used while char count < used (would panic UTF-8 slicing).
        let mut utf8_mismatch = vec![ROW_FULL_PLAIN];
        utf8_mismatch.extend_from_slice(&3u16.to_le_bytes());
        utf8_mismatch.extend_from_slice(&3u32.to_le_bytes());
        utf8_mismatch.extend_from_slice("éa".as_bytes());

        // 5. Continuation NUL at column 0 or after ASCII.
        let mut bad_cont_0 = vec![ROW_FULL_PLAIN];
        bad_cont_0.extend_from_slice(&1u16.to_le_bytes());
        bad_cont_0.extend_from_slice(&1u32.to_le_bytes());
        bad_cont_0.push(0);

        let mut bad_cont_ascii = vec![ROW_FULL_PLAIN];
        bad_cont_ascii.extend_from_slice(&2u16.to_le_bytes());
        bad_cont_ascii.extend_from_slice(&2u32.to_le_bytes());
        bad_cont_ascii.extend_from_slice(b"a\0");

        // 6. C1 control character (U+009B CSI) in cell text.
        let mut c1_ctrl = vec![ROW_FULL_PLAIN];
        c1_ctrl.extend_from_slice(&1u16.to_le_bytes());
        let c1_bytes = "\u{009b}".as_bytes();
        c1_ctrl.extend_from_slice(&(c1_bytes.len() as u32).to_le_bytes());
        c1_ctrl.extend_from_slice(c1_bytes);

        // 7. Claimed huge table counts in a tiny payload (allocation amplification guard).
        let mut amp_styles = b"TLNH\x01\x00".to_vec();
        amp_styles.extend_from_slice(&40u16.to_le_bytes());
        amp_styles.extend_from_slice(&0u32.to_le_bytes());
        amp_styles.extend_from_slice(&50_000u32.to_le_bytes());

        // 8. Wrapped packed row (forbidden invariant).
        let mut wrapped_packed = vec![ROW_PACKED | ROW_WRAPPED_BIT];
        wrapped_packed.extend_from_slice(&1u16.to_le_bytes());
        wrapped_packed.extend_from_slice(&1u16.to_le_bytes());
        wrapped_packed.push(b'a');

        let cases: &[(&str, Vec<u8>)] = &[
            ("empty", Vec::new()),
            ("header-only", b"TLNH\x01\x00".to_vec()),
            (
                "bad-version",
                b"TLNH\x02\x00\x28\x00\x00\x00\x00\x00".to_vec(),
            ),
            ("tlnh-full-overlong", make_tlnh(40, &[], &[long])),
            (
                "tlnh-packed-wide",
                make_tlnh(
                    40,
                    &[(0, '漢', CellAttrs::WIDE_CHAR.bits())],
                    &[packed_wide],
                ),
            ),
            ("tlnh-control-chars", make_tlnh(40, &[], &[esc])),
            (
                "utf8-char-vs-byte-mismatch",
                make_tlnh(40, &[], &[utf8_mismatch]),
            ),
            ("continuation-at-col-0", make_tlnh(40, &[], &[bad_cont_0])),
            (
                "continuation-after-ascii",
                make_tlnh(40, &[], &[bad_cont_ascii]),
            ),
            ("c1-control-char", make_tlnh(40, &[], &[c1_ctrl])),
            ("allocation-amplification", amp_styles),
            ("wrapped-packed", make_tlnh(40, &[], &[wrapped_packed])),
            // Trailing garbage after valid empty snapshot.
            ("trailing-bytes", {
                let mut v = make_tlnh(40, &[], &[]);
                v.push(0xAA);
                v
            }),
        ];

        for (name, payload) in cases {
            let res = catch_unwind(AssertUnwindSafe(|| {
                let mut dst = new_native(10, 40, 100);
                let err = TerminalHistorySnapshot::decode(payload)
                    .and_then(|mut s| dst.prepend_history_snapshot(&mut s, None));
                assert!(err.is_err(), "hostile case {name} must be rejected");
                assert_eq!(dst.total_scrollback_rows(), 0);
            }));
            assert!(res.is_ok(), "hostile case {name} panicked");
        }
    }

    #[test]
    fn column_width_mismatch_is_rejected_atomically() {
        let mut src = new_native(6, 50, 100);
        for i in 0..10 {
            src.process_bytes(format!("line {i}\r\n").as_bytes());
        }
        let snap = export_snapshot(&src);
        let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
        let mut narrower = new_native(6, 30, 100);
        assert!(
            narrower
                .prepend_history_snapshot(&mut decoded, None)
                .is_err()
        );
        assert_eq!(narrower.total_scrollback_rows(), 0);
    }

    #[test]
    fn alt_screen_active_preserves_primary_scrollback_across_viewport_and_snapshot() {
        let mut src = new_native(8, 50, 200);
        for i in 0..40 {
            src.process_bytes(format!("\x1b[36mprimary {i:03} 漢字\x1b[m\r\n").as_bytes());
        }
        src.process_bytes(b"\x1b[?1049h\x1b[2;3HALT-UI-SCREEN\x1b[4;5Hstatus");
        assert!(src.is_alternate_screen());

        let mut vp = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        let snap = export_snapshot(&src);

        let mut dst = new_native(8, 50, 200);
        dst.process_bytes(&vp);
        assert!(dst.is_alternate_screen());
        assert_eq!(src.snapshot(), dst.snapshot());

        let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
        let prepended = dst.prepend_history_snapshot(&mut decoded, None).unwrap();
        assert!(prepended >= 30);
        assert!(dst.is_alternate_screen());
        assert_eq!(src.snapshot(), dst.snapshot());

        // Leaving alt screen must reveal the exact primary viewport AND primary scrollback.
        src.process_bytes(b"\x1b[?1049l");
        dst.process_bytes(b"\x1b[?1049l");
        assert!(!dst.is_alternate_screen());
        assert_eq!(src.snapshot(), dst.snapshot());
        assert_eq!(
            src.export_text(0, src.total_text_lines()),
            dst.export_text(0, dst.total_text_lines())
        );
    }

    #[test]
    fn non_native_engines_report_unsupported_for_binary_history_snapshot() {
        let mut native = new_native(6, 40, 100);
        for i in 0..12 {
            native.process_bytes(format!("line {i}\r\n").as_bytes());
        }
        #[cfg_attr(
            not(any(feature = "terminal", feature = "terminal-ghostty")),
            allow(unused_variables)
        )]
        let snap = export_snapshot(&native);

        #[cfg(feature = "terminal")]
        {
            let mut alac = TerminalScreen::with_engine(TerminalEngineKind::Alacritty, 6, 40, 100);
            for i in 0..12 {
                alac.process_bytes(format!("line {i}\r\n").as_bytes());
            }
            let mut out = Vec::new();
            assert!(!alac.write_history_snapshot(&mut out).unwrap());
            assert!(out.is_empty());

            let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
            let err = alac
                .prepend_history_snapshot(&mut decoded, None)
                .unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
        }

        #[cfg(feature = "terminal-ghostty")]
        {
            let mut ghostty = TerminalScreen::with_engine(TerminalEngineKind::Ghostty, 6, 40, 100);
            for i in 0..12 {
                ghostty.process_bytes(format!("line {i}\r\n").as_bytes());
            }
            let mut out = Vec::new();
            assert!(!ghostty.write_history_snapshot(&mut out).unwrap());
            assert!(out.is_empty());

            let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
            let err = ghostty
                .prepend_history_snapshot(&mut decoded, None)
                .unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
        }
    }

    /// Deterministic mutation and random-input fuzz test exercising decode -> prepend -> export ->
    /// scroll -> resize -> replay under `catch_unwind`.
    #[test]
    fn deterministic_fuzz_never_panics_or_leaks_control_chars() {
        let mut src = new_native(8, 40, 200);
        src.process_bytes(b"\x1b[?2027h");
        for i in 0..24 {
            let line = match i % 4 {
                0 => format!("job {i:03} plain\r\n"),
                1 => format!("\x1b[32mjob {i:03} 漢字\x1b[m\r\n"),
                2 => format!("job {i:03} 👨‍👨‍👧‍👦 😀\r\n"),
                _ => format!("\x1b]8;;https://a.test/{i}\x1b\\h{i}\x1b]8;;\x1b\\\r\n"),
            };
            src.process_bytes(line.as_bytes());
        }
        let seed_snap = export_snapshot(&src);

        let mut state: u64 = 0x5EED_CAFE_1234_5678;
        let mut next_u64 = || -> u64 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };

        let check_payload = |payload: &[u8]| {
            let res = catch_unwind(AssertUnwindSafe(|| {
                let Ok(mut snap) = TerminalHistorySnapshot::decode(payload) else {
                    return;
                };
                let mut dst = new_native(8, 40, 200);
                if dst.prepend_history_snapshot(&mut snap, None).is_err() {
                    return;
                }
                let text = dst.export_text(0, dst.total_text_lines());
                for ch in text.chars() {
                    assert!(
                        ch == '\n' || ch == '\t' || !is_control_char(ch),
                        "control char {ch:?} leaked into export_text"
                    );
                }
                dst.set_scrollback(1);
                let frame = dst.capture_frame();
                assert_eq!(frame.width, 40);
                let rendered = dst.snapshot();
                for line in rendered.lines() {
                    assert!(
                        line.width() <= 40,
                        "rendered line exceeded 40 display columns: {line:?}"
                    );
                }
                for ch in rendered.chars() {
                    assert!(
                        ch == '\n' || ch == '\t' || !is_control_char(ch),
                        "control char {ch:?} leaked into snapshot"
                    );
                }
                dst.resize(6, 25);
                let _ = dst.export_replay_bytes();
            }));
            assert!(res.is_ok(), "fuzzed payload panicked");
        };

        // 1,500 mutations of a valid snapshot (bit flips, truncations, splices, byte overwrites).
        for i in 0..1500 {
            let mut mutated = seed_snap.clone();
            match i % 4 {
                0 => {
                    let cut = (next_u64() as usize) % (mutated.len() + 1);
                    mutated.truncate(cut);
                }
                1 => {
                    let flips = 1 + (next_u64() as usize) % 6;
                    for _ in 0..flips {
                        let pos = (next_u64() as usize) % mutated.len();
                        mutated[pos] ^= 1u8 << ((next_u64() as u8) & 7);
                    }
                }
                2 => {
                    let pos = (next_u64() as usize) % mutated.len();
                    mutated[pos] = (next_u64() & 0xff) as u8;
                }
                _ => {
                    let pos = (next_u64() as usize) % mutated.len();
                    let extra = (next_u64() & 0xff) as u8;
                    mutated.insert(pos, extra);
                }
            }
            check_payload(&mutated);
        }

        // 500 random payloads prefixed with valid TLNH v1 headers.
        for _ in 0..500 {
            let len = (next_u64() as usize) % 256;
            let mut buf = b"TLNH\x01\x00".to_vec();
            buf.extend_from_slice(&40u16.to_le_bytes());
            for _ in 0..len {
                buf.push((next_u64() & 0xff) as u8);
            }
            check_payload(&buf);
        }
    }

    #[test]
    fn dense_palette_deduplicates_styles_and_handles_long_combining() {
        // Exceed Native's 16-entry runtime style interner so many distinct `Rc<Style>` allocations
        // hold identical 256-color values, plus a cell with 100 combining marks.
        let mut src = new_native(6, 120, 2_000);
        for row in 0..2_000u32 {
            let mut line = String::with_capacity(600);
            for c in 0..40u32 {
                let color = 16 + ((row + c * 7) % 216);
                line.push_str(&format!("\x1b[38;5;{color}m{:02}", (row + c) % 100));
            }
            line.push_str("\x1b[0m\r\n");
            src.process_bytes(line.as_bytes());
        }
        let long_marks = format!("a{}z\r\n\r\n\r\n\r\n\r\n\r\n", "\u{0301}".repeat(100));
        src.process_bytes(long_marks.as_bytes());

        let mut vp = Vec::new();
        let mut snap = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        assert!(src.write_history_snapshot(&mut snap).unwrap());

        let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
        // All 216 indexed colors + the combining-mark style collapse cleanly into <= 220 entries.
        assert!(decoded.inner.styles.len() <= 220);

        let mut dst = new_native(6, 120, 2_000);
        dst.process_bytes(&vp);
        dst.prepend_history_snapshot(&mut decoded, None).unwrap();
        assert_eq!(
            dst.export_text(0, dst.total_text_lines()),
            src.export_text(0, src.total_text_lines())
        );
        assert_eq!(dst.capture_frame(), src.capture_frame());
    }

    #[test]
    fn encoder_returns_false_without_writing_when_style_cap_exceeded() {
        let mut src = new_native(4, 120, 2_000);
        // 660 rows * 100 unique truecolor RGB pens = 66,000 genuinely distinct styles (> MAX_STYLES).
        for row in 0..660u32 {
            let mut line = String::with_capacity(2048);
            for c in 0..100u32 {
                let id = row * 100 + c;
                let r = (id & 0xff) as u8;
                let g = ((id >> 8) & 0xff) as u8;
                let b = ((id >> 16) & 0xff) as u8;
                line.push_str(&format!("\x1b[38;2;{r};{g};{b}mx"));
            }
            line.push_str("\x1b[0m\r\n");
            src.process_bytes(line.as_bytes());
        }
        src.process_bytes(b"\r\n\r\n\r\n\r\n");
        let mut buf = Vec::new();
        assert!(!src.write_history_snapshot(&mut buf).unwrap());
        assert!(buf.is_empty());
    }

    #[test]
    fn hostile_cell_width_mismatches_are_rejected() {
        let wide_bit = CellAttrs::WIDE_CHAR.bits();
        let spacer_bit = CellAttrs::WIDE_CHAR_SPACER.bits();
        let leading_bit = CellAttrs::LEADING_WIDE_CHAR_SPACER.bits();

        type RunSpec = (u16, u16, u16, u32);

        // Helper to build a TLNH v1 payload with optional styles, dict, bases, and rows.
        let build = |cols: u16,
                     styles: &[&[char]],
                     dict: &[(u8, char, u16, u32)],
                     bases: &[(&str, &[RunSpec])],
                     rows: &[Vec<u8>]|
         -> Vec<u8> {
            let mut b = b"TLNH\x01\x00".to_vec();
            b.extend_from_slice(&cols.to_le_bytes());
            b.extend_from_slice(&(rows.len() as u32).to_le_bytes());
            b.extend_from_slice(&(styles.len() as u32).to_le_bytes());
            for comb in styles {
                b.push(0); // fg = Foreground
                b.push(1); // bg = Background
                b.push(0); // underline = None
                b.extend_from_slice(&0u32.to_le_bytes()); // link len
                b.extend_from_slice(&(comb.len() as u16).to_le_bytes());
                for &c in *comb {
                    b.extend_from_slice(&(c as u32).to_le_bytes());
                }
            }
            b.push(dict.len() as u8);
            for &(slot, c, flags, style_id) in dict {
                b.push(slot);
                b.extend_from_slice(&(c as u32).to_le_bytes());
                b.extend_from_slice(&flags.to_le_bytes());
                b.extend_from_slice(&style_id.to_le_bytes());
            }
            b.extend_from_slice(&(bases.len() as u32).to_le_bytes());
            for &(text, runs) in bases {
                b.extend_from_slice(&(text.len() as u32).to_le_bytes());
                b.extend_from_slice(text.as_bytes());
                b.extend_from_slice(&(runs.len() as u16).to_le_bytes());
                for &(start, end, flags, style_id) in runs {
                    b.extend_from_slice(&start.to_le_bytes());
                    b.extend_from_slice(&end.to_le_bytes());
                    b.extend_from_slice(&flags.to_le_bytes());
                    b.extend_from_slice(&style_id.to_le_bytes());
                }
            }
            for row in rows {
                b.extend_from_slice(row);
            }
            b
        };

        let full_plain = |text: &str| -> Vec<u8> {
            let mut r = vec![ROW_FULL_PLAIN];
            r.extend_from_slice(&(text.chars().count() as u16).to_le_bytes());
            r.extend_from_slice(&(text.len() as u32).to_le_bytes());
            r.extend_from_slice(text.as_bytes());
            r
        };

        let full_styled = |text: &str, runs: &[(u16, u16, u16, u32)]| -> Vec<u8> {
            let mut r = vec![ROW_FULL_STYLED];
            r.extend_from_slice(&(text.chars().count() as u16).to_le_bytes());
            r.extend_from_slice(&(text.len() as u32).to_le_bytes());
            r.extend_from_slice(text.as_bytes());
            r.extend_from_slice(&(runs.len() as u16).to_le_bytes());
            for &(start, end, flags, style_id) in runs {
                r.extend_from_slice(&start.to_le_bytes());
                r.extend_from_slice(&end.to_le_bytes());
                r.extend_from_slice(&flags.to_le_bytes());
                r.extend_from_slice(&style_id.to_le_bytes());
            }
            r
        };

        let patch_unicode = |used: u16, base_idx: u32, col: u16, ch: char| -> Vec<u8> {
            let mut r = vec![ROW_PATCH_UNICODE];
            r.extend_from_slice(&used.to_le_bytes());
            r.extend_from_slice(&base_idx.to_le_bytes());
            r.push(1);
            r.extend_from_slice(&col.to_le_bytes());
            r.extend_from_slice(&(ch as u32).to_le_bytes());
            r
        };

        // 1. 40 wide chars without CONTINUATION (would render 80 columns in a 40-column grid).
        let han40 = "漢".repeat(40);
        // 2. Wide char at the last column without CONTINUATION.
        let han_last = format!("{}漢", "a".repeat(39));
        // 3. CONTINUATION after narrow non-ASCII lead (`é\0`).
        let narrow_cont = "é\0".to_string();
        // 4. ASCII cells carrying WIDE_CHAR, WIDE_CHAR_SPACER, or LEADING_WIDE_CHAR_SPACER.
        let ascii_wide_run = full_styled("a b", &[(0, 1, wide_bit, 0), (1, 2, spacer_bit, 0)]);
        let ascii_spacer_run = full_styled("abc", &[(0, 1, spacer_bit, 0)]);
        let ascii_leading_bad_col = full_styled("   ", &[(0, 1, leading_bit, 0)]);
        let ascii_leading_bad_char =
            full_styled(&format!("{}x", " ".repeat(39)), &[(39, 40, leading_bit, 0)]);
        // 5. Unicode patch placing a wide char onto a narrow ASCII base cell.
        let patch_wide_on_ascii = patch_unicode(10, 0, 3, '漢');
        let patch_emoji_on_ascii = patch_unicode(10, 0, 3, '😀');
        // 6. Unicode patch placing a narrow non-ASCII char onto a wide base cell.
        let patch_narrow_on_wide = patch_unicode(4, 0, 0, 'é');
        // 7. Dictionary glyphs with mismatched width flags.
        // 8. Non-joining printable text smuggled inside combining marks.
        let smuggled_comb_row = full_styled("a", &[(0, 1, 0, 1)]);

        let cases: &[(&str, Vec<u8>)] = &[
            (
                "han-x40-no-continuation",
                build(40, &[], &[], &[], &[full_plain(&han40)]),
            ),
            (
                "han-at-final-col",
                build(40, &[], &[], &[], &[full_plain(&han_last)]),
            ),
            (
                "continuation-after-narrow-e-acute",
                build(40, &[], &[], &[], &[full_plain(&narrow_cont)]),
            ),
            (
                "run-wide-on-ascii",
                build(40, &[], &[], &[], &[ascii_wide_run]),
            ),
            (
                "run-spacer-on-ascii",
                build(40, &[], &[], &[], &[ascii_spacer_run]),
            ),
            (
                "run-leading-spacer-wrong-col",
                build(40, &[], &[], &[], &[ascii_leading_bad_col]),
            ),
            (
                "run-leading-spacer-non-space",
                build(40, &[], &[], &[], &[ascii_leading_bad_char]),
            ),
            (
                "patch-unicode-han-on-ascii-base",
                build(40, &[], &[], &[("0123456789", &[])], &[patch_wide_on_ascii]),
            ),
            (
                "patch-unicode-emoji-on-ascii-base",
                build(
                    40,
                    &[],
                    &[],
                    &[("0123456789", &[])],
                    &[patch_emoji_on_ascii],
                ),
            ),
            (
                "patch-unicode-narrow-on-wide-base",
                build(40, &[], &[], &[("漢\0ab", &[])], &[patch_narrow_on_wide]),
            ),
            (
                "dict-narrow-marked-wide",
                build(40, &[], &[(0, 'é', wide_bit, 0)], &[], &[]),
            ),
            (
                "dict-wide-marked-narrow",
                build(40, &[], &[(0, '漢', 0, 0)], &[], &[]),
            ),
            (
                "combining-smuggles-printable-ascii",
                build(
                    40,
                    &[&['A', 'B', 'C']],
                    &[],
                    &[],
                    std::slice::from_ref(&smuggled_comb_row),
                ),
            ),
            (
                "combining-smuggles-wide-cjk",
                build(40, &[&['漢']], &[], &[], &[smuggled_comb_row]),
            ),
        ];

        for (name, payload) in cases {
            let err = TerminalHistorySnapshot::decode(payload);
            assert!(err.is_err(), "width-mismatch case {name} must be rejected");
        }
    }

    #[test]
    fn valid_clustered_keycap_variation_regional_and_leading_spacer_round_trip() {
        let mut src = new_native(4, 15, 200);
        // Exercise mode 2027 ON and OFF: VS16 widening, VS15 narrowing, keycap on ASCII base,
        // lone and paired regional indicators, ZWJ emoji, tab over spacer, and leading wrap spacer.
        let inputs: &[&[u8]] = &[
            b"\x1b[?2027h1\xef\xb8\x8f\xe2\x83\xa3 \xe2\x9d\xa4\xef\xb8\x8f \xe2\x8c\x9a\xef\xb8\x8e \xf0\x9f\x87\xba\xf0\x9f\x87\xb8 \xf0\x9f\x87\xb5X\r\n",
            b"\x1b[?2027l\xe2\x9d\xa4\xef\xb8\x8f \xe2\x8c\x9a\xef\xb8\x8e \xf0\x9f\x87\xb5X\r\n",
            // Wide char wrapping at col 14 -> writes LEADING_WIDE_CHAR_SPACER at col 14.
            b"\x1b[?2027h0123456789abcd\xe6\xbc\xa2\r\n",
            // Tab overwriting a wide spacer (`\xe4\xba\xac` + backspace + tab).
            b"\xe4\xba\xac\x08\tZ\r\n",
            b"tail-1\r\ntail-2\r\ntail-3\r\ntail-4\r\n",
        ];
        for bytes in inputs {
            src.process_bytes(bytes);
        }

        let mut vp = Vec::new();
        let mut snap = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        assert!(src.write_history_snapshot(&mut snap).unwrap());

        let mut dst_vt = new_native(4, 15, 200);
        dst_vt.process_bytes(&src.export_replay_bytes());

        let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
        let mut dst = new_native(4, 15, 200);
        dst.process_bytes(&vp);
        dst.prepend_history_snapshot(&mut decoded, None).unwrap();
        assert_eq!(
            dst.export_text(0, dst.total_text_lines()),
            src.export_text(0, src.total_text_lines())
        );
        assert_eq!(dst.export_replay_bytes(), dst_vt.export_replay_bytes());
        for offset in 0..=src.total_scrollback_rows() {
            src.set_scrollback(offset);
            dst.set_scrollback(offset);
            assert_eq!(dst.capture_frame(), src.capture_frame(), "offset {offset}");
        }
    }

    #[test]
    fn narrow_utf8_fast_path_matches_full_width_validation() {
        for c in char::MIN..='\u{7ff}' {
            let mut s = String::with_capacity(4);
            s.push(c);
            if is_narrow_utf8_exact(&s, 1) {
                assert!(
                    !is_control_char(c) && c != CONTINUATION,
                    "fast path must exclude controls/continuation: {c:?}"
                );
                assert!(
                    validate_cell_width(c, &[], false).is_ok(),
                    "fast path accepted non-width-1 char: {c:?}"
                );
            }
        }
        assert!(!is_narrow_utf8_exact("a\0", 2));
        assert!(!is_narrow_utf8_exact("é", 2));
        assert!(!is_narrow_utf8_exact("漢", 1));
    }

    #[test]
    fn history_clear_epoch_bumps_on_ed3_even_when_empty_and_on_ris() {
        let mut s = new_native(4, 20, 100);
        let e0 = s.history_clear_epoch();
        // Normal printing/scrolling does not bump the clear epoch.
        s.process_bytes(b"a\r\nb\r\nc\r\nd\r\ne\r\n");
        assert_eq!(s.history_clear_epoch(), e0);
        // CSI 3 J on non-empty scrollback bumps it.
        s.process_bytes(b"\x1b[3J");
        let e1 = s.history_clear_epoch();
        assert_eq!(e1, e0 + 1);
        assert_eq!(s.total_scrollback_rows(), 0);
        // CSI 3 J when scrollback is ALREADY empty still bumps it (the viewport-first gap).
        s.process_bytes(b"\x1b[3J");
        let e2 = s.history_clear_epoch();
        assert_eq!(e2, e1 + 1);
        // CSI 3 J on the alternate screen does NOT bump primary's clear epoch.
        s.process_bytes(b"\x1b[?1049h\x1b[3J\x1b[?1049l");
        assert_eq!(s.history_clear_epoch(), e2);
        // In-band RIS (`ESC c`) bumps it.
        s.process_bytes(b"\x1bc");
        let e3 = s.history_clear_epoch();
        assert_eq!(e3, e2 + 1);
        // Programmatic `TerminalScreen::reset()` bumps it.
        s.reset();
        assert_eq!(s.history_clear_epoch(), e3 + 1);
    }

    #[test]
    fn prepend_shifts_semantic_marks_prompt_and_survives_resize() {
        // Reproduces B1: live OSC 133 marks and an active prompt recorded between Phase 1 viewport
        // replay and Phase 2 history prepend must shift by the prepended row count (and bump
        // `history_epoch`) so prompt jumps and resize `clear_prompt` match a continuous screen.
        let mut src = new_native(5, 30, 200);
        for i in 0..40 {
            src.process_bytes(format!("hist {i:03}\r\n").as_bytes());
        }
        let mut vp = Vec::new();
        let mut snap = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        assert!(src.write_history_snapshot(&mut snap).unwrap());

        let mut dst = new_native(5, 30, 200);
        dst.process_bytes(&vp);

        let live = b"out\r\n\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07file\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07";
        src.process_bytes(live);
        dst.process_bytes(live);

        let epoch_before = dst.scrollback_lineage().history_epoch;
        let mut decoded = TerminalHistorySnapshot::decode(&snap).unwrap();
        let mut total_prepended = 0;
        while !decoded.is_empty() {
            total_prepended += dst
                .prepend_history_snapshot(&mut decoded, Some(10))
                .unwrap();
        }
        assert!(total_prepended > 0);
        assert_ne!(
            dst.scrollback_lineage().history_epoch,
            epoch_before,
            "prepend must bump history_epoch when absolute line indices shift"
        );
        assert_eq!(
            dst.semantic_marks(),
            src.semantic_marks(),
            "semantic marks recorded before prepend must match continuous screen"
        );

        // Resize with default `prompt_redraw_on_resize = true`: stale `active_prompt_mark`
        // previously caused `clear_prompt` to wipe 33 history rows plus visible output.
        src.resize(4, 30);
        dst.resize(4, 30);
        assert_eq!(
            dst.export_text(0, dst.total_text_lines()),
            src.export_text(0, src.total_text_lines()),
            "resize after prepend with active OSC 133 prompt must preserve history"
        );
        assert_eq!(dst.semantic_marks(), src.semantic_marks());
    }

    #[test]
    fn size_gate_picks_vt_for_non_repetitive_han_and_latin_and_tlnh_for_dense_wide_emoji() {
        // Non-repetitive Han: TLVH avoids the +34% NUL-continuation overhead of TLNH.
        let mut han = new_native(24, 120, 2000);
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
            state
        };
        for i in 0..400 {
            let mut line = format!("job {i:05} ");
            for _ in 0..48 {
                let cp = 0x4E00 + (next() % (0x9FFF - 0x4E00)) as u32;
                line.push(char::from_u32(cp).unwrap());
            }
            line.push_str("\r\n");
            han.process_bytes(line.as_bytes());
        }
        let han_snap = export_snapshot(&han);
        let han_full_vt = han.export_replay_bytes();
        assert_eq!(
            &han_snap[..4],
            b"TLVH",
            "non-repetitive Han must pick compact VT history (TLVH)"
        );
        assert!(
            han_snap.len() <= han_full_vt.len(),
            "Han TLVH ({}) must not exceed full VT replay ({})",
            han_snap.len(),
            han_full_vt.len()
        );
        let mut han_vp = Vec::new();
        assert!(han.write_viewport_replay_bytes(&mut han_vp).unwrap());
        let mut han_dst = new_native(24, 120, 2000);
        han_dst.process_bytes(&han_vp);
        let mut han_dec = TerminalHistorySnapshot::decode(&han_snap).unwrap();
        han_dst
            .prepend_history_snapshot(&mut han_dec, None)
            .unwrap();
        let mut han_ref = new_native(24, 120, 2000);
        han_ref.process_bytes(&han_full_vt);
        assert_eq!(
            han_dst.export_text(0, han_dst.total_text_lines()),
            han.export_text(0, han.total_text_lines())
        );
        assert_eq!(han_dst.export_replay_bytes(), han_ref.export_replay_bytes());

        // Non-repetitive Latin: TLVH avoids TLNH row-header overhead.
        let alphabet: Vec<char> = "aüšłêßéź".chars().collect();
        let mut latin = new_native(24, 120, 2000);
        for i in 0..400 {
            let mut line = format!("job {i:05} ");
            for _ in 0..77 {
                line.push(alphabet[(next() as usize) % alphabet.len()]);
            }
            line.push_str("\r\n");
            latin.process_bytes(line.as_bytes());
        }
        let latin_snap = export_snapshot(&latin);
        let latin_full_vt = latin.export_replay_bytes();
        assert_eq!(
            &latin_snap[..4],
            b"TLVH",
            "non-repetitive Latin must pick compact VT history (TLVH)"
        );
        assert!(latin_snap.len() <= latin_full_vt.len());
        let mut latin_vp = Vec::new();
        assert!(latin.write_viewport_replay_bytes(&mut latin_vp).unwrap());
        let mut latin_dst = new_native(24, 120, 2000);
        latin_dst.process_bytes(&latin_vp);
        let mut latin_dec = TerminalHistorySnapshot::decode(&latin_snap).unwrap();
        latin_dst
            .prepend_history_snapshot(&mut latin_dec, None)
            .unwrap();
        let mut latin_ref = new_native(24, 120, 2000);
        latin_ref.process_bytes(&latin_full_vt);
        assert_eq!(
            latin_dst.export_replay_bytes(),
            latin_ref.export_replay_bytes()
        );

        // Dense SGR: TLNH must still win dramatically.
        let mut dense = new_native(24, 120, 2000);
        for i in 0..400 {
            let mut line = format!("job {i:05} ");
            for c in 0..90 {
                line.push_str(&format!("\x1b[3{}mx", c % 7));
            }
            line.push_str("\x1b[m\r\n");
            dense.process_bytes(line.as_bytes());
        }
        let dense_snap = export_snapshot(&dense);
        let dense_full_vt = dense.export_replay_bytes();
        assert_eq!(
            &dense_snap[..4],
            b"TLNH",
            "dense SGR must stay on binary TLNH"
        );
        assert!(
            dense_snap.len() * 10 < dense_full_vt.len(),
            "dense TLNH ({}) must be >10x smaller than VT ({})",
            dense_snap.len(),
            dense_full_vt.len()
        );

        // Repetitive wide CJK: TLNH packed/patch must still win.
        let mut wide = new_native(24, 120, 2000);
        for i in 0..400 {
            let line = format!("job {i:05} {}\r\n", "漢字画像認識".repeat(8));
            wide.process_bytes(line.as_bytes());
        }
        let wide_snap = export_snapshot(&wide);
        let wide_full_vt = wide.export_replay_bytes();
        assert_eq!(
            &wide_snap[..4],
            b"TLNH",
            "repetitive wide must stay on TLNH"
        );
        assert!(wide_snap.len() * 4 < wide_full_vt.len());

        // Emoji with DEC 2027: TLNH packed must still win.
        let mut emoji = new_native(24, 120, 2000);
        emoji.process_bytes(b"\x1b[?2027h");
        let units = [
            "👨\u{200d}👨\u{200d}👧\u{200d}👦",
            "👩🏽\u{200d}🚀",
            "🏳️\u{200d}🌈",
            "🇲🇽",
            "😀",
        ];
        for i in 0..400 {
            let mut line = format!("job {i:05} ");
            for j in 0..10 {
                if j > 0 {
                    line.push(' ');
                }
                line.push_str(units[(next() as usize) % units.len()]);
            }
            line.push_str("\r\n");
            emoji.process_bytes(line.as_bytes());
        }
        let emoji_snap = export_snapshot(&emoji);
        let emoji_full_vt = emoji.export_replay_bytes();
        assert_eq!(&emoji_snap[..4], b"TLNH", "emoji must stay on TLNH");
        assert!(emoji_snap.len() * 2 < emoji_full_vt.len());
    }

    #[test]
    fn tlvh_round_trip_handles_wrapped_last_row_leading_spacer_colors_links_and_alt_screen() {
        // Narrow 10-column screen so soft wraps and leading wide spacers land directly on the
        // boundary between the last history row and viewport row 0.
        for &(case_name, payload) in &[
            (
                "soft-wrap-last-history",
                "0123456789abcdefghij0123456789klmnopqrst0123456789uvwx".as_bytes(),
            ),
            (
                "leading-wide-spacer-boundary",
                "012345678界012345678界012345678界012345678界".as_bytes(),
            ),
            (
                "erased-colored-continuation-at-history-boundary",
                "012345678\x1b[44m界\x1b[m\r\x1b[K\r\nnext\r\nlast".as_bytes(),
            ),
            (
                "erased-padded-continuation-in-history",
                "012345678界\r\x1b[K\r\nnext\r\nlast\r\nvisible".as_bytes(),
            ),
            (
                "colored-soft-wrap-and-link",
                b"\x1b[41m0123456789\x1b[44mabcdefghij\x1b[m\x1b]8;;https://example.test\x1b\\link-text-wraps-here\x1b]8;;\x1b\\\r\nline2\r\nline3\r\nline4",
            ),
            (
                "alt-screen-primary-history",
                b"plain-hist-0\r\nplain-hist-1\r\nplain-hist-2\r\nplain-hist-3\r\nplain-hist-4\r\n\x1b[?1049halt-view",
            ),
        ] {
            let mut src = new_native(3, 10, 200);
            src.process_bytes(payload);
            let mut vp = Vec::new();
            assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());

            // Force a TLVH payload directly via `write_history_repaint` so every edge case is
            // explicitly exercised through the TLVH encoder/decoder even on short grids.
            let snap = export_snapshot(&src);
            let tlvh = if &snap[..4] == b"TLVH" {
                snap
            } else {
                // Directly invoke the primary history VT writer through the Native engine.
                #[allow(unreachable_patterns)]
                let native = match &src.engine {
                    crate::widgets::terminal::screen::engine::Engine::Native(native) => native,
                    _ => unreachable!(),
                };
                let grid = native.primary_grid();
                let mut sink = BoundedVecWriter::new(MAX_SNAPSHOT_BYTES);
                grid.write_tlvh_header(&mut sink).unwrap();
                let view = crate::widgets::terminal::screen::engine::native::PrimaryHistoryView {
                    grid,
                    tabs: &native.state.tabs,
                };
                crate::widgets::terminal::screen::replay::write_history_repaint(&view, &mut sink)
                    .unwrap();
                sink.buf
            };

            let mut dst = new_native(3, 10, 200);
            dst.process_bytes(&vp);
            let mut decoded = TerminalHistorySnapshot::decode(&tlvh)
                .unwrap_or_else(|e| panic!("{case_name}: TLVH decode failed: {e}"));
            dst.prepend_history_snapshot(&mut decoded, None).unwrap();
            let mut full_ref = new_native(3, 10, 200);
            full_ref.process_bytes(&src.export_replay_bytes());
            assert_eq!(
                dst.export_text(0, dst.total_text_lines()),
                src.export_text(0, src.total_text_lines()),
                "{case_name}: TLVH round-trip text mismatch"
            );
            assert_eq!(
                dst.export_replay_bytes(),
                full_ref.export_replay_bytes(),
                "{case_name}: TLVH round-trip replay mismatch"
            );
        }
    }

    #[test]
    fn hostile_tlvh_payloads_are_rejected_cleanly() {
        let make = |version: u8, flags: u8, cols: u16, rows: u32, body: &[u8]| {
            let mut b = Vec::new();
            b.extend_from_slice(VT_HISTORY_MAGIC);
            b.push(version);
            b.push(flags);
            b.extend_from_slice(&cols.to_le_bytes());
            b.extend_from_slice(&rows.to_le_bytes());
            b.extend_from_slice(body);
            b
        };
        let cases: &[(&str, Vec<u8>)] = &[
            ("bad-version", make(2, 0, 80, 0, b"")),
            ("non-zero-flags", make(1, 1, 80, 0, b"")),
            ("zero-cols", make(1, 0, 0, 0, b"")),
            ("huge-cols", make(1, 0, 5000, 0, b"")),
            ("huge-rows", make(1, 0, 80, 300_000, b"x")),
            ("empty-with-trailing", make(1, 0, 80, 0, b"x")),
            ("truncated-body", make(1, 0, 80, 10, b"abc")),
            ("too-few-rows", make(1, 0, 80, 3, b"one\r\ntwo\r\n")),
            ("too-many-rows", make(1, 0, 80, 1, b"one\r\ntwo\r\n")),
            (
                "clears-history",
                make(1, 0, 80, 2, b"one\r\ntwo\r\n\x1b[3J"),
            ),
            (
                "leaves-alt-screen",
                make(1, 0, 80, 1, b"one\r\n\x1b[?1049h"),
            ),
            ("leaves-sync-open", make(1, 0, 80, 1, b"one\r\n\x1b[?2026h")),
        ];
        for (name, payload) in cases {
            let res = TerminalHistorySnapshot::decode(payload);
            assert!(
                res.is_err(),
                "hostile TLVH case `{name}` must be rejected, got {res:?}"
            );
        }
    }
}
