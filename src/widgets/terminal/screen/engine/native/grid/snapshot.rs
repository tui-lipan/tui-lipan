//! Compact binary serialization of NativeEngine history and live viewport rows.
//!
//! Preserves Native's already-compressed in-memory representations (`Full`, `Packed`,
//! and `Patch` referencing shared `Rc<Record>` bases + deduplicated `Rc<Style>` table),
//! eliminating VT escape expansion and client-side VT re-parsing on attach and live sync.
use std::collections::VecDeque;
use std::io::{self, Write};
use std::rc::Rc;

use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::super::super::{CellColor, NamedColor};
use super::super::{Cell, Style};
use super::glyphs::{Dictionary, Packed};
use super::{Content, Grid, Line, NO_EDITS, Record, Run, Saved, used_columns};

const HISTORY_MAGIC: &[u8; 4] = b"TLNH";
const HISTORY_VERSION: u8 = 1;

const MAX_STYLES: usize = 512 * 1024;
const MAX_BASES: usize = 512 * 1024;
const MAX_HISTORY_ROWS: usize = 1_000_000;
const MAX_LINK_BYTES: usize = 64 * 1024;
const MAX_COMBINING: usize = 64;

const ROW_FULL_PLAIN: u8 = 0;
const ROW_FULL_STYLED: u8 = 1;
const ROW_PACKED: u8 = 2;
const ROW_PATCH_ASCII_SAME: u8 = 3;
const ROW_PATCH_ASCII: u8 = 4;
const ROW_PATCH_UNICODE: u8 = 5;
const ROW_WRAPPED_BIT: u8 = 0x80;

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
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

struct StyleInterner<'a> {
    map: FxHashMap<usize, u32>,
    list: Vec<&'a Style>,
}

impl<'a> StyleInterner<'a> {
    fn new() -> Self {
        Self {
            map: FxHashMap::default(),
            list: Vec::new(),
        }
    }

    fn intern(&mut self, style: &'a Option<Rc<Style>>) -> u32 {
        let Some(rc) = style else {
            return 0;
        };
        let key = Rc::as_ptr(rc) as usize;
        if let Some(&id) = self.map.get(&key) {
            return id;
        }
        let id = (self.list.len() + 1) as u32;
        self.list.push(rc.as_ref());
        self.map.insert(key, id);
        id
    }

    fn encode_table(&self, out: &mut Vec<u8>) {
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
                    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
                    out.extend_from_slice(b);
                }
            }
            out.extend_from_slice(&(s.combining.len() as u16).to_le_bytes());
            for &c in &s.combining {
                out.extend_from_slice(&(c as u32).to_le_bytes());
            }
        }
    }
}

fn decode_style_table(cur: &mut Cursor<'_>) -> io::Result<Vec<Rc<Style>>> {
    let count = cur.u32()? as usize;
    if count > MAX_STYLES {
        return Err(invalid("too many styles in snapshot"));
    }
    let mut styles = Vec::with_capacity(count);
    for _ in 0..count {
        let fg = cur.color()?;
        let bg = cur.color()?;
        let underline = match cur.u8()? {
            0 => None,
            1 => Some(cur.color()?),
            _ => return Err(invalid("invalid underline flag")),
        };
        let link_len = cur.u32()? as usize;
        if link_len > MAX_LINK_BYTES {
            return Err(invalid("link too long in snapshot"));
        }
        let link = if link_len == 0 {
            None
        } else {
            let s = std::str::from_utf8(cur.take(link_len)?).map_err(|_| invalid("bad link utf8"))?;
            Some(Rc::<str>::from(s))
        };
        let comb_len = cur.u16()? as usize;
        if comb_len > MAX_COMBINING {
            return Err(invalid("combining sequence too long in snapshot"));
        }
        let mut combining = SmallVec::with_capacity(comb_len);
        for _ in 0..comb_len {
            combining.push(cur.char()?);
        }
        styles.push(Rc::new(Style {
            fg,
            bg,
            underline,
            link,
            combining,
        }));
    }
    Ok(styles)
}

fn resolve_style(styles: &[Rc<Style>], idx: u32) -> io::Result<Option<Rc<Style>>> {
    if idx == 0 {
        return Ok(None);
    }
    styles
        .get((idx - 1) as usize)
        .cloned()
        .map(Some)
        .ok_or_else(|| invalid("style index out of range"))
}

