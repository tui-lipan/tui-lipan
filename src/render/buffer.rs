//! Row-major paint target. Store widths at write time, including widths supplied by a PTY.
//! Cell-local effects can edit symbols directly. Finish those writes with `normalize` before
//! the affected rows enter the retained frame.

use std::ops::{Index, IndexMut, Range};
use std::sync::Arc;

use unicode_segmentation::{Graphemes, UnicodeSegmentation};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::layout::{Position, Rect};
use super::style::{Color, Modifier, Style};
use super::text::{Line, Span};
use crate::capture::UnderlineStyle;
use crate::host::Hyperlink;

// Validate the single-byte glyphs once at compile time. Hosts and captures
// read these strings for every cell, including blank ones.
const ASCII: [&str; 128] = {
    const BYTES: [[u8; 1]; 128] = {
        let mut bytes = [[0]; 128];
        let mut i = 0;
        while i < bytes.len() {
            bytes[i] = [i as u8];
            i += 1;
        }
        bytes
    };
    let mut symbols = [""; 128];
    let mut i = 0;
    while i < symbols.len() {
        if let Ok(symbol) = std::str::from_utf8(&BYTES[i]) {
            symbols[i] = symbol;
        }
        i += 1;
    }
    symbols
};

// Keep the common case small. Cloning long emoji clusters or graphics payloads shares their bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Glyph {
    Ascii(u8),
    Cjk([u8; 3]),
    Inline {
        bytes: [u8; 14],
        len: u8,
    },
    Long(Arc<String>),
    #[cfg(feature = "image")]
    Command(Arc<String>),
}

impl Glyph {
    const SPACE: Self = Self::Ascii(b' ');

    fn new(symbol: &str) -> Self {
        if let [byte] = symbol.as_bytes() {
            return Self::Ascii(*byte);
        }
        if let [a, b, c] = symbol.as_bytes()
            && crate::style::ansi::is_cjk_double_width(symbol)
        {
            return Self::Cjk([*a, *b, *c]);
        }
        let mut bytes = [b' '; 14];
        if symbol.len() > bytes.len() {
            return Self::Long(Arc::new(symbol.to_owned()));
        }
        bytes[..symbol.len()].copy_from_slice(symbol.as_bytes());
        Self::Inline {
            bytes,
            len: symbol.len() as u8,
        }
    }
    fn as_str(&self) -> &str {
        match self {
            Self::Ascii(byte) => ASCII[usize::from(*byte)],
            Self::Cjk(bytes) => std::str::from_utf8(bytes).unwrap_or_default(),
            Self::Inline { bytes, len } => {
                std::str::from_utf8(&bytes[..usize::from(*len)]).unwrap_or_default()
            }
            Self::Long(text) => text,
            #[cfg(feature = "image")]
            Self::Command(text) => text,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Occupancy {
    Lead(u16),
    Continuation(u16),
}

/// Output instructions used by native graphics. They do not determine glyph width.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Output {
    #[default]
    Normal,
    Skip,
    #[cfg(feature = "terminal-core-images")]
    Force,
    #[cfg(feature = "image")]
    Underlay(Box<Cell>),
    #[cfg(feature = "image")]
    Command(Box<Cell>),
}

#[derive(Debug, Eq)]
pub(crate) struct Cell {
    glyph: Glyph,
    occupancy: Occupancy,
    pub fg: Color,
    pub bg: Color,
    pub modifier: Modifier,
    pub underline_color: Color,
    pub underline: UnderlineStyle,
    pub pane_color: bool,
    pub link: Option<Arc<Hyperlink>>,
    pub transparent: bool,
    /// A visible background pulse needs a concrete color even at its trough.
    pub solid_background: bool,
}

impl PartialEq for Cell {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        // Scan the ordinary case in the damage loop. Keep linked cells
        // and multi-byte glyphs on the general comparison path.
        if let (Glyph::Ascii(a), Glyph::Ascii(b), None, None) =
            (&self.glyph, &other.glyph, &self.link, &other.link)
        {
            return a == b && self.same_attributes(other);
        }
        self.same_extended(other)
    }
}

impl Cell {
    #[inline(never)]
    fn same_extended(&self, other: &Self) -> bool {
        self.glyph == other.glyph && self.same_attributes(other) && self.link == other.link
    }

    #[inline(always)]
    fn same_attributes(&self, other: &Self) -> bool {
        self.same_paint_attributes(other)
            && self.transparent == other.transparent
            && self.underline == other.underline
            && self.underline_color == other.underline_color
            && self.pane_color == other.pane_color
    }
}

impl Clone for Cell {
    fn clone(&self) -> Self {
        Self {
            glyph: self.glyph.clone(),
            link: self.link.clone(),
            ..*self
        }
    }

