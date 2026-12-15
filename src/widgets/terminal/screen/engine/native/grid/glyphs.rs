//! Archive rows of repeated wide graphemes without a style run per
//! cluster. ASCII bytes are literal. A high byte names an immutable
//! two-cell glyph. Retaining its exact lead cell avoids re-segmentation
//! on a later read, even after a change of clustering mode.
use std::cell::OnceCell;

use super::{Cell, CellAttrs, Content, Grid, Line, Rc, Saved};

pub(super) struct Dictionary {
    slots: Vec<OnceCell<Glyph>>,
}

struct Glyph {
    cell: Cell,
    text: String,
}

pub(super) struct Packed {
    codes: Vec<u8>,
    dictionary: Rc<Dictionary>,
}

impl Dictionary {
    fn intern(&self, cell: &Cell) -> Option<u8> {
        // Adjacent emoji bases often have several modifier variants.
        let first = cell
            .style
            .as_ref()
            .and_then(|style| style.combining.first());
        let start = (cell.c as usize * 17) ^ first.map_or(0, |&c| c as usize);
        for i in start..start + 4 {
            let code = i % 128;
            let glyph = self.slots[code].get_or_init(|| {
                let mut text = String::from(cell.c);
                if let Some(style) = &cell.style {
                    text.extend(&style.combining);
                }
                Glyph {
                    cell: cell.clone(),
                    text,
                }
            });
            if glyph.cell.c == cell.c && glyph.cell.style == cell.style {
                return Some(128 + code as u8);
            }
        }
        None
    }

    fn glyph(&self, code: u8) -> &Glyph {
        self.slots[usize::from(code - 128)]
            .get()
            .expect("only assigned codes are stored")
    }
}

impl Packed {
    pub(super) fn decode(&self, cols: usize) -> Line {
        let mut line = Line::new(cols);
        let mut x = 0;
        for &code in &self.codes {
            if code < 128 {
                line.cells[x].c = char::from(code);
            } else {
                line.cells[x] = self.dictionary.glyph(code).cell.clone();
                x += 1;
                line.cells[x].flags = CellAttrs::WIDE_CHAR_SPACER.bits();
            }
            x += 1;
        }
        line
    }

    pub(super) fn push_text(&self, out: &mut String) {
        for &code in &self.codes {
            if code < 128 {
                out.push(char::from(code));
            } else {
                out.push_str(&self.dictionary.glyph(code).text);
            }
        }
    }
}

impl Grid {
    pub(super) fn pack(&mut self, saved: &mut Saved, cells: &[Cell]) -> bool {
        let wide = CellAttrs::WIDE_CHAR.bits();
        let spacer = CellAttrs::WIDE_CHAR_SPACER.bits();
        // Leave unmarked text with the ordinary compact encoder. Do not
        // retain arbitrary styles, links or long combining sequences.
        let Some(first) = cells
            .iter()
            .find(|c| c.flags != 0 || !c.c.is_ascii() || c.style.is_some())
        else {
            return false;
        };
        if first.flags != wide || !cells.iter().any(|c| c.flags == wide && c.style.is_some()) {
            return false;
        }
        let dictionary = self.dictionary.get_or_insert_with(|| {
            Rc::new(Dictionary {
                slots: (0..128).map(|_| OnceCell::new()).collect(),
            })
        });
        let mut codes = match &mut saved.data {
            Content::Packed(old) => std::mem::take(&mut old.codes),
            _ => Vec::new(),
        };
        codes.clear();
        codes.reserve_exact(cells.len());
        let mut iter = cells.iter();
        while let Some(cell) = iter.next() {
            if cell.flags == 0 && cell.style.is_none() && matches!(cell.c, ' '..='~') {
                codes.push(cell.c as u8);
                continue;
            }
            if cell.flags != wide
                || cell.c.is_ascii()
                || cell.c >= '\u{100000}'
                || cell.style.as_ref().is_some_and(|s| {
                    s.link.is_some()
                        || s.combining.is_empty()
                        || s.combining.len() > 8
                        || s.fg != super::super::CellColor::FOREGROUND
                        || s.bg != super::super::CellColor::BACKGROUND
                        || s.underline.is_some()
                })
                || !iter
                    .next()
                    .is_some_and(|c| c.flags == spacer && c.c == ' ' && c.style.is_none())
            {
                return false;
            }
            let Some(code) = dictionary.intern(cell) else {
                return false;
            };
            codes.push(code);
        }
        saved.used = cells.len() as u16;
        saved.wrapped = false;
        saved.data = Content::Packed(Packed {
            codes,
            dictionary: dictionary.clone(),
        });
        true
    }
}