fn encode_record<'a>(
    rec: &'a Record,
    styles: &mut StyleInterner<'a>,
    out: &mut Vec<u8>,
    include_runs: bool,
) {
    let tb = rec.text.as_bytes();
    out.extend_from_slice(&(tb.len() as u32).to_le_bytes());
    out.extend_from_slice(tb);
    if include_runs {
        out.extend_from_slice(&(rec.runs.len() as u16).to_le_bytes());
        for run in &rec.runs {
            out.extend_from_slice(&run.start.to_le_bytes());
            out.extend_from_slice(&run.end.to_le_bytes());
            out.extend_from_slice(&run.flags.to_le_bytes());
            let sid = styles.intern(&run.style);
            out.extend_from_slice(&sid.to_le_bytes());
        }
    }
}

fn decode_record(
    cur: &mut Cursor<'_>,
    styles: &[Rc<Style>],
    cols: usize,
    include_runs: bool,
) -> io::Result<Record> {
    let text_len = cur.u32()? as usize;
    if text_len > cols.saturating_mul(4).max(64) {
        return Err(invalid("record text exceeds column bound"));
    }
    let text_bytes = cur.take(text_len)?;
    let text = std::str::from_utf8(text_bytes)
        .map_err(|_| invalid("invalid utf8 in record"))?
        .to_owned();
    let runs = if include_runs {
        let runs_len = cur.u16()? as usize;
        if runs_len > cols {
            return Err(invalid("too many runs in record"));
        }
        let mut runs = Vec::with_capacity(runs_len);
        for _ in 0..runs_len {
            let start = cur.u16()?;
            let end = cur.u16()?;
            let flags = cur.u16()?;
            let sid = cur.u32()?;
            if start > end || usize::from(end) > cols {
                return Err(invalid("run bounds exceed grid width"));
            }
            runs.push(Run {
                start,
                end,
                flags,
                style: resolve_style(styles, sid)?,
            });
        }
        runs
    } else {
        Vec::new()
    };
    Ok(Record { text, runs })
}

fn flush_buf<W: Write>(buf: &mut Vec<u8>, writer: &mut W) -> io::Result<()> {
    if !buf.is_empty() {
        writer.write_all(buf)?;
        buf.clear();
    }
    Ok(())
}

