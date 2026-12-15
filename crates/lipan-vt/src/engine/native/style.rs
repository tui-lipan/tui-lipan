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

const MAX_PARAMS: usize = 32;

/// CSI parameters split exactly as vte 0.15 does: decimal values saturate
/// at u16, `:` extends the current group, and a sequence that fills all 32
/// slots before its final byte is ignored.
pub(super) struct SgrParams {
    values: [u16; MAX_PARAMS],
    // Group i covers values[starts[i]..starts[i + 1]].
    starts: [u8; MAX_PARAMS + 1],
    groups: usize,
    len: usize,
    ignore: bool,
}

impl SgrParams {
    pub(super) fn parse(bytes: &[u8]) -> Self {
        let mut p = Self {
            values: [0; MAX_PARAMS],
            starts: [0; MAX_PARAMS + 1],
            groups: 0,
            len: 0,
            ignore: false,
        };
        let mut param: u16 = 0;
        for &b in bytes {
            if p.len == MAX_PARAMS {
                p.ignore = true;
                continue;
            }
            match b {
                b'0'..=b'9' => param = param.saturating_mul(10).saturating_add(u16::from(b - b'0')),
                b':' => {
                    p.values[p.len] = param;
                    p.len += 1;
                    param = 0;
                }
                _ => {
                    p.values[p.len] = param;
                    p.len += 1;
                    p.groups += 1;
                    p.starts[p.groups] = p.len as u8;
                    param = 0;
                }
            }
        }
        if p.len == MAX_PARAMS {
            p.ignore = true;
        } else {
            p.values[p.len] = param;
            p.len += 1;
            p.groups += 1;
            p.starts[p.groups] = p.len as u8;
        }
        p
    }

    fn iter(&self) -> impl Iterator<Item = &[u16]> {
        (0..self.groups)
            .map(|i| &self.values[usize::from(self.starts[i])..usize::from(self.starts[i + 1])])
    }
}

/// Longest SGR parameter string remembered by the transition cache.
pub(super) const SGR_KEY: usize = 23;
const SGR_SLOTS: usize = 256; // sgr_slot keeps the top eight bits; two-way sets

// The pen produced by one SGR parameter string from one pen. SGR is a
// pure function of both, so a hit replaces vte dispatch, parameter
// iteration, style cloning and interning. The key holds the old style so
// its address cannot be reused while the entry exists.
#[derive(Default)]
pub(super) struct SgrEntry {
    // Parameter bytes packed little-endian, then the length in the top byte.
    key: [u64; 3],
    from: Cell,
    to: Cell,
}

// Allocated by the first SGR that misses, so plain screens stay small.
pub(super) type SgrCache = Option<Box<[SgrEntry]>>;

#[inline]
fn sgr_key(params: &[u8]) -> [u64; 3] {
    let mut buf = [0u8; 24];
    buf[..params.len()].copy_from_slice(params);
    buf[23] = params.len() as u8 + 1;
    [
        u64::from_le_bytes([
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ]),
        u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
        u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]),
    ]
}

#[inline]
fn sgr_slot(pen: &Cell, key: &[u64; 3]) -> usize {
    // Mix the pen before folding in the key: a plain XOR lets nearby
    // style addresses cancel one-byte parameter differences exactly.
    let ptr = pen
        .style
        .as_ref()
        .map_or(0, |s| Rc::as_ptr(s) as usize as u64);
    let h = ((ptr >> 4) ^ (u64::from(pen.flags) << 48)).wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ key[0]
        ^ key[1].rotate_left(17)
        ^ key[2].rotate_left(41);
    (h.wrapping_mul(0xff51_afd7_ed55_8ccd) >> 56) as usize
}

#[inline]
fn parse_u8(bytes: &[u8]) -> Option<u8> {
    match *bytes {
        [a @ b'0'..=b'9'] => Some(a - b'0'),
        [a @ b'0'..=b'9', b @ b'0'..=b'9'] => Some((a - b'0') * 10 + (b - b'0')),
        [a @ b'0'..=b'9', b @ b'0'..=b'9', c @ b'0'..=b'9'] => {
            let v = u16::from(a - b'0') * 100 + u16::from(b - b'0') * 10 + u16::from(c - b'0');
            u8::try_from(v).ok()
        }
        _ => None,
    }
}

