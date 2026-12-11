//! Frame edges and the junctions where borders and dividers overlap.

use super::buffer::Cell;
use crate::style::{BorderGlyphs, BorderStyle};
use crate::widgets::BorderMergeMode;

impl BorderStyle {
    pub(crate) fn glyphs(self) -> BorderGlyphs {
        let (horizontal, vertical, [top_left, top_right, bottom_left, bottom_right]) = match self {
            Self::Plain => return BorderGlyphs::PLAIN,
            Self::Rounded => ("─", "│", ["╭", "╮", "╰", "╯"]),
            Self::Double => ("═", "║", ["╔", "╗", "╚", "╝"]),
            Self::Thick => ("━", "┃", ["┏", "┓", "┗", "┛"]),
            Self::LightDoubleDashed => ("╌", "╎", ["┌", "┐", "└", "┘"]),
            Self::HeavyDoubleDashed => ("╍", "╏", ["┏", "┓", "┗", "┛"]),
            Self::LightTripleDashed => ("┄", "┆", ["┌", "┐", "└", "┘"]),
            Self::HeavyTripleDashed => ("┅", "┇", ["┏", "┓", "┗", "┛"]),
            Self::LightQuadrupleDashed => ("┈", "┊", ["┌", "┐", "└", "┘"]),
            Self::HeavyQuadrupleDashed => ("┉", "┋", ["┏", "┓", "┗", "┛"]),
            Self::Custom { glyphs } => return glyphs,
        };
        BorderGlyphs {
            top_left,
            top_right,
            bottom_left,
            bottom_right,
            top: horizontal,
            bottom: horizontal,
            left: vertical,
            right: vertical,
        }
    }
}

fn box_char(symbol: &str) -> Option<char> {
    if symbol.len() != 3 {
        return None;
    }
    symbol.chars().next().filter(|ch| ('─'..='╿').contains(ch))
}

pub(crate) fn is_box_drawing_symbol(symbol: &str) -> bool {
    box_char(symbol).is_some()
}

impl Cell {
    pub(crate) fn merge_symbol(&mut self, symbol: &str, mode: BorderMergeMode) {
        if let (Some(old), Some(new)) = (box_char(self.symbol()), box_char(symbol)) {
            let merged = junction(old, new, mode);
            self.set_symbol_width(merged.encode_utf8(&mut [0; 4]), 1);
        } else {
            self.set_symbol(symbol);
        }
    }
}

// One digit per arm, clockwise from north. 0 absent, 1 light, 2 heavy,
// 3 double. Diagonals have no cardinal arms. Rows follow U+2500..U+257F.
#[rustfmt::skip]
const ARMS: [u16; 128] = [
    0x0101, 0x0202, 0x1010, 0x2020, 0x0101, 0x0202, 0x1010, 0x2020, // ─━│┃┄┅┆┇
    0x0101, 0x0202, 0x1010, 0x2020, 0x0110, 0x0210, 0x0120, 0x0220, // ┈┉┊┋┌┍┎┏
    0x0011, 0x0012, 0x0021, 0x0022, 0x1100, 0x1200, 0x2100, 0x2200, // ┐┑┒┓└┕┖┗
    0x1001, 0x1002, 0x2001, 0x2002, 0x1110, 0x1210, 0x2110, 0x1120, // ┘┙┚┛├┝┞┟
    0x2120, 0x2210, 0x1220, 0x2220, 0x1011, 0x1012, 0x2011, 0x1021, // ┠┡┢┣┤┥┦┧
    0x2021, 0x2012, 0x1022, 0x2022, 0x0111, 0x0112, 0x0211, 0x0212, // ┨┩┪┫┬┭┮┯
    0x0121, 0x0122, 0x0221, 0x0222, 0x1101, 0x1102, 0x1201, 0x1202, // ┰┱┲┳┴┵┶┷
    0x2101, 0x2102, 0x2201, 0x2202, 0x1111, 0x1112, 0x1211, 0x1212, // ┸┹┺┻┼┽┾┿
    0x2111, 0x1121, 0x2121, 0x2112, 0x2211, 0x1122, 0x1221, 0x2212, // ╀╁╂╃╄╅╆╇
    0x1222, 0x2122, 0x2221, 0x2222, 0x0101, 0x0202, 0x1010, 0x2020, // ╈╉╊╋╌╍╎╏
    0x0303, 0x3030, 0x0310, 0x0130, 0x0330, 0x0013, 0x0031, 0x0033, // ═║╒╓╔╕╖╗
    0x1300, 0x3100, 0x3300, 0x1003, 0x3001, 0x3003, 0x1310, 0x3130, // ╘╙╚╛╜╝╞╟
    0x3330, 0x1013, 0x3031, 0x3033, 0x0313, 0x0131, 0x0333, 0x1303, // ╠╡╢╣╤╥╦╧
    0x3101, 0x3303, 0x1313, 0x3131, 0x3333, 0x0110, 0x0011, 0x1001, // ╨╩╪╫╬╭╮╯
    0x1100, 0x0000, 0x0000, 0x0000, 0x0001, 0x1000, 0x0100, 0x0010, // ╰╱╲╳╴╵╶╷
    0x0002, 0x2000, 0x0200, 0x0020, 0x0201, 0x1020, 0x0102, 0x2010, // ╸╹╺╻╼╽╾╿
];

