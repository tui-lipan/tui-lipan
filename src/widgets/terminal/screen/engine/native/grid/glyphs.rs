//! Archive rows of repeated graphemes without a style run per cluster.
//! ASCII bytes are literal. A high byte names an immutable glyph in the
//! grid's dictionary. Retain the exact cell, including its original width,
//! even after a change of clustering mode.
use super::super::{super::super::replay, CellRead};
use super::{Cell, CellAttrs, Content, Grid, Line, Saved};
use unicode_width::UnicodeWidthChar;

#[derive(Default)]
pub(super) struct Dictionary {
    slots: Vec<Option<Glyph>>,
}

struct Glyph {
    cell: Cell,
    text: String,
    clustered: bool,
    simple: bool,
}

// The inline length and discriminant take one byte each. Use the rest
// of a full record's space for codes without growing the history ring.
const INLINE: usize = size_of::<super::Record>() - 2;

pub(super) enum Packed {
    Inline { codes: [u8; INLINE], len: u8 },
    Heap(Vec<u8>),
}

impl Dictionary {
    fn intern(&mut self, cell: &Cell) -> Option<u8> {
        // Adjacent emoji bases often have several modifier variants.
        let first = cell
            .style
            .as_ref()
            .and_then(|style| style.combining.first());
        let start = (cell.c as usize * 17) ^ first.map_or(0, |&c| c as usize);
        for i in start..start + 4 {
            let code = i % 128;
            let glyph = self.slots[code].get_or_insert_with(|| {
                let mut text = String::from(cell.c);
                if let Some(style) = &cell.style {
                    text.extend(&style.combining);
                }
                Glyph {
                    clustered: replay::needs_clustering(cell),
                    // A dangling joiner or a width-changing glyph at
                    // the margin needs cursor-aware replay.
                    simple: cell.zerowidth().last() != Some(&'\u{200d}')
                        && (cell.flags != 0 || cell.c.width() != Some(2)),
                    cell: cell.clone(),
                    text,
                }
            });
            if glyph.cell == *cell {
                return Some(128 + code as u8);
            }
        }
        None
    }

    fn glyph(&self, code: u8) -> &Glyph {
        self.slots[usize::from(code - 128)]
            .as_ref()
            .expect("only assigned codes are stored")
    }

    pub(super) fn is_empty(&self) -> bool {
        self.slots.iter().all(Option::is_none)
    }

    pub(super) fn entries(&self) -> impl Iterator<Item = (u8, &Cell)> {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(i, slot)| slot.as_ref().map(|g| (i as u8, &g.cell)))
    }

    pub(super) fn insert_slot(&mut self, slot: u8, cell: Cell) {
        if self.slots.is_empty() {
            self.slots.resize_with(128, || None);
        }
        let mut text = String::from(cell.c);
        if let Some(style) = &cell.style {
            text.extend(&style.combining);
        }
        self.slots[usize::from(slot)] = Some(Glyph {
            clustered: replay::needs_clustering(&cell),
            simple: cell.zerowidth().last() != Some(&'\u{200d}')
                && (cell.flags != 0 || cell.c.width() != Some(2)),
            cell,
            text,
        });
    }

    pub(super) fn intern_cell(&mut self, cell: &Cell) -> Option<u8> {
        if self.slots.is_empty() {
            self.slots.resize_with(128, || None);
        }
        self.intern(cell)
    }
}

impl Packed {
    pub(super) fn from_codes(codes: Vec<u8>) -> Self {
        if codes.len() <= INLINE {
            let mut inline = [0u8; INLINE];
            inline[..codes.len()].copy_from_slice(&codes);
            Self::Inline {
                codes: inline,
                len: codes.len() as u8,
            }
        } else {
            Self::Heap(codes)
        }
    }
    fn push(&mut self, code: u8, cols: usize) {
        match self {
            Self::Inline { codes, len } => {
                if let Some(next) = codes.get_mut(usize::from(*len)) {
                    *next = code;
                    *len += 1;
                } else {
                    let mut buf = Vec::with_capacity(cols);
                    buf.extend_from_slice(codes);
                    buf.push(code);
                    *self = Self::Heap(buf);
                }
            }
            Self::Heap(codes) => codes.push(code),
        }
    }

    pub(super) fn codes(&self) -> &[u8] {
        match self {
            Self::Inline { codes, len } => &codes[..usize::from(*len)],
            Self::Heap(codes) => codes,
        }
    }

    pub(super) fn visit(&self, dictionary: &Dictionary, mut visit: impl FnMut(&Cell)) {
        for &code in self.codes() {
            if code < 128 {
                visit(&Cell {
                    c: char::from(code),
                    ..Cell::default()
                });
            } else {
                visit(&dictionary.glyph(code).cell);
            }
        }
    }

