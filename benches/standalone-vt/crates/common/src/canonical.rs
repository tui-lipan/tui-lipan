//! Canonical cell, viewport, cursor, and digest types shared across all four engines.
//!
//! Every engine maps its native cell representation into these types for matched
//! viewport/damage observation work and cross-engine digest verification.

pub const ATTR_BOLD: u16 = 1 << 0;
pub const ATTR_ITALIC: u16 = 1 << 1;
pub const ATTR_UNDERLINE: u16 = 1 << 2;
pub const ATTR_DIM: u16 = 1 << 3;
pub const ATTR_INVERSE: u16 = 1 << 4;
pub const ATTR_STRIKEOUT: u16 = 1 << 5;
pub const ATTR_HIDDEN: u16 = 1 << 6;
pub const ATTR_WIDE: u16 = 1 << 7;
pub const ATTR_WIDE_SPACER: u16 = 1 << 8;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CanonicalColor {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

impl CanonicalColor {
    #[inline]
    pub fn mix_hash(self, h: &mut Fnv1a) {
        match self {
            Self::Default => h.write_u8(0),
            Self::Indexed(idx) => {
                h.write_u8(1);
                h.write_u8(idx);
            }
            Self::Rgb(r, g, b) => {
                h.write_u8(2);
                h.write_bytes(&[r, g, b]);
            }
        }
    }
}

/// Compact, allocation-free canonical representation of one terminal cell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CanonicalCell {
    pub ch: char,
    /// FNV-1a hash of trailing combining/cluster scalars, or `0` when none exist.
    pub combining_hash: u64,
    pub attrs: u16,
    pub fg: CanonicalColor,
    pub bg: CanonicalColor,
}

impl Default for CanonicalCell {
    #[inline]
    fn default() -> Self {
        Self {
            ch: ' ',
            combining_hash: 0,
            attrs: 0,
            fg: CanonicalColor::Default,
            bg: CanonicalColor::Default,
        }
    }
}

impl CanonicalCell {
    #[inline]
    pub fn new(
        ch: char,
        combining_hash: u64,
        attrs: u16,
        fg: CanonicalColor,
        bg: CanonicalColor,
    ) -> Self {
        Self {
            ch: if ch == '\0' { ' ' } else { ch },
            combining_hash,
            attrs,
            fg,
            bg,
        }
    }

    #[inline]
    pub fn hash_into(&self, h: &mut Fnv1a) {
        h.write_u32(self.ch as u32);
        h.write_u64(self.combining_hash);
        h.write_u16(self.attrs);
        self.fg.mix_hash(h);
        self.bg.mix_hash(h);
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CanonicalCursor {
    pub row: usize,
    pub col: usize,
    pub visible: bool,
}

/// Persistent host-side viewport mirror used for both full-viewport reads and
/// incremental damage updates.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ViewportMirror {
    pub rows: usize,
    pub cols: usize,
    pub cells: Vec<CanonicalCell>,
    pub cursor: CanonicalCursor,
}

impl ViewportMirror {
    pub fn new(rows: usize, cols: usize) -> Self {
        Self {
            rows,
            cols,
            cells: vec![CanonicalCell::default(); rows * cols],
            cursor: CanonicalCursor::default(),
        }
    }

    #[inline]
    pub fn row_mut(&mut self, row: usize) -> &mut [CanonicalCell] {
        let start = row * self.cols;
        &mut self.cells[start..start + self.cols]
    }

    #[inline]
    pub fn row(&self, row: usize) -> &[CanonicalCell] {
        let start = row * self.cols;
        &self.cells[start..start + self.cols]
    }

    pub fn digest(&self) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u64(self.rows as u64);
        h.write_u64(self.cols as u64);
        h.write_u64(self.cursor.row as u64);
        h.write_u64(self.cursor.col as u64);
        h.write_u8(u8::from(self.cursor.visible));
        for cell in &self.cells {
            cell.hash_into(&mut h);
        }
        h.finish()
    }