// A color component has at most three digits. Require its exact terminator
// so compound attributes, partial reads and invalid colors fall back to vte
// or the complete SGR parser without consuming any of that sequence.
#[inline]
fn component(bytes: &[u8], end: u8) -> Option<(u8, &[u8])> {
    let n = match bytes {
        [_, b, ..] if *b == end => 1,
        [_, _, b, ..] if *b == end => 2,
        [_, _, _, b, ..] if *b == end => 3,
        _ => return None,
    };
    Some((parse_u8(&bytes[..n])?, &bytes[n + 1..]))
}

/// An SGR whose first group is a plain reset produces the same pen from
/// any unprotected pen without a hyperlink. Key only those on the blank pen.
#[inline]
fn starts_with_reset(params: &[u8], from: &Cell) -> bool {
    matches!(params, [] | [b'0'] | [b'0', b';', ..])
        && !from.attrs().contains(CellAttrs::PROTECTED)
        && from.style.as_ref().is_none_or(|s| s.link.is_none())
}

pub(super) fn same_pen(a: &Cell, b: &Cell) -> bool {
    a.flags == b.flags && a.style.as_ref().map(Rc::as_ptr) == b.style.as_ref().map(Rc::as_ptr)
}

impl State {
    /// A line feed from this pen scrolls in a default blank row and no
    /// link continues across it.
    pub(super) fn pen_scrolls_blank(&self) -> bool {
        self.screen
            .pen
            .style
            .as_ref()
            .is_none_or(|s| s.bg == CellColor::BACKGROUND && s.link.is_none())
    }