const fn index(arms: u16) -> usize {
    ((arms >> 6 & 0xc0) | (arms >> 4 & 0x30) | (arms >> 2 & 0x0c) | (arms & 3)) as usize
}

// Solid glyphs only. Dashed and curved strokes share their arms with
// straight ones, but cannot represent a junction themselves.
const SOLID: [Option<char>; 256] = {
    let mut glyphs = [None; 256];
    let mut i = 0;
    while i < ARMS.len() {
        let arms = ARMS[i];
        if arms != 0 && glyphs[index(arms)].is_none() {
            glyphs[index(arms)] = char::from_u32('─' as u32 + i as u32);
        }
        i += 1;
    }
    glyphs
};

fn junction(old: char, new: char, mode: BorderMergeMode) -> char {
    let base = ARMS[old as usize - '─' as usize];
    let overlay = ARMS[new as usize - '─' as usize];
    if mode == BorderMergeMode::Replace || overlay == 0 {
        return new;
    }
    if base == 0 {
        return old;
    }
    if mode == BorderMergeMode::Exact
        && (SOLID[index(base)] != Some(old) || SOLID[index(overlay)] != Some(new))
    {
        return new;
    }

    // The later painter supplies the weight of each arm it covers.
    let mut combined = overlay;
    let mut weight = 0;
    for shift in [0, 4, 8, 12] {
        let arm = (overlay >> shift) & 3;
        if arm == 0 {
            combined |= base & (3 << shift);
        }
        weight = weight.max(arm);
    }
    if combined == overlay {
        return new;
    }
    if let Some(ch) = SOLID[index(combined)] {
        return ch;
    }
    if mode == BorderMergeMode::Exact {
        return new;
    }

    // Unicode lacks heavy/double mixtures and asymmetric double lines.
    // Prefer the incoming stroke, preserving light arms where possible.
    for threshold in [2, 1] {
        for shift in [0, 4, 8, 12] {
            if (combined >> shift) & 3 >= threshold {
                combined = (combined & !(3 << shift)) | (weight << shift);
            }
        }
        if let Some(ch) = SOLID[index(combined)] {
            return ch;
        }
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divider_junctions_preserve_mixed_weights_where_unicode_allows() {
        for (old, new, exact, fuzzy) in [
            ("│", "╶", "├", "├"),
            ("┌", "━", "┯", "┯"),
            ("╔", "─", "╥", "╥"),
            ("╭", "│", "│", "├"),
            ("┃", "═", "═", "╬"),
            ("═", "┃", "┃", "╋"),
        ] {
            for (mode, expected) in [
                (BorderMergeMode::Exact, exact),
                (BorderMergeMode::Fuzzy, fuzzy),
            ] {
                let mut cell = Cell::default();
                cell.set_symbol(old);
                cell.merge_symbol(new, mode);
                assert_eq!(
                    cell.symbol(),
                    expected,
                    "{old} overlaid with {new} in {mode:?}"
                );
            }
        }
    }
}