impl Grid {
    /// Write the grid's entire retained scrollback history (`history` + `dictionary`) in
    /// Native's compact pre-parsed binary format (`TLNH` v1).
    pub(in super::super) fn write_history_snapshot<W: Write>(
        &self,
        writer: &mut W,
    ) -> io::Result<()> {
        let mut styles = StyleInterner::new();
        let mut base_map: FxHashMap<usize, u32> = FxHashMap::default();
        let mut bases: Vec<&Record> = Vec::new();

        // Pass 1: intern all styles (from dictionary, patch bases, and full rows) and patch bases.
        let dict_entries: Vec<(u8, &Cell)> = self.dictionary.iter_slots().collect();
        for &(_, cell) in &dict_entries {
            styles.intern(&cell.style);
        }
        for saved in &self.history {
            match &saved.data {
                Content::Full(rec) => {
                    for run in &rec.runs {
                        styles.intern(&run.style);
                    }
                }
                Content::Packed(_) => {}
                Content::Patch { base, .. } => {
                    let ptr = Rc::as_ptr(base) as usize;
                    if let std::collections::hash_map::Entry::Vacant(e) = base_map.entry(ptr) {
                        let id = bases.len() as u32;
                        e.insert(id);
                        bases.push(base.as_ref());
                        for run in &base.runs {
                            styles.intern(&run.style);
                        }
                    }
                }
            }
        }

        let mut buf = Vec::with_capacity(64 * 1024);
        // Header
        buf.extend_from_slice(HISTORY_MAGIC);
        buf.push(HISTORY_VERSION);
        buf.push(0); // flags
        buf.extend_from_slice(&(self.cols as u16).to_le_bytes());
        buf.extend_from_slice(&(self.history.len() as u32).to_le_bytes());

        // Style table
        styles.encode_table(&mut buf);

        // Dictionary table
        buf.push(dict_entries.len() as u8);
        for &(slot, cell) in &dict_entries {
            buf.push(slot);
            buf.extend_from_slice(&(cell.c as u32).to_le_bytes());
            buf.extend_from_slice(&cell.flags.to_le_bytes());
            let sid = styles.intern(&cell.style);
            buf.extend_from_slice(&sid.to_le_bytes());
        }

        // Base records table
        buf.extend_from_slice(&(bases.len() as u32).to_le_bytes());
        for base in &bases {
            encode_record(base, &mut styles, &mut buf, true);
            if buf.len() >= 60 * 1024 {
                flush_buf(&mut buf, writer)?;
            }
        }

        // History rows
        let mut last_base: Option<u32> = None;
        for saved in &self.history {
            let wrap_bit = if saved.wrapped { ROW_WRAPPED_BIT } else { 0 };
            match &saved.data {
                Content::Full(rec) => {
                    if rec.runs.is_empty() {
                        buf.push(ROW_FULL_PLAIN | wrap_bit);
                        buf.extend_from_slice(&saved.used.to_le_bytes());
                        encode_record(rec, &mut styles, &mut buf, false);
                    } else {
                        buf.push(ROW_FULL_STYLED | wrap_bit);
                        buf.extend_from_slice(&saved.used.to_le_bytes());
                        encode_record(rec, &mut styles, &mut buf, true);
                    }
                }
                Content::Packed(packed) => {
                    let codes = packed.codes();
                    buf.push(ROW_PACKED | wrap_bit);
                    buf.extend_from_slice(&saved.used.to_le_bytes());
                    buf.extend_from_slice(&(codes.len() as u16).to_le_bytes());
                    buf.extend_from_slice(codes);
                }
                Content::Patch { base, edits } => {
                    let bid = base_map[&(Rc::as_ptr(base) as usize)];
                    let n = edits.columns.partition_point(|&c| c != u16::MAX);
                    let all_ascii = edits.chars[..n].iter().all(|c| c.is_ascii());
                    if all_ascii && last_base == Some(bid) {
                        buf.push(ROW_PATCH_ASCII_SAME | wrap_bit);
                        buf.extend_from_slice(&saved.used.to_le_bytes());
                        buf.push(n as u8);
                        for i in 0..n {
                            buf.extend_from_slice(&edits.columns[i].to_le_bytes());
                            buf.push(edits.chars[i] as u8);
                        }
                    } else if all_ascii {
                        buf.push(ROW_PATCH_ASCII | wrap_bit);
                        buf.extend_from_slice(&saved.used.to_le_bytes());
                        buf.extend_from_slice(&bid.to_le_bytes());
                        buf.push(n as u8);
                        for i in 0..n {
                            buf.extend_from_slice(&edits.columns[i].to_le_bytes());
                            buf.push(edits.chars[i] as u8);
                        }
                    } else {
                        buf.push(ROW_PATCH_UNICODE | wrap_bit);
                        buf.extend_from_slice(&saved.used.to_le_bytes());
                        buf.extend_from_slice(&bid.to_le_bytes());
                        buf.push(n as u8);
                        for i in 0..n {
                            buf.extend_from_slice(&edits.columns[i].to_le_bytes());
                            buf.extend_from_slice(&(edits.chars[i] as u32).to_le_bytes());
                        }
                    }
                    last_base = Some(bid);
                }
            }
            if buf.len() >= 60 * 1024 {
                flush_buf(&mut buf, writer)?;
            }
        }
        flush_buf(&mut buf, writer)
    }