    // A renderer often sends separate foreground and background changes
    // before one glyph. No observer can see the intermediate pens. Intern
    // only the final colors and leave flags and underline style intact.
    pub(super) fn rgb_run<'a>(&mut self, mut bytes: &'a [u8]) -> Option<&'a [u8]> {
        let pen = &self.screen.pen;
        if pen
            .style
            .as_ref()
            .is_some_and(|s| s.link.is_some() || !s.combining.is_empty())
        {
            return None;
        }
        let initial = (pen.fg(), pen.bg(), pen.underline_color());
        let (mut fg, mut bg, mut underline) = initial;
        let start = bytes.len();
        while let [
            0x1b,
            b'[',
            kind @ b'3'..=b'5',
            b'8',
            b';',
            b'2',
            b';',
            tail @ ..,
        ] = bytes
            && let Some((r, rest)) = component(tail, b';')
            && let Some((g, rest)) = component(rest, b';')
            && let Some((b, rest)) = component(rest, b'm')
        {
            let color = CellColor::Rgb(r, g, b);
            match kind {
                b'3' => fg = color,
                b'4' => bg = color,
                _ => underline = Some(color),
            }
            bytes = rest;
        }
        if bytes.len() == start {
            return None;
        }
        self.dcs.cancel_pending();
        if (fg, bg, underline) != initial {
            self.screen.pen.style = Some(self.intern_colors(fg, bg, underline));
        }
        Some(bytes)
    }

    /// Dispatch a complete plain SGR exactly as vte and `csi_dispatch` would.
    #[inline]
    pub(super) fn apply_sgr(&mut self, params: &[u8]) {
        self.dcs.cancel_pending();
        if matches!(params, [] | [b'0'])
            && self
                .screen
                .pen
                .style
                .as_ref()
                .is_none_or(|s| s.link.is_none())
        {
            self.screen.pen.flags &= CellAttrs::PROTECTED.bits();
            self.screen.pen.style = None;
            return;
        }
        self.apply_sgr_style(params);
    }

    // Keep the common reset small enough to inline in the run parser.
    fn apply_sgr_style(&mut self, params: &[u8]) {
        if let Some(tail) = params.strip_prefix(b"38;5;")
            && let Some(idx) = parse_u8(tail)
            && self.screen.pen.style.as_ref().is_none_or(|s| {
                s.bg == CellColor::BACKGROUND
                    && s.underline.is_none()
                    && s.link.is_none()
                    && s.combining.is_empty()
            })
        {
            let table = self
                .fg256
                .get_or_insert_with(|| Box::new(std::array::from_fn(|_| None)));
            let style = table[usize::from(idx)].get_or_insert_with(|| {
                Rc::new(Style {
                    fg: CellColor::Indexed(idx),
                    ..Style::default()
                })
            });
            self.screen.pen.style = Some(Rc::clone(style));
            return;
        }
        if params.len() > SGR_KEY {
            self.sgr_bytes(params);
            return;
        }
        let key = sgr_key(params);
        let blank = Cell::default();
        let pen = if starts_with_reset(params, &self.screen.pen) {
            &blank
        } else {
            &self.screen.pen
        };
        let slot = sgr_slot(pen, &key);
        if let Some(cache) = &self.sgr_cache
            && let Some(entry) = [slot, slot ^ 1]
                .into_iter()
                .map(|i| &cache[i])
                .find(|e| e.key == key && same_pen(&e.from, pen))
        {
            self.screen.pen.flags = entry.to.flags;
            self.screen.pen.style.clone_from(&entry.to.style);
            return;
        }
        // Keep the lookup key and source pen across a miss.
        let from = pen.clone();
        self.sgr_bytes(params);
        self.remember_sgr(from, key, slot);
    }

    /// Record the pen that dispatch produced from `from`.
    fn remember_sgr(&mut self, from: Cell, key: [u64; 3], slot: usize) {
        let to = &self.screen.pen;
        // Links expire with their runs and must not be shared.
        if [&from, to]
            .iter()
            .any(|c| c.style.as_ref().is_some_and(|s| s.link.is_some()))
        {
            return;
        }
        // Initialize on the heap to avoid a 14 KiB temporary array on
        // the first miss. The previous occupant moves to the other way.
        let cache = self.sgr_cache.get_or_insert_with(|| {
            std::iter::repeat_with(SgrEntry::default)
                .take(SGR_SLOTS)
                .collect()
        });
        cache.swap(slot, slot ^ 1);
        let entry = &mut cache[slot];
        entry.key = key;
        entry.to = to.clone();
        entry.from = from;
    }

    fn intern(&mut self, style: Style) -> Option<Rc<Style>> {
        if style == Style::default() {
            return None;
        }
        // Links and combining text expire with their runs and can
        // never match an entry in the color palette.
        if style.link.is_some() || !style.combining.is_empty() {
            return Some(Rc::new(style));
        }
        Some(self.intern_colors(style.fg, style.bg, style.underline))
    }

    fn intern_colors(
        &mut self,
        fg: CellColor,
        bg: CellColor,
        underline: Option<CellColor>,
    ) -> Rc<Style> {
        if let Some(old) = self
            .styles
            .iter()
            .find(|old| old.fg == fg && old.bg == bg && old.underline == underline)
        {
            return old.clone();
        }
        // An intermediate style between adjacent SGR sequences may
        // never reach the grid. Reuse its allocation on eviction.
        let evicted = (self.styles.len() == 16).then(|| self.styles.remove(0));
        let shared = if let Some(mut old) = evicted
            && let Some(style) = Rc::get_mut(&mut old)
        {
            debug_assert!(style.link.is_none() && style.combining.is_empty());
            style.fg = fg;
            style.bg = bg;
            style.underline = underline;
            old
        } else {
            Rc::new(Style {
                fg,
                bg,
                underline,
                ..Style::default()
            })
        };
        self.styles.push(shared.clone());
        shared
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
        let reset = params.len() == 1 && params.iter().next() == Some(&[0][..]);
        self.sgr_groups(reset, params.iter());
    }

    /// Apply a complete plain SGR parameter string without vte.
    pub(super) fn sgr_bytes(&mut self, bytes: &[u8]) {
        let params = SgrParams::parse(bytes);
        if !params.ignore {
            let reset = params.len == 1 && params.values[0] == 0;
            self.sgr_groups(reset, params.iter());
        }
    }

    fn sgr_groups<'a>(&mut self, reset: bool, groups: impl Iterator<Item = &'a [u16]>) {
        if reset
            && self
                .screen
                .pen
                .style
                .as_ref()
                .is_none_or(|s| s.link.is_none())
        {
            self.screen.pen.flags &= CellAttrs::PROTECTED.bits();
            self.screen.pen.style = None;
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
        let mut iter = groups;
        while let Some(group) = iter.next() {
            let Some((&code, sub)) = group.split_first() else {
                continue;
            };
            match code {
                0 => {
                    flags &= CellAttrs::PROTECTED.bits();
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