    /// Digest of cell glyphs and cursor only (excluding styles) for separating
    /// text parity from style parity when diagnosing differences.
    pub fn text_only_digest(&self) -> u64 {
        let mut h = Fnv1a::new();
        h.write_u64(self.rows as u64);
        h.write_u64(self.cols as u64);
        h.write_u64(self.cursor.row as u64);
        h.write_u64(self.cursor.col as u64);
        h.write_u8(u8::from(self.cursor.visible));
        for cell in &self.cells {
            h.write_u32(cell.ch as u32);
            h.write_u64(cell.combining_hash);
        }
        h.finish()
    }

    /// Find the first differing cell between two mirrors for diagnostic reporting.
    pub fn first_diff(&self, other: &Self) -> Option<String> {
        if self.rows != other.rows || self.cols != other.cols {
            return Some(format!(
                "size mismatch: {}x{} vs {}x{}",
                self.rows, self.cols, other.rows, other.cols
            ));
        }
        if self.cursor != other.cursor {
            return Some(format!(
                "cursor mismatch: {:?} vs {:?}",
                self.cursor, other.cursor
            ));
        }
        for r in 0..self.rows {
            for c in 0..self.cols {
                let a = self.cells[r * self.cols + c];
                let b = other.cells[r * self.cols + c];
                if a != b {
                    return Some(format!("cell ({r},{c}) mismatch: {a:?} vs {b:?}"));
                }
            }
        }
        None
    }
}

/// Deterministic 64-bit FNV-1a hasher.
#[derive(Clone, Copy, Debug)]
pub struct Fnv1a(u64);

impl Default for Fnv1a {
    fn default() -> Self {
        Self::new()
    }
}

impl Fnv1a {
    pub const OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    pub const PRIME: u64 = 0x0000_0100_0000_01b3;

    #[inline]
    pub const fn new() -> Self {
        Self(Self::OFFSET_BASIS)
    }

    #[inline]
    pub fn write_u8(&mut self, b: u8) {
        self.0 ^= u64::from(b);
        self.0 = self.0.wrapping_mul(Self::PRIME);
    }

    #[inline]
    pub fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u8(b);
        }
    }

    #[inline]
    pub fn write_u16(&mut self, v: u16) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    pub fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    pub fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    #[inline]
    pub const fn finish(self) -> u64 {
        self.0
    }
}

#[inline]
pub fn hash_combining_chars(chars: &[char]) -> u64 {
    if chars.is_empty() {
        return 0;
    }
    let mut h = Fnv1a::new();
    for &c in chars {
        h.write_u32(c as u32);
    }
    h.finish()
}

#[inline]
pub fn hash_combining_str_tail(grapheme: &str) -> (char, u64) {
    let mut chars = grapheme.chars();
    let Some(first) = chars.next() else {
        return (' ', 0);
    };
    let mut has_tail = false;
    let mut h = Fnv1a::new();
    for c in chars {
        has_tail = true;
        h.write_u32(c as u32);
    }
    (first, if has_tail { h.finish() } else { 0 })
}

#[inline]
pub fn fnv1a_bytes(bytes: &[u8]) -> u64 {
    let mut h = Fnv1a::new();
    h.write_bytes(bytes);
    h.finish()
}

/// Normalize extracted terminal text for cross-engine comparison:
/// trim trailing whitespace on each line and remove trailing empty lines.
pub fn normalize_text(text: &str) -> String {
    let mut lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Digest of normalized text (trailing spaces per line and trailing blank lines stripped).
pub fn normalized_text_digest(text: &str) -> u64 {
    let norm = normalize_text(text);
    fnv1a_bytes(norm.as_bytes())
}

/// Count non-empty trailing-trimmed logical lines in extracted text.
pub fn non_empty_line_count(text: &str) -> usize {
    let mut lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines.len()
}
