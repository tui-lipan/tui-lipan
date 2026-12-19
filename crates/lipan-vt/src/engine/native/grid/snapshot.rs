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
pub struct DecodedHistorySnapshot {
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
    pub fn decode(bytes: &[u8]) -> io::Result<Self> {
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
        // The decoder can print DEL (0x7f) into cells; reject it upfront so hostile TLVH payloads can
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

    pub fn remaining_rows(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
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
        self.prefix = super::Prefix::default();
        for saved in converted.into_iter().rev() {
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

impl super::super::NativeEngine {
    /// Force the VT history format for a consumer that only reads TLVH.
    pub fn vt_history_bytes(&self) -> io::Result<Vec<u8>> {
        let grid = self.primary_grid();
        let mut sink = BoundedVecWriter::new(MAX_SNAPSHOT_BYTES);
        grid.write_tlvh_header(&mut sink)?;
        let view = super::super::PrimaryHistoryView {
            grid,
            tabs: &self.state.tabs,
        };
        crate::replay::write_history_repaint(&view, &mut sink)?;
        Ok(sink.buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_styles_deduplicate_across_runtime_cache_evictions() {
        // Exceed Native's 16-entry runtime style interner so many distinct `Rc<Style>` allocations
        // hold identical 256-color values, plus a cell with 100 combining marks.
        let mut src = crate::Terminal::new(6, 120, 2_000);
        for row in 0..2_000u32 {
            let mut line = String::with_capacity(600);
            for c in 0..40u32 {
                let color = 16 + ((row + c * 7) % 216);
                line.push_str(&format!("\x1b[38;5;{color}m{:02}", (row + c) % 100));
            }
            line.push_str("\x1b[0m\r\n");
            src.feed(line.as_bytes());
        }
        let long_marks = format!("a{}z\r\n\r\n\r\n\r\n\r\n\r\n", "\u{0301}".repeat(100));
        src.feed(long_marks.as_bytes());

        let mut bytes = Vec::new();
        assert!(src.engine.write_history_snapshot(&mut bytes).unwrap());
        let decoded = DecodedHistorySnapshot::decode(&bytes).unwrap();
        // 216 indexed colors plus the combining style.
        assert!(decoded.styles.len() <= 220);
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
}
