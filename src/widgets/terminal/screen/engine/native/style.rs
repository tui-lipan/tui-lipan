//! SGR attributes live in the cell. Adjacent runs can share the less
//! common color, hyperlink and combining data for as long as needed.
use super::*;

const ANSI: [NamedColor; 16] = {
    use NamedColor::*;
    [
        Black,
        Red,
        Green,
        Yellow,
        Blue,
        Magenta,
        Cyan,
        White,
        BrightBlack,
        BrightRed,
        BrightGreen,
        BrightYellow,
        BrightBlue,
        BrightMagenta,
        BrightCyan,
        BrightWhite,
    ]
};

fn extended(values: &[u16], rest: &mut impl Iterator<Item = u16>) -> Option<CellColor> {
    fn rgb(r: u16, g: u16, b: u16) -> Option<CellColor> {
        Some(CellColor::Rgb(
            r.try_into().ok()?,
            g.try_into().ok()?,
            b.try_into().ok()?,
        ))
    }
    match values {
        [] => match rest.next()? {
            5 => Some(CellColor::Indexed(rest.next()?.try_into().ok()?)),
            2 => rgb(rest.next()?, rest.next()?, rest.next()?),
            _ => None,
        },
        [5, index] => Some(CellColor::Indexed((*index).try_into().ok()?)),
        [2, r, g, b] | [2, _, r, g, b] => rgb(*r, *g, *b),
        _ => None,
    }
}

impl State {
    fn intern(&mut self, style: Style) -> Option<Rc<Style>> {
        if style == Style::default() {
            return None;
        }
        if let Some(old) = self.styles.iter().find(|old| ***old == style) {
            return Some(old.clone());
        }
        let shared = Rc::new(style);
        // Keep only a short palette of reusable colors. Links and combining
        // text are owned by their runs and should expire with them.
        if shared.link.is_none() && shared.combining.is_empty() {
            if self.styles.len() == 16 {
                self.styles.remove(0);
            }
            self.styles.push(shared.clone());
        }
        Some(shared)
    }

    pub(super) fn blank(&mut self) -> Cell {
        let bg = self.screen.pen.bg();
        if bg == CellColor::BACKGROUND {
            return Cell::default();
        }
        Cell {
            style: self.intern(Style {
                bg,
                ..Style::default()
            }),
            ..Cell::default()
        }
    }

    pub(super) fn link(&mut self, uri: &str) {
        let mut style = self
            .screen
            .pen
            .style
            .as_deref()
            .cloned()
            .unwrap_or_default();
        style.link = (!uri.is_empty()).then(|| Rc::from(uri));
        self.screen.pen.style = self.intern(style);
    }

    pub(super) fn sgr(&mut self, params: &Params) {
        if params.len() == 1
            && params.iter().next() == Some(&[0][..])
            && self
                .screen
                .pen
                .style
                .as_ref()
                .is_none_or(|s| s.link.is_none())
        {
            self.screen.pen = Cell::default();
            return;
        }
        let mut style = self
            .screen
            .pen
            .style
            .as_deref()
            .cloned()
            .unwrap_or_default();
        let mut flags = self.screen.pen.flags;
        let mut iter = params.iter();
        while let Some(group) = iter.next() {
            let Some((&code, sub)) = group.split_first() else {
                continue;
            };
            match code {
                0 => {
                    flags = 0;
                    style = Style {
                        link: style.link,
                        ..Style::default()
                    };
                }
                1 => flags |= CellAttrs::BOLD.bits(),
                2 => flags |= CellAttrs::DIM.bits(),
                3 => flags |= CellAttrs::ITALIC.bits(),
                4 | 21 => {
                    flags &= !CellAttrs::ALL_UNDERLINES.bits();
                    let kind = if code == 21 {
                        2
                    } else {
                        sub.first().copied().unwrap_or(1)
                    };
                    flags |= match kind {
                        0 => CellAttrs::empty(),
                        2 => CellAttrs::DOUBLE_UNDERLINE,
                        3 => CellAttrs::UNDERCURL,
                        4 => CellAttrs::DOTTED_UNDERLINE,
                        5 => CellAttrs::DASHED_UNDERLINE,
                        _ => CellAttrs::UNDERLINE,
                    }
                    .bits();
                }
                7 => flags |= CellAttrs::INVERSE.bits(),
                8 => flags |= CellAttrs::HIDDEN.bits(),
                9 => flags |= CellAttrs::STRIKEOUT.bits(),
                22 => flags &= !(CellAttrs::BOLD | CellAttrs::DIM).bits(),
                23 => flags &= !CellAttrs::ITALIC.bits(),
                24 => flags &= !CellAttrs::ALL_UNDERLINES.bits(),
                27 => flags &= !CellAttrs::INVERSE.bits(),
                28 => flags &= !CellAttrs::HIDDEN.bits(),
                29 => flags &= !CellAttrs::STRIKEOUT.bits(),
                30..=37 => style.fg = CellColor::Named(ANSI[(code - 30) as usize]),
                40..=47 => style.bg = CellColor::Named(ANSI[(code - 40) as usize]),
                90..=97 => style.fg = CellColor::Named(ANSI[(code - 90 + 8) as usize]),
                100..=107 => style.bg = CellColor::Named(ANSI[(code - 100 + 8) as usize]),
                38 | 48 | 58 => {
                    if let Some(color) = extended(sub, &mut iter.by_ref().map(|p| p[0])) {
                        match code {
                            38 => style.fg = color,
                            48 => style.bg = color,
                            _ => style.underline = Some(color),
                        }
                    }
                }
                39 => style.fg = CellColor::FOREGROUND,
                49 => style.bg = CellColor::BACKGROUND,
                59 => style.underline = None,
                _ => {}
            }
        }
        self.screen.pen.style = self.intern(style);
        self.screen.pen.flags = flags;
    }
}