    fn clone_from(&mut self, source: &Self) {
        // Retaining a painted row usually copies unlinked ASCII, including blanks.
        // Keep the shared glyph and link clones out of that inner loop.
        if let (Glyph::Ascii(byte), None) = (&source.glyph, &source.link) {
            *self = Self {
                glyph: Glyph::Ascii(*byte),
                link: None,
                ..*source
            };
        } else {
            *self = source.clone();
        }
    }
}

impl Default for Cell {
    fn default() -> Self {
        Self::EMPTY
    }
}

pub(crate) fn glyph_width(symbol: &str) -> u16 {
    if symbol.len() == 1 {
        return 1;
    }
    u16::try_from(symbol.width()).unwrap_or(u16::MAX)
}

/// A contiguous run of single-column bytes or one indivisible Unicode cluster.
pub(super) enum TextRun<'a> {
    Ascii(&'a [u8]),
    Cluster(&'a str, u16),
}

impl<'a> TextRun<'a> {
    #[inline]
    pub(super) fn next(text: &mut Graphemes<'a>, limit: u16) -> Option<Self> {
        if limit == 0 {
            return None;
        }
        loop {
            let rest = text.as_str();
            let bytes = rest.as_bytes();
            if matches!(bytes.first(), Some(b' '..=b'~')) {
                // The final ASCII base before a non-ASCII byte may belong to a larger
                // cluster, even if its combining mark falls beyond the column limit.
                let count = usize::from(limit).min(bytes.len());
                let len = bytes[..(count + 1).min(bytes.len())]
                    .iter()
                    .position(|b| !matches!(b, b' '..=b'~'))
                    .map_or(count, |i| i.saturating_sub(1));
                if len > 0 {
                    *text = rest[len..].graphemes(true);
                    return Some(Self::Ascii(&bytes[..len]));
                }
            }
            let symbol = text.next()?;
            let first = symbol.chars().next()?;
            let width = if first.len_utf8() == symbol.len() {
                // A control character has no display width.
                first.width().unwrap_or_default() as u16
            } else if symbol.chars().any(char::is_control) {
                continue;
            } else {
                glyph_width(symbol)
            };
            if width > 0 {
                return Some(Self::Cluster(symbol, width));
            }
        }
    }

    pub(super) fn width(&self) -> u16 {
        match self {
            Self::Ascii(bytes) => bytes.len() as u16,
            Self::Cluster(_, width) => *width,
        }
    }
}

impl Cell {
    pub const EMPTY: Self = Self {
        glyph: Glyph::SPACE,
        occupancy: Occupancy::Lead(1),
        fg: Color::Reset,
        bg: Color::Reset,
        modifier: Modifier::empty(),
        underline_color: Color::Reset,
        underline: UnderlineStyle::Single,
        pane_color: false,
        link: None,
        transparent: false,
        solid_background: false,
    };

    // Only these four style channels can change on an empty cell. Keep
    // occupancy, links and flags constant in the inner loops of large fills.
    #[inline(always)]
    fn styled_ascii(byte: u8, style: Style) -> Self {
        Self {
            glyph: Glyph::Ascii(byte),
            fg: style.fg.unwrap_or(Color::Reset),
            bg: style.bg.unwrap_or(Color::Reset),
            underline_color: style.underline_color.unwrap_or(Color::Reset),
            modifier: style.add_modifier - style.sub_modifier,
            ..Self::EMPTY
        }
    }

    pub fn new(symbol: &str) -> Self {
        let mut cell = Self::EMPTY;
        cell.set_symbol(symbol);
        cell
    }
    pub fn reset(&mut self) {
        *self = Self::EMPTY;
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn ascii(&self) -> Option<u8> {
        match self.glyph {
            Glyph::Ascii(byte) => Some(byte),
            _ => None,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn cjk(&self) -> Option<&[u8; 3]> {
        match &self.glyph {
            Glyph::Cjk(bytes) => Some(bytes),
            _ => None,
        }
    }

    pub fn symbol(&self) -> &str {
        self.glyph.as_str()
    }
    pub fn width(&self) -> u16 {
        match self.occupancy {
            Occupancy::Lead(width) => width,
            Occupancy::Continuation(_) => 0,
        }
    }
    pub fn offset(&self) -> u16 {
        match self.occupancy {
            Occupancy::Lead(_) => 0,
            Occupancy::Continuation(offset) => offset,
        }
    }
    #[cfg(feature = "image")]
    pub fn replace_glyph(&mut self, symbol: &str) {
        self.glyph = Glyph::new(symbol);
    }
    pub fn set_symbol(&mut self, symbol: &str) -> &mut Self {
        self.set_symbol_width(symbol, glyph_width(symbol))
    }
    pub fn set_symbol_width(&mut self, symbol: &str, width: u16) -> &mut Self {
        self.set_glyph(Glyph::new(symbol), width.max(1))
    }
    pub(super) fn copy_glyph_from(&mut self, source: &Self) {
        self.set_glyph(source.glyph.clone(), source.width().max(1));
    }
    fn set_glyph(&mut self, glyph: Glyph, width: u16) -> &mut Self {
        self.glyph = glyph;
        self.transparent = false;
        self.occupancy = Occupancy::Lead(width);
        self.link = None;
        self
    }
    pub fn set_char(&mut self, ch: char) -> &mut Self {
        self.set_symbol_width(ch.encode_utf8(&mut [0; 4]), ch.width().unwrap_or(1) as u16)
    }
    #[cfg(any(test, feature = "image"))]
    pub fn set_fg(&mut self, color: Color) -> &mut Self {
        self.fg = color;
        self
    }
    pub fn set_bg(&mut self, color: Color) -> &mut Self {
        self.bg = color;
        self.solid_background = false;
        self.transparent = false;
        self
    }
    pub fn set_style(&mut self, style: Style) -> &mut Self {
        if let Some(color) = style.fg {
            self.fg = color;
        }
        if let Some(color) = style.bg {
            self.bg = color;
            self.solid_background &= style.blends_background;
            self.transparent = false;
        }
        if let Some(color) = style.underline_color {
            self.underline_color = color;
            self.pane_color = false;
        }
        if (style.add_modifier | style.sub_modifier).contains(Modifier::UNDERLINED) {
            self.underline = UnderlineStyle::Single;
        }
        self.modifier.insert(style.add_modifier);
        self.modifier.remove(style.sub_modifier);
        self
    }
    pub fn terminal_underline_color(&self) -> Color {
        if self.pane_color {
            Color::Reset
        } else {
            self.underline_color
        }
    }

    // Shared by full logical equality and the terminal's narrower output comparison.
    #[inline(always)]
    fn same_paint_attributes(&self, other: &Self) -> bool {
        self.occupancy == other.occupancy
            && self.fg == other.fg
            && self.bg == other.bg
            && self.modifier == other.modifier
            && self.solid_background == other.solid_background
    }

    // A conservative shortcut for scanning a plain run. The caller must
    // use same_output at the first mismatch, including on styled text.
    #[cfg(not(target_arch = "wasm32"))]
    #[inline]
    pub(crate) fn same_plain_output(&self, other: &Self) -> bool {
        let (Glyph::Ascii(a), Glyph::Ascii(b)) = (&self.glyph, &other.glyph) else {
            return false;
        };
        (a == b)
            & (self.fg == Color::Reset)
            & (other.fg == Color::Reset)
            & (self.bg == Color::Reset)
            & (other.bg == Color::Reset)
            & (self.underline_color == Color::Reset)
            & (other.underline_color == Color::Reset)
            & (self.occupancy == other.occupancy)
            & (self.modifier == other.modifier)
            & (self.solid_background == other.solid_background)
    }

    // Reset stays Reset even when the pane owns the underline color.
    #[inline]
    pub(crate) fn same_output(&self, other: &Self) -> bool {
        let same_glyph = match (&self.glyph, &other.glyph) {
            (Glyph::Ascii(a), Glyph::Ascii(b)) => a == b,
            _ => self.glyph == other.glyph,
        };
        same_glyph && self.same_output_style(other)
    }
    #[inline]
    fn same_output_style(&self, other: &Self) -> bool {
        self.same_paint_attributes(other)
            && ((self.underline_color == Color::Reset && other.underline_color == Color::Reset)
                || self.terminal_underline_color() == other.terminal_underline_color())
    }
}

/// A run of unlinked, opaque, single-column ASCII cells with the same
/// attributes. Columns are relative to the grid origin.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct AsciiRow {
    uniform: Range<u16>,
    // A padded label has a second uniform run from column zero up to the
    // blank suffix. Its bytes and both styles are known, so a fresh paint
    // can reuse the prefix as well as the padding.
    padded: bool,
}

impl AsciiRow {
    fn run(uniform: Range<u16>) -> Self {
        Self {
            uniform,
            padded: false,
        }
    }

    /// After an arbitrary edit only the ordinary run may survive.
    fn edit(&mut self) -> &mut Range<u16> {
        self.padded = false;
        &mut self.uniform
    }
}

#[derive(Clone, Debug, Default, Eq)]
pub(crate) struct Buffer {
    pub area: Rect,
    content: Vec<Cell>,
    rows: Vec<AsciiRow>,
    // Keep these bytes in sync or invalidate the run before mutating cells.
    // Bytes outside tracked runs are stale and must never be compared.
    ascii: Vec<u8>,
    // Allocated only for protocol graphics, never compared as logical cell content.
    graphics: Vec<Vec<Output>>,
}

impl PartialEq for Buffer {
    fn eq(&self, other: &Self) -> bool {
        self.area == other.area && self.content == other.content && self.graphics == other.graphics
    }
}

/// Drop equal 16-byte chunks at either edge of a printable run.
/// Return a conservative range for the remaining writes or comparisons.
fn changed_bytes(old: &[u8], new: &[u8]) -> Range<usize> {
    debug_assert_eq!(old.len(), new.len());
    if old == new {
        return 0..0;
    }
    let first = old
        .as_chunks::<16>()
        .0
        .iter()
        .zip(new.as_chunks::<16>().0)
        .take_while(|(a, b)| a == b)
        .count()
        * 16;
    let last = old[first..]
        .rchunks_exact(16)
        .zip(new[first..].rchunks_exact(16))
        .take_while(|(a, b)| a == b)
        .count()
        * 16;
    first..old.len() - last
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum AsciiDamage {
    All,
    Inspect(Range<usize>),
}

impl Buffer {
    /// One printable byte per column, with the first cell's attributes throughout.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ascii_row(&self, y: u16) -> Option<&[u8]> {
        let row = usize::from(y - self.area.y);
        let width = usize::from(self.area.width);
        if self.rows.get(row)?.uniform != (0..self.area.width) {
            return None;
        }
        Some(&self.ascii[row * width..(row + 1) * width])
    }

    /// Compare the styles and exact bytes of the uniform ASCII suffix.
    /// Only skip inspecting prefix cells when both rows have tracked labels.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ascii_damage(&self, other: &Self, row: usize) -> Option<AsciiDamage> {
        debug_assert_eq!(self.area, other.area);
        let old_row = self.rows.get(row)?;
        let a = &old_row.uniform;
        let new_row = other.rows.get(row)?;
        let b = &new_row.uniform;
        if a.end != self.area.width || b.end != self.area.width || a.is_empty() || b.is_empty() {
            return None;
        }
        let start = usize::from(a.start.max(b.start));
        let base = row * usize::from(self.area.width);
        let pos = base + start;
        if !self.content[pos].same_output_style(&other.content[pos]) {
            return (start == 0).then_some(AsciiDamage::All);
        }
        if old_row.padded && new_row.padded && a.start == b.start {
            let prefix = base..pos;
            return Some(AsciiDamage::Inspect(
                if self.content[base].same_output_style(&other.content[base]) {
                    changed_bytes(&self.ascii[prefix.clone()], &other.ascii[prefix])
                } else {
                    0..start
                },
            ));
        }
        let bytes = pos..base + usize::from(self.area.width);
        let old = &self.ascii[bytes.clone()];
        let new = &other.ascii[bytes];
        let changes = changed_bytes(old, new);
        // Test a dense redraw in parallel on the compact bytes. Avoid a
        // second pass over the old cells in the terminal output loop.
        if start == 0
            && changes.len() == old.len()
            && old
                .iter()
                .zip(new)
                .fold(true, |different, (a, b)| different & (a != b))
        {
            return Some(AsciiDamage::All);
        }
        let left = if start == 0 { changes.start } else { 0 };
        Some(AsciiDamage::Inspect(left..start + changes.end))
    }

    /// Matching bytes and one style per run make the intersection either
    /// entirely equal or entirely different. Otherwise compare full cells.
    pub(crate) fn shared_run(&self, other: &Self, row: usize) -> Range<u16> {
        debug_assert_eq!(self.area, other.area);
        let (Some(a), Some(b)) = (self.rows.get(row), other.rows.get(row)) else {
            return 0..0;
        };
        let shared = a.uniform.start.max(b.uniform.start)..a.uniform.end.min(b.uniform.end);
        if shared.is_empty() {
            return 0..0;
        }
        let base = row * usize::from(self.area.width);
        let bytes = base + usize::from(shared.start)..base + usize::from(shared.end);
        if self.ascii[bytes.clone()] == other.ascii[bytes] {
            shared
        } else {
            0..0
        }
    }

    /// Keep a known run in a neighboring pane when the write misses it.
    fn invalidate_columns(&mut self, x: u16, y: u16, width: u16) {
        if let Some(run) = self
            .rows
            .get_mut(usize::from(y - self.area.y))
            .map(AsciiRow::edit)
        {
            let left = x - self.area.x;
            if left < run.end && left + width > run.start {
                *run = 0..0;
            }
        }
    }

    /// Fresh paints can reuse tracked cells in recycled storage. A raw
    /// mutation clears the runs, so restart tracking after such a paint.
    pub(super) fn track_uniform_rows(&mut self) {
        self.rows
            .resize(usize::from(self.area.height), AsciiRow::default());
        self.ascii.resize(self.content.len(), b' ');
    }

    pub(crate) fn as_slice(&self) -> &[Cell] {
        &self.content
    }

    pub(crate) fn as_mut_slice(&mut self) -> &mut [Cell] {
        self.rows.clear();
        &mut self.content
    }

    pub fn empty(area: Rect) -> Self {
        let mut buf = Self::default();
        buf.resize(area);
        buf
    }
    pub fn reset(&mut self) {
        self.reset_graphics();
        if !self.rows.is_empty() {
            self.rows.fill(AsciiRow::run(0..self.area.width));
            self.ascii.fill(b' ');
        }
        self.content.fill_with(Cell::default);
    }

    pub(crate) fn reset_graphics(&mut self) {
        for row in &mut self.graphics {
            row.clear();
        }
    }

    /// Initialize the remaining full rows except the interior that a
    /// bordered frame is about to replace. Fill across row boundaries.
    pub(super) fn fill_outside(&mut self, first: u16, interior: Rect, style: Style) {
        if interior.is_empty() && !self.rows.is_empty() {
            for y in first..self.area.bottom() {
                if !self.reuse_ascii_row(y, "", style, Style::default()) {
                    self.paint_blanks(Rect::new(self.area.x, y, self.area.width, 1), style, false);
                }
            }
            return;
        }
        // Most viewport fills set just the background. Keep the other
        // channels constant across the hot loop, as in reset_outside.
        if style.fg.is_none() && style.underline_color.is_none() && style.add_modifier.is_empty() {
            let bg = style.bg.unwrap_or(Color::Reset);
            self.fill_remaining(first, interior, || Cell { bg, ..Cell::EMPTY });
        } else {
            self.fill_remaining(first, interior, || Cell::styled_ascii(b' ', style));
        }
    }

    pub(super) fn reset_outside(&mut self, interior: Rect) {
        self.reset_graphics();
        self.fill_remaining(self.area.y, interior, Cell::default);
    }

    fn fill_remaining(&mut self, first: u16, interior: Rect, blank: impl Fn() -> Cell) {
        if let Some(tail) = self.rows.get_mut(usize::from(first - self.area.y)..) {
            tail.fill(AsciiRow::default());
        }
        let mut start = self.index_of(self.area.x, first);
        for y in first.max(interior.y)..interior.bottom() {
            let end = self.index_of(interior.x, y);
            self.content[start..end].fill_with(&blank);
            start = end + usize::from(interior.width);
        }
        self.content[start..].fill_with(blank);
    }

    pub fn resize(&mut self, area: Rect) {
        self.area = area;
        self.graphics.clear();
        self.rows.clear();
        self.content.clear();
        self.content.resize_with(
            usize::from(area.width) * usize::from(area.height),
            Cell::default,
        );
        self.rows.resize(
            usize::from(self.area.height),
            AsciiRow::run(0..self.area.width),
        );
        self.ascii.clear();
        self.ascii.resize(self.content.len(), b' ');
    }
    pub fn index_of(&self, x: u16, y: u16) -> usize {
        usize::from(y - self.area.y) * usize::from(self.area.width) + usize::from(x - self.area.x)
    }
    pub fn cell(&self, point: impl Into<Position>) -> Option<&Cell> {
        let p = point.into();
        self.area.contains(p).then(|| &self[p])
    }
    pub fn cell_mut(&mut self, point: impl Into<Position>) -> Option<&mut Cell> {
        let p = point.into();
        self.area.contains(p).then(|| &mut self[p])
    }
    pub fn set_style(&mut self, area: Rect, style: Style) {
        let area = self.area.intersection(area);
        if area.is_empty() || style == Style::default() {
            return;
        }
        for y in area.y..area.bottom() {
            self.invalidate_columns(area.x, y, area.width);
            let start = self.index_of(area.x, y);
            for cell in &mut self.content[start..start + usize::from(area.width)] {
                cell.set_style(style);
            }
        }
    }

    /// Erase the entire old glyph when either edge of a write lands inside it.
    fn clear_crossing(&mut self, x: u16, y: u16) {
        let offset = self[(x, y)].offset();
        if offset == 0 {
            return;
        }
        let start = x.saturating_sub(offset).max(self.area.x);
        let end = start
            .saturating_add(self[(start, y)].width())
            .min(self.area.right());
        // A direct edit can narrow the lead before normalization repairs
        // the old continuation. Keep the replacement if it ends before x.
        if x >= end {
            return;
        }
        for col in start..end {
            self[(col, y)].set_symbol(" ");
        }
    }

    pub fn put(&mut self, x: u16, y: u16, symbol: &str, width: u16, style: Style) {
        if width == 0 || !self.area.contains((x, y).into()) || width > self.area.right() - x {
            return;
        }
        self.clear_crossing(x, y);
        if x + width < self.area.right() {
            self.clear_crossing(x + width, y);
        }
        self[(x, y)]
            .set_symbol_width(symbol, width)
            .set_style(style);
        for offset in 1..width {
            let cell = &mut self[(x + offset, y)];
            cell.reset();
            cell.occupancy = Occupancy::Continuation(offset);
        }
    }

    pub(super) fn repeat_symbol(
        &mut self,
        positions: impl Iterator<Item = (u16, u16)>,
        symbol: &str,
        fg: Option<Color>,
    ) {
        let glyph = Glyph::new(symbol);
        let width = glyph_width(symbol).max(1);
        for pos @ (x, y) in positions {
            // A border can cross an existing glyph on either side. Keep the
            // precomputed symbol on the common single-column path.
            if self[pos].width() != 1 {
                self.clear_crossing(x, y);
                if x + 1 < self.area.right() {
                    self.clear_crossing(x + 1, y);
                }
            }
            let cell = self[pos].set_glyph(glyph.clone(), width);
            if let Some(color) = fg {
                cell.fg = color;
            }
        }
    }

    /// One printable byte per cell, already limited to the right edge.
    fn write_ascii(&mut self, x: u16, y: u16, bytes: &[u8], style: Style) {
        let right = x + bytes.len() as u16;
        let left = self.area.x.max(x);
        if left >= right || !(self.area.y..self.area.bottom()).contains(&y) {
            return;
        }

        // A contiguous overwrite only splits old glyphs at its two edges.
        self.clear_crossing(left, y);
        if right < self.area.right() {
            self.clear_crossing(right, y);
        }
        let start = self.index_of(left, y);
        let visible = &bytes[usize::from(left - x)..];
        // An unstyled write replaces only the glyph in an existing run.
        // On mixed rows keep the full cell update, including occupancy,
        // transparency and links.
        if style == Style::default()
            && let Some(run) = self
                .rows
                .get_mut(usize::from(y - self.area.y))
                .map(AsciiRow::edit)
            && left - self.area.x >= run.start
            && right - self.area.x <= run.end
        {
            let old = &mut self.ascii[start..start + visible.len()];
            let changed = changed_bytes(old, visible);
            if !changed.is_empty() {
                old[changed.clone()].copy_from_slice(&visible[changed.clone()]);
                for (cell, &byte) in self.content[start + changed.start..start + changed.end]
                    .iter_mut()
                    .zip(&visible[changed])
                {
                    cell.glyph = Glyph::Ascii(byte);
                }
            }
            return;
        }
        self.invalidate_columns(left, y, visible.len() as u16);
        let cells = &mut self.content[start..start + visible.len()];
        if style == Style::default() {
            for (cell, &byte) in cells.iter_mut().zip(visible) {
                cell.set_glyph(Glyph::Ascii(byte), 1);
            }
        } else {
            for (cell, &byte) in cells.iter_mut().zip(visible) {
                cell.set_glyph(Glyph::Ascii(byte), 1).set_style(style);
            }
        }
    }

    /// Adjacent CJK letters have independent two-column cells. Keep the final
    /// base for grapheme segmentation if an unclassified character follows it,
    /// even beyond the clip (combining marks, variation selectors, Hangul).
    fn write_cjk(&mut self, x: u16, y: u16, text: &str, limit: u16, style: Style) -> u16 {
        let mut tail = text;
        let mut count = 0u16;
        while count <= limit / 2
            && let Some(letter) = tail.get(..3)
            && crate::style::ansi::is_cjk_double_width(letter)
        {
            count += 1;
            tail = &tail[3..];
        }
        if tail.as_bytes().first().is_some_and(|b| !b.is_ascii()) {
            count = count.saturating_sub(1);
        }
        count = count.min(limit / 2);
        if count == 0 {
            return 0;
        }
        let width = count * 2;
        self.invalidate_columns(x, y, width);
        self.clear_crossing(x, y);
        let mut start = self.index_of(x, y);
        let letters = text.as_bytes().as_chunks::<3>().0;
        let mut edge = x;
        let right = self.area.right();
        let patch = style != Style::default();
        for &bytes in &letters[..usize::from(count)] {
            edge += 2;
            // Keep the same edge-repair order as individual puts. Direct
            // glyph edits can leave stale continuations until normalization.
            if edge < right && self.content[start + 2].offset() != 0 {
                self.clear_crossing(edge, y);
            }
            let [lead, continuation] = self.content[start..]
                .first_chunk_mut()
                .expect("clipped CJK letter must fit both columns");
            lead.set_glyph(Glyph::Cjk(bytes), 2);
            if patch {
                lead.set_style(style);
            }
            *continuation = Cell {
                occupancy: Occupancy::Continuation(1),
                ..Cell::EMPTY
            };
            start += 2;
        }
        count
    }

    #[inline]
    pub(super) fn put_run(&mut self, x: u16, y: u16, run: TextRun<'_>, style: Style) {
        match run {
            TextRun::Ascii(bytes) => self.write_ascii(x, y, bytes, style),
            TextRun::Cluster(symbol, width) => self.put(x, y, symbol, width, style),
        }
    }

    pub fn set_stringn(
        &mut self,
        mut x: u16,
        y: u16,
        text: impl AsRef<str>,
        limit: usize,
        style: Style,
    ) -> (u16, u16) {
        let end = self
            .area
            .right()
            .min(x.saturating_add(u16::try_from(limit).unwrap_or(u16::MAX)));
        let text = text.as_ref();
        let bytes = text.as_bytes();
        // Only scan a whole span if it fits. The non-short-circuit reduction
        // lets the compiler check printable bytes in parallel.
        if bytes.len() <= usize::from(end.saturating_sub(x))
            && bytes
                .iter()
                .fold(true, |ok, b| ok & matches!(b, b' '..=b'~'))
        {
            self.write_ascii(x, y, bytes, style);
            return (x + bytes.len() as u16, y);
        }
        let mut text = text.graphemes(true);
        while x < end {
            let rest = text.as_str();
            if rest.as_bytes().first().is_some_and(|b| !b.is_ascii())
                && self.area.contains((x, y).into())
            {
                let count = self.write_cjk(x, y, rest, end - x, style);
                if count != 0 {
                    text = rest[usize::from(count) * 3..].graphemes(true);
                    x += count * 2;
                    continue;
                }
            }
            let Some(run) = TextRun::next(&mut text, end - x) else {
                break;
            };
            let width = run.width();
            if width > end - x {
                break;
            }
            self.put_run(x, y, run, style);
            x += width;
        }
        (x, y)
    }
    pub fn set_span(&mut self, x: u16, y: u16, span: &Span<'_>, limit: u16) -> (u16, u16) {
        self.set_stringn(x, y, &span.content, usize::from(limit), span.style)
    }
    pub fn set_line(&mut self, mut x: u16, y: u16, line: &Line<'_>, limit: u16) -> (u16, u16) {
        let end = x.saturating_add(limit);
        for span in &line.spans {
            (x, _) = self.set_stringn(
                x,
                y,
                &span.content,
                usize::from(end - x),
                line.style.patch(span.style),
            );
            if x == end {
                break;
            }
        }
        (x, y)
    }
    #[cfg(test)]
    pub fn set_string(&mut self, x: u16, y: u16, text: &str, style: Style) -> (u16, u16) {
        self.set_stringn(x, y, text, usize::MAX, style)
    }
    #[cfg(test)]
    pub fn with_lines<const N: usize>(lines: [&str; N]) -> Self {
        let width = lines
            .iter()
            .map(|line| line.width())
            .max()
            .unwrap_or_default() as u16;
        let mut buf = Self::empty(Rect::new(0, 0, width, N as u16));
        for (y, line) in lines.into_iter().enumerate() {
            buf.set_string(0, y as u16, line, Style::default());
        }
        buf
    }

    /// Finalize rows after direct cell edits or compositing. A clipped lead is never sent as a
    /// wrapping character. A continuation whose lead was erased becomes an ordinary blank.
    pub fn normalize(&mut self, area: Rect) {
        let area = self.area.intersection(area);
        if area.is_empty() {
            return;
        }
        let left = usize::from(area.x - self.area.x);
        let right = usize::from(area.right() - self.area.x);
        for y in area.y..area.bottom() {
            let begin = self.index_of(self.area.x, y);
            let row = &mut self.content[begin..begin + usize::from(self.area.width)];
            let mut x = 0;
            let tracked = self.rows.get_mut(usize::from(y - self.area.y));
            if tracked.as_ref().is_some_and(|row| row.padded) {
                continue;
            }
            let mut run = tracked.map(|row| &mut row.uniform);
            if let Some(run) = run.as_deref_mut()
                && !Range::is_empty(run)
                && usize::from(run.start) < right
            {
                // A custom glyph edit left of the run can consume its first
                // columns. Resume beyond both the glyph and the ASCII run.
                x = Self::normalize_until(row, 0, left, usize::from(run.start));
                run.start = run.end.min(x as u16);
                x = x.max(usize::from(run.end));
            }
            // A partial normalization can still turn cells just beyond
            // the right edge into continuations of a newly widened glyph.
            let reach = Self::normalize_until(row, x, left, right);
            if reach > right
                && let Some(run) = run
                && usize::from(run.start) >= right
                && usize::from(run.start) < reach
            {
                *run = 0..0;
            }
        }
    }

    fn normalize_until(row: &mut [Cell], mut x: usize, left: usize, right: usize) -> usize {
        while x < right {
            let width = usize::from(row[x].width());
            if width == 1 {
                x += 1;
                continue;
            }
            if width == 0 || x + width > row.len() {
                if x >= left {
                    row[x].set_symbol(" ");
                }
                x += 1;
                continue;
            }
            if x + width > left {
                for (i, cell) in row[x + 1..x + width].iter_mut().enumerate() {
                    if cell.glyph != Glyph::SPACE {
                        cell.set_symbol(" ");
                    }
                    cell.occupancy = Occupancy::Continuation((i + 1) as u16);
                }
            }
            x += width;
        }
        x
    }

    /// Rows without protocol instructions keep an empty slice, even in a mixed frame.
    pub(crate) fn output_row(&self, y: u16) -> &[Output] {
        self.graphics
            .get(usize::from(y - self.area.y))
            .map_or(&[], Vec::as_slice)
    }

    pub fn output(&self, x: u16, y: u16) -> &Output {
        self.output_row(y)
            .get(usize::from(x - self.area.x))
            .unwrap_or(&Output::Normal)
    }

    /// The terminal uses the encoded anchor in place of its logical content.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn output_cell(&self, x: u16, y: u16) -> &Cell {
        #[cfg(feature = "image")]
        if let Output::Command(cell) = self.output(x, y) {
            return cell;
        }
        &self[(x, y)]
    }

    /// A later layer can cover an image or append another placement at this anchor.
    /// Keep the original text until the paint resolves the surviving commands.
    #[cfg(feature = "image")]
    pub fn stage_graphic(&mut self, x: u16, y: u16, command: Arc<String>, keeps_text: bool) {
        let index = self.index_of(x, y);
        if !matches!(self.output(x, y), Output::Underlay(_)) {
            let underlay = if keeps_text {
                self.content[index].clone()
            } else {
                Cell::EMPTY
            };
            self.set_output(x, y, Output::Underlay(Box::new(underlay)));
        }
        self.invalidate_columns(x, y, 1);
        let cell = &mut self.content[index];
        let width = if keeps_text { cell.width().max(1) } else { 1 };
        cell.set_glyph(Glyph::Command(command), width);
    }

    /// Move surviving terminal commands out of the logical grid before damage comparison.
    #[cfg(feature = "image")]
    pub fn finish_graphics(&mut self) {
        let width = usize::from(self.area.width);
        if !self.graphics.is_empty() {
            self.rows.clear();
        }
        for (i, row) in self.graphics.iter_mut().enumerate() {
            if row.is_empty() {
                continue;
            }
            for (cell, action) in self.content[i * width..].iter_mut().zip(row) {
                if !matches!(action, Output::Underlay(_)) {
                    continue;
                }
                if let Output::Underlay(mut underlay) = std::mem::take(action)
                    && matches!(cell.glyph, Glyph::Command(_))
                {
                    std::mem::swap(cell, &mut underlay);
                    *action = Output::Command(underlay);
                }
            }
        }
    }

    pub fn discard_output(&mut self) {
        self.graphics = Vec::new();
    }

    fn ensure_output_row(&mut self, y: u16) -> &mut [Output] {
        if self.graphics.is_empty() {
            self.graphics
                .resize_with(usize::from(self.area.height), Vec::new);
        }
        let row = &mut self.graphics[usize::from(y - self.area.y)];
        if row.is_empty() {
            row.resize(usize::from(self.area.width), Output::Normal);
        }
        row
    }

    pub fn set_output(&mut self, x: u16, y: u16, action: Output) {
        if action == Output::Normal && self.output_row(y).is_empty() {
            return;
        }
        let column = usize::from(x - self.area.x);
        self.ensure_output_row(y)[column] = action;
    }

    fn clear_output(&mut self, x: u16, y: u16, width: usize) {
        let Some(row) = self.graphics.get_mut(usize::from(y - self.area.y)) else {
            return;
        };
        if row.is_empty() {
            return;
        }
        if width == row.len() {
            row.clear();
        } else {
            let start = usize::from(x - self.area.x);
            row[start..start + width].fill(Output::Normal);
        }
    }

    /// Copy a logical paint, reusing this grid's allocation. Protocol commands
    /// belong only to the physical terminal that emitted them.
    pub(crate) fn clone_cells_from(&mut self, src: &Self) {
        self.area = src.area;
        self.rows.clear();
        self.content.clone_from(&src.content);
        self.discard_output();
    }

    /// Copy an aligned patch, including any graphics instructions that cover its cells.
    pub fn copy_from(&mut self, src: &Self, area: Rect) {
        let area = self.area.intersection(src.area).intersection(area);
        if area.is_empty() {
            return;
        }
        let width = usize::from(area.width);
        for y in area.y..area.bottom() {
            let from = src.index_of(area.x, y);
            let to = self.index_of(area.x, y);
            // Preserve row metadata across full-width patches. A shared
            // suffix already has the source bytes and a uniform style,
            // so one cell comparison proves whether it needs copying.
            let row = usize::from(y - self.area.y);
            let mut cells = width;
            if self.area == src.area
                && area.width == self.area.width
                && row < self.rows.len()
                && row < src.rows.len()
            {
                let shared = self.shared_run(src, row);
                if shared.end == area.width {
                    let pos = to + usize::from(shared.start);
                    if self.content[pos] == src.content[pos] {
                        cells = usize::from(shared.start);
                    }
                }
                self.rows[row].clone_from(&src.rows[row]);
                self.ascii[to..to + cells].copy_from_slice(&src.ascii[from..from + cells]);
            } else {
                self.invalidate_columns(area.x, y, area.width);
            }
            self.content[to..to + cells].clone_from_slice(&src.content[from..from + cells]);
            let actions = src.output_row(y);
            if actions.is_empty() {
                self.clear_output(area.x, y, width);
            } else {
                let from = usize::from(area.x - src.area.x);
                let to = usize::from(area.x - self.area.x);
                self.ensure_output_row(y)[to..to + width]
                    .clone_from_slice(&actions[from..from + width]);
            }
        }
    }

    pub fn clear(&mut self, rect: Rect) {
        self.clear_styled(rect, Style::default());
    }

    /// Erase crossing glyphs and graphics just like a clear, applying the
    /// replacement style in the same pass instead of revisiting every cell.
    pub(super) fn clear_styled(&mut self, rect: Rect, style: Style) {
        self.paint_blanks(rect, style, true);
    }

    /// Break glyphs at either edge before a clipped row loses its offsets.
    pub(super) fn clear_crossing_glyphs(&mut self, rect: Rect, y: u16) {
        self.clear_crossing(rect.x, y);
        if rect.right() < self.area.right() {
            self.clear_crossing(rect.right(), y);
        }
    }

    fn clear_row_edges(&mut self, rect: Rect, y: u16) {
        self.clear_crossing_glyphs(rect, y);
        self.clear_output(rect.x, y, usize::from(rect.width));
    }

    /// Reuse a blank suffix and any matching label on a recycled row.
    pub(super) fn reuse_ascii_row(&mut self, y: u16, text: &str, base: Style, ink: Style) -> bool {
        let row = usize::from(y - self.area.y);
        let Some(tracked) = self.rows.get_mut(row) else {
            return false;
        };
        let width = usize::from(self.area.width);
        let run = &tracked.uniform;
        let split = usize::from(run.start);
        if run.end != self.area.width || split >= width || text.len() > width {
            return false;
        }
        let start = row * width;
        let bytes = &mut self.ascii[start..start + width];
        let resolved = base.patch(ink);
        if !self.content[start + split].same_attributes(&Cell::styled_ascii(b' ', base))
            || (!tracked.padded
                && !bytes[text.len().max(split)..]
                    .iter()
                    .fold(true, |ok, &b| ok & (b == b' ')))
        {
            return false;
        }
        if split == 0 && (text.is_empty() || resolved == base) && bytes.starts_with(text.as_bytes())
        {
            self.clear_output(self.area.x, y, width);
            return true;
        }
        if split != text.len() {
            return false;
        }
        if tracked.padded
            && bytes.starts_with(text.as_bytes())
            && self.content[start].same_attributes(&Cell::styled_ascii(b' ', resolved))
        {
            self.clear_output(self.area.x, y, width);
            return true;
        }
        bytes[..split].copy_from_slice(text.as_bytes());
        tracked.padded = split > 0;
        self.clear_output(self.area.x, y, width);
        for (cell, &byte) in self.content[start..start + split]
            .iter_mut()
            .zip(text.as_bytes())
        {
            *cell = Cell::styled_ascii(byte, resolved);
        }
        true
    }

    /// Clear a clipped row and write printable ASCII over it in a single pass.
    /// Every column gets a fresh cell, even when the source ends mid-row.
    pub(super) fn replace_ascii_row<'a>(
        &mut self,
        area: Rect,
        base: Style,
        spans: impl IntoIterator<Item = Span<'a>>,
    ) {
        debug_assert_eq!(area.height, 1);
        debug_assert_eq!(area.intersection(self.area), area);
        self.invalidate_columns(area.x, area.y, area.width);
        self.clear_row_edges(area, area.y);
        let start = self.index_of(area.x, area.y);
        let mut tail = &mut self.content[start..start + usize::from(area.width)];
        let mut tracked = self
            .rows
            .get_mut(usize::from(area.y - self.area.y))
            .map(AsciiRow::edit);
        let mut extend_with_padding = false;
        let mut x = area.x - self.area.x;
        let row = start - usize::from(x);
        for span in spans {
            let bytes = span.content.as_bytes();
            debug_assert!(crate::utils::spans::is_printable_ascii(&span.content));
            let (run, rest) = tail.split_at_mut(bytes.len().min(tail.len()));
            let style = base.patch(span.style);
            for (cell, &byte) in run.iter_mut().zip(bytes) {
                *cell = Cell::styled_ascii(byte, style);
            }
            let end = x + run.len() as u16;
            if let Some(longest) = tracked.as_deref_mut()
                && !run.is_empty()
            {
                extend_with_padding = run.len() > longest.len() && style == base;
                if run.len() > longest.len() {
                    *longest = x..end;
                    self.ascii[row + usize::from(x)..row + usize::from(end)]
                        .copy_from_slice(&bytes[..run.len()]);
                }
            }
            x = end;
            tail = rest;
            if tail.is_empty() {
                break;
            }
        }
        tail.fill_with(|| Cell::styled_ascii(b' ', base));
        if let Some(longest) = tracked
            && !tail.is_empty()
            && (extend_with_padding || tail.len() > longest.len())
        {
            let end = x + tail.len() as u16;
            self.ascii[row + usize::from(x)..row + usize::from(end)].fill(b' ');
            if !extend_with_padding {
                longest.start = x;
            }
            longest.end = end;
        }
    }

    pub(super) fn paint_blanks(&mut self, rect: Rect, style: Style, clear: bool) {
        let rect = rect.intersection(self.area);
        if rect.is_empty() {
            return;
        }
        for y in rect.y..rect.bottom() {
            if clear {
                self.clear_row_edges(rect, y);
            }
            let start = self.index_of(rect.x, y);
            if let Some(run) = self
                .rows
                .get_mut(usize::from(y - self.area.y))
                .map(AsciiRow::edit)
            {
                let left = rect.x - self.area.x;
                let right = left + rect.width;
                if rect.width >= run.end - run.start || (left < run.end && right > run.start) {
                    *run = left..right;
                    self.ascii[start..start + usize::from(rect.width)].fill(b' ');
                }
            }
            let range = start..start + usize::from(rect.width);
            self.content[range].fill_with(|| Cell::styled_ascii(b' ', style));
        }
    }

    /// Move complete rows and discard output instructions on the exposed rows.
    pub fn scroll(&mut self, rows: &std::ops::Range<u16>, delta: i16, fill: &Cell) {
        let area = self.area;
        if rows.start >= rows.end || rows.start < area.y || rows.end > area.bottom() || delta == 0 {
            return;
        }
        let width = usize::from(area.width);
        let start = usize::from(rows.start - area.y);
        let end = usize::from(rows.end - area.y);
        let count = usize::from(delta.unsigned_abs()).min(end - start);
        let left = if delta > 0 {
            count
        } else {
            end - start - count
        };
        let exposed = if delta > 0 {
            end - count..end
        } else {
            start..start + count
        };
        self.rows.clear();
        self.content[start * width..end * width].rotate_left(left * width);
        self.content[exposed.start * width..exposed.end * width].fill(fill.clone());
        if !self.graphics.is_empty() {
            self.graphics[start..end].rotate_left(left);
            for row in &mut self.graphics[exposed] {
                row.clear();
            }
        }
    }
}

impl<P: Into<Position>> Index<P> for Buffer {
    type Output = Cell;
    fn index(&self, point: P) -> &Cell {
        let p = point.into();
        &self.content[self.index_of(p.x, p.y)]
    }
}
impl<P: Into<Position>> IndexMut<P> for Buffer {
    fn index_mut(&mut self, point: P) -> &mut Cell {
        let p = point.into();
        let index = self.index_of(p.x, p.y);
        self.invalidate_columns(p.x, p.y, 1);
        &mut self.content[index]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosted_damage_includes_edits_in_and_around_padded_rows() {
        use crate::app::presentation::Presentation;
        use crate::host::{Damage, PixelSize, PresentOutcome, RowDamage};

        let area = Rect::new(0, 0, 48, 1);
        let mut scratch = Buffer::empty(area);
        let mut host = Presentation::default();
        let mut paint = |text: &str, bg, edit: fn(&mut Buffer), expected: Option<Range<u16>>| {
            scratch.reset();
            scratch.track_uniform_rows();
            scratch.replace_ascii_row(
                Rect::new(2, 0, 36, 1),
                Style::default().bg(bg),
                [Span::raw(text)],
            );
            edit(&mut scratch);
            scratch.normalize(area);
            host.exchange_host_frame(&mut scratch);
            let frame = host
                .frame(
                    PixelSize {
                        width: 8,
                        height: 16,
                    },
                    None,
                )
                .unwrap();
            if let Some(columns) = expected {
                assert_eq!(
                    frame.surfaces[0].damage,
                    Damage::Rows(&[RowDamage { row: 0, columns }])
                );
            }
            let generation = frame.generation;
            host.presented(generation, PresentOutcome::Presented)
                .unwrap();
        };
        paint("ab", Color::Blue, |_| {}, None);
        paint(
            "ab",
            Color::Blue,
            |b| b[(42, 0)].transparent = true,
            Some(42..43),
        );
        paint(
            "ab",
            Color::Blue,
            |b| b[(0, 0)].transparent = true,
            Some(0..43),
        );
        paint("ab", Color::Red, |_| {}, Some(0..38));
        // A cell effect can widen the final letter into the first padding cell.
        paint(
            "ab",
            Color::Red,
            |b| {
                b[(3, 0)].set_symbol("界");
            },
            Some(3..5),
        );
        paint("ab", Color::Red, |_| {}, Some(3..5));
        paint(
            "ab",
            Color::Red,
            |b| b[(15, 0)].transparent = true,
            Some(15..16),
        );

        // The text and its padding can form a single styled run. Compare
        // all bytes, including changes in the middle and at the right edge.
        paint("ab", Color::Red, |_| {}, Some(15..16));
        paint("abcdefghijklmnopqrstuv", Color::Red, |_| {}, Some(4..24));
        paint("abcdefghijkXmnopqrstuv", Color::Red, |_| {}, Some(13..14));
        paint("abcdefghijkXmnopqrstuv", Color::Blue, |_| {}, Some(2..38));
        paint("abcdefghijkXmnopqrstu", Color::Blue, |_| {}, Some(23..24));
        paint(
            "abcdefghijkXmnopqrstu",
            Color::Blue,
            |b| b[(12, 0)].transparent = true,
            Some(12..13),
        );
    }

    #[test]
    fn clipped_text_replaces_crossing_glyphs_and_keeps_combining_marks() {
        let mut buf = Buffer::empty(Rect::new(5, 2, 7, 1));
        let style = Style::default().bg(Color::Blue);
        buf.put(5, 2, "界", 2, style);
        buf.put(9, 2, "👩🏽‍💻", 3, style);
        buf.set_stringn(6, 2, "fade", 4, Style::default());
        let row: String = buf.content.iter().map(Cell::symbol).collect();
        assert_eq!(row, " fade  ");
        assert!(buf.content.iter().all(|cell| cell.width() == 1));
        assert_eq!(buf[(9, 2)].bg, Color::Blue);

        buf.set_stringn(6, 2, "xe\u{301}y", 2, Style::default());
        assert_eq!(buf[(7, 2)].symbol(), "e\u{301}");
        assert_eq!(buf[(8, 2)].symbol(), "d");

        // The clipped final kana still owns its combining mark. A run
        // starting on a continuation must also erase the old lead.
        buf.put(5, 2, "界", 2, style);
        buf.set_stringn(6, 2, "海語か\u{3099}未", 6, Style::default());
        assert_eq!(buf[(5, 2)].symbol(), " ");
        for (x, expected) in [(6, "海"), (8, "語"), (10, "か\u{3099}")] {
            assert_eq!(buf[(x, 2)].symbol(), expected);
            assert_eq!(buf[(x, 2)].width(), 2);
            assert_eq!(buf[(x + 1, 2)].offset(), 1);
        }

        // A border can replace a lead before its neighbor is drawn.
        buf.put(5, 2, "界", 2, style);
        buf[(5, 2)].set_char('A');
        buf.put(6, 2, "B", 1, style);
        assert_eq!(buf[(5, 2)].symbol(), "A");

        // A clipped effect can widen a lead into a neighboring blank run,
        // then narrow it before a label writes over the continuation.
        buf.clear(Rect::new(6, 2, 6, 1));
        buf[(5, 2)].set_char('界');
        buf.normalize(Rect::new(5, 2, 1, 1));
        buf[(5, 2)].set_char('A');
        buf.set_stringn(6, 2, "B", 1, Style::default());
        assert_eq!(buf[(6, 2)], Cell::new("B"));
    }

    #[test]
    fn styled_clear_erases_crossing_glyphs_and_only_the_covered_graphics() {
        let mut buf = Buffer::with_lines(["界abc界"]);
        buf.set_output(2, 0, Output::Skip);
        buf.set_output(6, 0, Output::Skip);
        let style = Style::default()
            .bg(Color::Blue)
            .fg(Color::White)
            .underline_color(Color::Red)
            .add_modifier(Modifier::UNDERLINED | Modifier::BOLD);
        let before = buf.clone();
        buf.clear_styled(Rect::new(1, 0, 5, 1), style);

        let mut expected = Cell::EMPTY;
        expected.set_style(style);
        assert!(buf.content[1..6].iter().all(|cell| *cell == expected));
        assert_eq!(buf[(0, 0)], Cell::EMPTY);
        assert_eq!(buf[(6, 0)], Cell::EMPTY);
        assert_eq!(buf.output(2, 0), &Output::Normal);
        assert_eq!(buf.output(6, 0), &Output::Skip);

        // A terminal can supply a shorter row during resize. The uncovered
        // tail and both crossing glyphs must match a separate clear and write.
        for text in ["", "xy", "more than fits"] {
            let spans = [
                Span::styled(text, Style::default().remove_modifier(Modifier::BOLD)),
                Span::styled("!", Style::default().fg(Color::Green)),
            ];
            let mut actual = before.clone();
            actual.replace_ascii_row(Rect::new(1, 0, 5, 1), style, spans.clone());
            let mut reference = buf.clone();
            reference.set_line(1, 0, &Line::from(spans.to_vec()), 5);
            assert_eq!(actual, reference);
        }
    }

    #[test]
    fn recycled_labels_replace_stale_text_style_and_padding() {
        use crate::render::Frame;
        let area = Rect::new(3, 5, 39, 2);
        let mut scratch = Buffer::empty(area);
        let ink = Style::default().fg(Color::Green);
        let bg = Style::default().bg(Color::Blue);
        for (text, style, base) in [
            ("longer text", ink, bg),
            ("new content", ink.add_modifier(Modifier::BOLD), bg),
            ("new content", ink, Style::default()),
            ("short", Style::default(), Style::default()),
            ("short", Style::default(), Style::default()),
            ("", ink, bg),
        ] {
            let mut frame = Frame::fresh(&mut scratch);
            frame.fill_blank(area, base);
            frame.write_ascii(area.x, area.y, text, style);
            let mut expected = Buffer::empty(area);
            expected.set_style(area, base);
            expected.set_stringn(area.x, area.y, text, usize::from(area.width), style);
            assert_eq!(frame.buffer_mut().as_slice(), expected.as_slice());
            // A stale row below the next label must also be cleared.
            scratch[(4, 6)].set_char('!');
        }
    }

    #[test]
    fn padded_label_damage_includes_style_and_overlaid_cells() {
        use crate::backend::terminal::{Terminal, TestBackend};

        let area = Rect::new(0, 0, 40, 1);
        let mut terminal = Terminal::new(TestBackend::new(area.width, area.height)).unwrap();
        let ink = Style::default().fg(Color::Green);
        let background = Style::default().bg(Color::Blue);
        // Both recycled grids see the label, then it changes without moving.
        // Overlays touch the prefix and padding separately before disappearing.
        for (text, style, overlay) in [
            ("alpha", ink, None),
            ("alpha", ink, None),
            ("delta", ink, None),
            ("bravo", ink, None),
            ("bravo", ink.add_modifier(Modifier::BOLD), None),
            ("bravo", ink, Some(2)),
            ("bravo", ink, Some(18)),
            ("bravo", ink, None),
            ("bravo", ink, None),
        ] {
            terminal
                .draw(|frame| {
                    frame.fill_blank(area, background);
                    frame.write_ascii(0, 0, text, style);
                    if let Some(x) = overlay {
                        if x == 2 {
                            frame.buffer_mut()[(x, 0)].set_char('!');
                        } else {
                            frame.buffer_mut().set_string(x, 0, "!", Style::default());
                        }
                    }
                })
                .unwrap();
            let mut expected = Buffer::empty(area);
            expected.set_style(area, background);
            expected.set_string(0, 0, text, style);
            if let Some(x) = overlay {
                expected[(x, 0)].set_char('!');
            }
            assert_eq!(terminal.backend().buffer(), &expected);
        }
    }

    #[test]
    fn overwriting_any_column_removes_the_entire_previous_glyph() {
        let mut buf = Buffer::empty(Rect::new(5, 2, 20, 1));
        let mut model = [(" ", 1u16); 20];
        // Exercise writes into either edge of a cluster and right-edge clipping. The PTY may
        // supply a width unrelated to Unicode's, including for a long emoji sequence.
        for n in 0..250 {
            let at = (n * 13 + n / 5) % model.len();
            let (symbol, width) =
                [("👩🏽‍💻", 2), ("x", 1), ("界", 2), ("a", 4), ("e\u{301}", 1)][n % 5];
            buf.put(5 + at as u16, 2, symbol, width, Style::default());
            let end = at + usize::from(width);
            if end <= model.len() {
                let mut start = 0;
                while start < model.len() {
                    let next = start + usize::from(model[start].1);
                    if start < end && next > at {
                        model[start..next].fill((" ", 1));
                    }
                    start = next;
                }
                model[at] = (symbol, width);
                model[at + 1..end].fill((" ", 0));
            }
            for (cell, expected) in buf.content.iter().zip(model) {
                assert_eq!((cell.symbol(), cell.width()), expected, "write {n}");
            }
        }
    }
}