    /// Decode a `TLNH` v1 binary snapshot and prepend it before any live rows that have
    /// already scrolled into `self.history`. Returns the number of rows prepended.
    pub(in super::super) fn prepend_history_snapshot(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut cur = Cursor::new(bytes);
        if cur.take(4)? != HISTORY_MAGIC {
            return Err(invalid("bad history snapshot magic"));
        }
        let version = cur.u8()?;
        if version != HISTORY_VERSION {
            return Err(invalid("unsupported history snapshot version"));
        }
        let _flags = cur.u8()?;
        let cols = usize::from(cur.u16()?);
        if cols == 0 || cols != self.cols {
            return Err(invalid("history snapshot width mismatch"));
        }
        let row_count = cur.u32()? as usize;
        if row_count > MAX_HISTORY_ROWS {
            return Err(invalid("history snapshot exceeds maximum rows"));
        }

        let styles = decode_style_table(&mut cur)?;

        let dict_count = usize::from(cur.u8()?);
        if dict_count > 128 {
            return Err(invalid("dictionary exceeds 128 slots"));
        }
        let mut dict_entries = Vec::with_capacity(dict_count);
        for _ in 0..dict_count {
            let slot = cur.u8()?;
            if slot >= 128 {
                return Err(invalid("dictionary slot out of range"));
            }
            let c = cur.char()?;
            let flags = cur.u16()?;
            let sid = cur.u32()?;
            let style = resolve_style(&styles, sid)?;
            dict_entries.push((slot, Cell { c, flags, style }));
        }
        let dictionary = Dictionary::from_slots(dict_entries);

        let base_count = cur.u32()? as usize;
        if base_count > MAX_BASES {
            return Err(invalid("too many patch bases in snapshot"));
        }
        let mut bases = Vec::with_capacity(base_count);
        for _ in 0..base_count {
            bases.push(Rc::new(decode_record(&mut cur, &styles, cols, true)?));
        }

        let mut decoded = VecDeque::with_capacity(row_count.min(self.limit));
        let mut last_base: Option<u32> = None;
        for _ in 0..row_count {
            let tag_byte = cur.u8()?;
            let wrapped = (tag_byte & ROW_WRAPPED_BIT) != 0;
            let kind = tag_byte & !ROW_WRAPPED_BIT;
            let used = cur.u16()?;
            if usize::from(used) > cols {
                return Err(invalid("saved row used exceeds grid width"));
            }
            let data = match kind {
                ROW_FULL_PLAIN => Content::Full(decode_record(&mut cur, &styles, cols, false)?),
                ROW_FULL_STYLED => Content::Full(decode_record(&mut cur, &styles, cols, true)?),
                ROW_PACKED => {
                    let len = usize::from(cur.u16()?);
                    if len > cols {
                        return Err(invalid("packed row exceeds grid width"));
                    }
                    let codes = cur.take(len)?;
                    for &code in codes {
                        if code >= 128 && !dictionary.has_slot(code) {
                            return Err(invalid("packed row references missing dictionary slot"));
                        }
                    }
                    Content::Packed(Packed::from_codes(codes))
                }
                ROW_PATCH_ASCII_SAME | ROW_PATCH_ASCII | ROW_PATCH_UNICODE => {
                    let bid = if kind == ROW_PATCH_ASCII_SAME {
                        last_base.ok_or_else(|| invalid("missing previous base id"))?
                    } else {
                        cur.u32()?
                    };
                    let base = bases
                        .get(bid as usize)
                        .cloned()
                        .ok_or_else(|| invalid("patch base index out of range"))?;
                    last_base = Some(bid);
                    let n = usize::from(cur.u8()?);
                    if n > 6 {
                        return Err(invalid("too many edits in patch row"));
                    }
                    let mut edits = NO_EDITS;
                    for i in 0..n {
                        let col = cur.u16()?;
                        if col >= used {
                            return Err(invalid("patch edit column out of bounds"));
                        }
                        let ch = if kind == ROW_PATCH_UNICODE {
                            cur.char()?
                        } else {
                            let b = cur.u8()?;
                            if !b.is_ascii() {
                                return Err(invalid("non-ascii byte in ascii patch"));
                            }
                            char::from(b)
                        };
                        edits.columns[i] = col;
                        edits.chars[i] = ch;
                    }
                    Content::Patch { base, edits }
                }
                _ => return Err(invalid("unknown history row kind")),
            };
            decoded.push_back(Saved {
                data,
                used,
                wrapped,
            });
        }

        if cur.pos != bytes.len() {
            return Err(invalid("trailing bytes in history snapshot"));
        }

        self.predictor = None;
        if self.limit == 0 {
            return Ok(0);
        }

        let prepended;
        if self.history.is_empty() {
            let drop_n = decoded.len().saturating_sub(self.limit);
            if drop_n > 0 {
                decoded.drain(..drop_n);
            }
            prepended = decoded.len();
            self.history_width = decoded
                .iter()
                .map(Saved::required_width)
                .max()
                .unwrap_or(0);
            self.dictionary = dictionary;
            self.history = decoded;
        } else {
            // Preserve live rows that scrolled off after the viewport seed arrived.
            let old_dict = std::mem::replace(&mut self.dictionary, dictionary);
            let mut tail = std::mem::take(&mut self.history);
            // Materialize any packed rows in the small post-viewport tail so dictionary slots
            // never collide with the snapshot's dictionary.
            for row in &mut tail {
                if matches!(row.data, Content::Packed(_)) {
                    let line = row.decode(self.cols, &old_dict);
                    row.write(&line.cells, row.wrapped);
                }
            }
            let keep_snap = self.limit.saturating_sub(tail.len());
            let drop_n = decoded.len().saturating_sub(keep_snap);
            if drop_n > 0 {
                decoded.drain(..drop_n);
            }
            prepended = decoded.len();
            decoded.append(&mut tail);
            self.history_width = decoded
                .iter()
                .map(Saved::required_width)
                .max()
                .unwrap_or(0);
            self.history = decoded;
            if self.offset > 0 {
                self.offset = self.offset.min(self.history.len());
            }
        }
        Ok(prepended)
    }