    pub(super) fn decode(&self, cols: usize, dictionary: &Dictionary) -> Line {
        let mut line = Line::new(cols);
        let mut x = 0;
        self.visit(dictionary, |cell| {
            line.cells[x] = cell.clone();
            if cell.flags == CellAttrs::WIDE_CHAR.bits() {
                x += 1;
                line.cells[x].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
            }
            x += 1;
        });
        line
    }

    pub(super) fn push_text(&self, out: &mut String, dictionary: &Dictionary) {
        for &code in self.codes() {
            if code < 128 {
                out.push(char::from(code));
            } else {
                out.push_str(&dictionary.glyph(code).text);
            }
        }
    }
}

impl Grid {
    pub(in super::super) fn visit_packed_row(
        &self,
        i: usize,
        mut visit: impl FnMut(&str, usize),
    ) -> bool {
        let Some(Saved {
            data: Content::Packed(row),
            wrapped: false,
            ..
        }) = self.history.get(i)
        else {
            return false;
        };
        for &code in row.codes() {
            if code < 128 {
                visit(char::from(code).encode_utf8(&mut [0; 4]), 1);
            } else {
                let glyph = self.dictionary.glyph(code);
                visit(
                    &glyph.text,
                    1 + usize::from(glyph.cell.flags == CellAttrs::WIDE_CHAR.bits()),
                );
            }
        }
        true
    }

    // A hard-ended packed row has no links, tabs, styling or explicit
    // spacers. Reuse its UTF-8 but make the exact same DEC 2027 choices
    // as a cell walk. Commit the mode only after accepting the whole row.
    pub(in super::super) fn packed_replay(
        &self,
        i: usize,
        out: &mut String,
        clustered: &mut Option<bool>,
    ) -> Option<bool> {
        let saved = self.history.get(i)?;
        let Content::Packed(row) = &saved.data else {
            return None;
        };
        if saved.wrapped {
            return Some(false);
        }
        let mut mode = *clustered;
        // For simple_grapheme_break all printable ASCII is equivalent.
        let ascii = Cell::default();
        let mut previous = None;
        for &code in row.codes() {
            if code < 128 {
                out.push(char::from(code));
                previous = Some(&ascii);
                continue;
            }
            let glyph = self.dictionary.glyph(code);
            if !glyph.simple {
                return Some(false);
            }
            if mode != Some(glyph.clustered)
                && replay::check_clustering(&glyph.cell, previous, mode)
            {
                out.push_str(if glyph.clustered {
                    "\x1b[?2027h"
                } else {
                    "\x1b[?2027l"
                });
                mode = Some(glyph.clustered);
            }
            out.push_str(&glyph.text);
            // After a wide glyph the preceding cell is a spacer.
            previous = (glyph.cell.flags == 0).then_some(&glyph.cell);
        }
        *clustered = mode;
        Some(true)
    }

    pub(super) fn pack(&mut self, saved: &mut Saved, cells: &[Cell]) -> bool {
        let wide = CellAttrs::WIDE_CHAR.bits();
        let spacer = CellAttrs::WIDE_CHAR_SPACER.bits();
        // Leave unmarked text with the ordinary compact encoder. Do not
        // retain arbitrary styles, links or long combining sequences.
        if cells
            .iter()
            .find_map(|c| c.style.as_ref())
            .is_none_or(|s| s.combining.is_empty())
        {
            return false;
        }
        if self.dictionary.slots.is_empty() {
            self.dictionary.slots.resize_with(128, || None);
        }
        let mut row = match &mut saved.data {
            Content::Packed(Packed::Heap(old)) if cells.len() > INLINE => {
                old.clear();
                old.reserve_exact(cells.len());
                Packed::Heap(std::mem::take(old))
            }
            _ => Packed::Inline {
                codes: [0; INLINE],
                len: 0,
            },
        };
        let mut iter = cells.iter();
        while let Some(cell) = iter.next() {
            if cell.flags == 0 && cell.style.is_none() && matches!(cell.c, ' '..='~') {
                row.push(cell.c as u8, cells.len());
                continue;
            }
            if (cell.flags != 0 && cell.flags != wide)
                || cell.c < ' '
                || cell.c >= '\u{100000}'
                || cell.style.as_ref().is_some_and(|s| {
                    s.link.is_some()
                        || s.combining.is_empty()
                        || s.combining.len() > 8
                        || s.fg != super::super::CellColor::FOREGROUND
                        || s.bg != super::super::CellColor::BACKGROUND
                        || s.underline.is_some()
                })
                || (cell.flags == wide
                    && !iter
                        .next()
                        .is_some_and(|c| c.flags == spacer && c.c == ' ' && c.style.is_none()))
            {
                return false;
            }
            let Some(code) = self.dictionary.intern(cell) else {
                return false;
            };
            row.push(code, cells.len());
        }
        saved.used = cells.len() as u16;
        saved.wrapped = false;
        saved.data = Content::Packed(row);
        true
    }
}