    /// Encode selected live rows (`0..self.rows`) into `out` using a self-contained style table.
    pub(in super::super) fn encode_live_rows(&self, dirty_rows: &[u16], out: &mut Vec<u8>) {
        let mut records: Vec<(u16, u16, bool, Record)> = Vec::with_capacity(dirty_rows.len());
        for &y in dirty_rows {
            let yi = usize::from(y);
            let Some(line) = self.live.get(yi) else {
                continue;
            };
            let used = used_columns(&line.cells);
            let mut rec = Record::default();
            rec.write(&line.cells[..used]);
            records.push((y, used as u16, line.wrapped, rec));
        }

        let mut styles = StyleInterner::new();
        for (_, _, _, rec) in &records {
            for run in &rec.runs {
                styles.intern(&run.style);
            }
        }
        styles.encode_table(out);
        out.extend_from_slice(&(records.len() as u16).to_le_bytes());
        for (y, used, wrapped, rec) in &records {
            out.extend_from_slice(&y.to_le_bytes());
            out.extend_from_slice(&used.to_le_bytes());
            let flags = u8::from(*wrapped) | (u8::from(!rec.runs.is_empty()) << 1);
            out.push(flags);
            encode_record(rec, &mut styles, out, !rec.runs.is_empty());
        }
    }

    /// Decode live rows encoded by [`Self::encode_live_rows`] directly into `self.live`.
    /// Returns the list of row indices updated.
    pub(in super::super) fn decode_live_rows(&mut self, bytes: &[u8]) -> io::Result<Vec<u16>> {
        let mut cur = Cursor::new(bytes);
        let styles = decode_style_table(&mut cur)?;
        let count = usize::from(cur.u16()?);
        if count > self.rows {
            return Err(invalid("live diff row count exceeds grid height"));
        }
        let mut updated = Vec::with_capacity(count);
        for _ in 0..count {
            let y = cur.u16()?;
            let yi = usize::from(y);
            if yi >= self.rows {
                return Err(invalid("live diff row index out of range"));
            }
            let used = cur.u16()?;
            if usize::from(used) > self.cols {
                return Err(invalid("live diff used exceeds width"));
            }
            let flags = cur.u8()?;
            let wrapped = (flags & 1) != 0;
            let has_runs = (flags & 2) != 0;
            let rec = decode_record(&mut cur, &styles, self.cols, has_runs)?;
            let mut line: Line = rec.decode(self.cols);
            line.wrapped = wrapped;
            self.live[yi] = line;
            updated.push(y);
        }
        if cur.pos != bytes.len() {
            return Err(invalid("trailing bytes in live rows diff"));
        }
        self.predictor = None;
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use crate::widgets::terminal::{TerminalEngineKind, TerminalScreen};

    fn new_native(rows: u16, cols: u16, scrollback: usize) -> TerminalScreen {
        TerminalScreen::with_engine(TerminalEngineKind::Native, rows, cols, scrollback)
    }

    fn all_text(screen: &TerminalScreen) -> String {
        screen.export_text(0, screen.total_text_lines())
    }

    #[test]
    fn native_history_snapshot_roundtrips_dense_wide_emoji_wrapped_and_live_tail() {
        let mut src = new_native(12, 80, 5000);
        // Mix of dense SGR patches, wide CJK patches, wrapped lines, hyperlinks, and emoji clusters.
        let mut payload = Vec::new();
        payload.extend_from_slice(b"\x1b[?2027h");
        for i in 0..400 {
            let line = format!(
                "\x1b[3{}mjob {:05}\x1b[m \x1b[38;2;{};{};120m{}\x1b[m\r\n",
                i % 7,
                i,
                (i * 3) % 256,
                (i * 7) % 256,
                "x".repeat(60)
            );
            payload.extend_from_slice(line.as_bytes());
        }
        for i in 0..200 {
            let line = format!("wide {:05} {}\r\n", i, "漢字画像認識".repeat(5));
            payload.extend_from_slice(line.as_bytes());
        }
        for i in 0..100 {
            let line = format!("emoji {:05} 👨‍👩‍👧‍👦 👩🏽‍🚀 🏳️‍🌈 ❤️‍🔥\r\n", i);
            payload.extend_from_slice(line.as_bytes());
        }
        // Soft-wrapped long line
        payload.extend_from_slice(format!("wrap {}\r\n", "A".repeat(130)).as_bytes());
        // Hyperlink line
        payload.extend_from_slice(b"\x1b]8;;https://example.com\x1b\\link-text\x1b]8;;\x1b\\\r\n");
        src.process_bytes(&payload);

        let mut vp = Vec::new();
        assert!(src.write_viewport_replay_bytes(&mut vp).unwrap());
        let mut snap = Vec::new();
        assert!(src.write_native_history_snapshot(&mut snap).unwrap());

        // Compare plain replay size vs binary history size
        let full_vt = src.export_replay_bytes();
        assert!(
            snap.len() < full_vt.len(),
            "binary snapshot {} should beat VT replay {}",
            snap.len(),
            full_vt.len()
        );

        // Hydrate a fresh client screen: viewport first, then prepend binary history.
        let mut dst = new_native(12, 80, 5000);
        dst.process_bytes(&vp);
        let prepended = dst.prepend_native_history_snapshot(&snap).unwrap();
        assert!(prepended > 600);

        assert_eq!(all_text(&src), all_text(&dst));
        assert_eq!(src.total_text_lines(), dst.total_text_lines());
        // Verify bit-for-bit identical history snapshot & rendered viewport!
        let mut snap_dst = Vec::new();
        assert!(dst.write_native_history_snapshot(&mut snap_dst).unwrap());
        assert_eq!(snap, snap_dst);
        assert_eq!(src.snapshot(), dst.snapshot());

        // Now test post-viewport live output arriving BEFORE history prepend!
        let mut dst2 = new_native(12, 80, 5000);
        dst2.process_bytes(&vp);
        let live_tail = b"after-1\r\nafter-2\r\nafter-3\r\n";
        src.process_bytes(live_tail);
        dst2.process_bytes(live_tail);
        dst2.prepend_native_history_snapshot(&snap).unwrap();
        assert_eq!(all_text(&src), all_text(&dst2));
        assert_eq!(src.snapshot(), dst2.snapshot());
    }

    #[test]
    fn native_viewport_diff_syncs_dirty_rows_and_alt_screen() {
        let mut srv = new_native(10, 40, 1000);
        let mut cli = new_native(10, 40, 1000);

        srv.process_bytes(b"line 1\r\n\x1b[32mgreen line\x1b[m\r\nprompt> ");
        let diff1 = srv.export_native_viewport_diff(true).unwrap();
        let m1 = cli.apply_native_viewport_diff(&diff1).unwrap();
        assert!(m1.is_visual());
        assert_eq!(srv.snapshot(), cli.snapshot());

        // Single-row incremental update
        srv.process_bytes(b"abc");
        let diff2 = srv.export_native_viewport_diff(false).unwrap();
        assert!(diff2.len() < 128, "single-row diff should be tiny: {}B", diff2.len());
        let m2 = cli.apply_native_viewport_diff(&diff2).unwrap();
        assert!(m2.is_visual());
        assert_eq!(srv.snapshot(), cli.snapshot());

        // Alt screen switch
        srv.process_bytes(b"\x1b[?1049h\x1b[2J\x1b[HALT SCREEN");
        let diff3 = srv.export_native_viewport_diff(false).unwrap();
        cli.apply_native_viewport_diff(&diff3).unwrap();
        assert_eq!(srv.snapshot(), cli.snapshot());
    }

    #[test]
    fn malformed_native_snapshots_return_error_without_panicking() {
        let mut dst = new_native(10, 40, 100);
        assert!(dst.prepend_native_history_snapshot(b"").is_err());
        assert!(dst.prepend_native_history_snapshot(b"TLNH\x01\x00").is_err());
        assert!(dst.apply_native_viewport_diff(b"TLVD\x01\x00").is_err());
    }
}
