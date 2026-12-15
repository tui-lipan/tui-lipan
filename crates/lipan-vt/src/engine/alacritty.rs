//! Optional zero-copy cell readers for the framework's Alacritty adapter.
use super::{CellAttrs, CellColor, CellRead, LinkRead, NamedColor, RowRead};
use alacritty_terminal::term::cell::{
    Cell as TermCell, Flags as CellFlags, Hyperlink as TermHyperlink,
};
use alacritty_terminal::vte::ansi::{
    Color as TermColor, NamedColor as TermNamedColor, Rgb as TermRgb,
};
impl LinkRead for TermHyperlink {
    #[inline]
    fn uri(&self) -> &str {
        TermHyperlink::uri(self)
    }
}

#[inline]
fn cell_color(color: TermColor) -> CellColor {
    match color {
        TermColor::Named(named) => CellColor::Named(named_color(named)),
        TermColor::Indexed(index) => CellColor::Indexed(index),
        TermColor::Spec(TermRgb { r, g, b }) => CellColor::Rgb(r, g, b),
    }
}

#[inline]
fn named_color(color: TermNamedColor) -> NamedColor {
    match color {
        TermNamedColor::Black => NamedColor::Black,
        TermNamedColor::Red => NamedColor::Red,
        TermNamedColor::Green => NamedColor::Green,
        TermNamedColor::Yellow => NamedColor::Yellow,
        TermNamedColor::Blue => NamedColor::Blue,
        TermNamedColor::Magenta => NamedColor::Magenta,
        TermNamedColor::Cyan => NamedColor::Cyan,
        TermNamedColor::White => NamedColor::White,
        TermNamedColor::BrightBlack => NamedColor::BrightBlack,
        TermNamedColor::BrightRed => NamedColor::BrightRed,
        TermNamedColor::BrightGreen => NamedColor::BrightGreen,
        TermNamedColor::BrightYellow => NamedColor::BrightYellow,
        TermNamedColor::BrightBlue => NamedColor::BrightBlue,
        TermNamedColor::BrightMagenta => NamedColor::BrightMagenta,
        TermNamedColor::BrightCyan => NamedColor::BrightCyan,
        TermNamedColor::BrightWhite => NamedColor::BrightWhite,
        TermNamedColor::Foreground => NamedColor::Foreground,
        TermNamedColor::Background => NamedColor::Background,
        TermNamedColor::Cursor => NamedColor::Cursor,
        TermNamedColor::DimBlack => NamedColor::DimBlack,
        TermNamedColor::DimRed => NamedColor::DimRed,
        TermNamedColor::DimGreen => NamedColor::DimGreen,
        TermNamedColor::DimYellow => NamedColor::DimYellow,
        TermNamedColor::DimBlue => NamedColor::DimBlue,
        TermNamedColor::DimMagenta => NamedColor::DimMagenta,
        TermNamedColor::DimCyan => NamedColor::DimCyan,
        TermNamedColor::DimWhite => NamedColor::DimWhite,
        TermNamedColor::BrightForeground => NamedColor::BrightForeground,
        TermNamedColor::DimForeground => NamedColor::DimForeground,
    }
}

impl CellRead for TermCell {
    type Link = TermHyperlink;

    #[inline]
    fn ch(&self) -> char {
        self.c
    }

    #[inline]
    fn zerowidth(&self) -> &[char] {
        TermCell::zerowidth(self).unwrap_or(&[])
    }

    #[inline]
    fn fg(&self) -> CellColor {
        cell_color(self.fg)
    }

    #[inline]
    fn bg(&self) -> CellColor {
        cell_color(self.bg)
    }

    #[inline]
    fn underline_color(&self) -> Option<CellColor> {
        TermCell::underline_color(self).map(cell_color)
    }

    #[inline]
    fn attrs(&self) -> CellAttrs {
        CellAttrs::from_bits_truncate(self.flags.bits() & !CellAttrs::PROTECTED.bits())
    }

    #[inline]
    fn hyperlink(&self) -> Option<TermHyperlink> {
        TermCell::hyperlink(self)
    }

    #[inline]
    fn continues_run(&self, first: &Self) -> bool {
        // Compare native colors before mapping. Cell extras hold both
        // links and combining marks, and are absent from ordinary text.
        self.flags == first.flags
            && self.fg == first.fg
            && self.bg == first.bg
            && (self.extra.is_none()
                || (CellRead::zerowidth(self).is_empty() && self.hyperlink().is_none()))
    }

    #[inline]
    fn is_empty(&self) -> bool {
        alacritty_terminal::grid::GridCell::is_empty(self)
    }
}

impl RowRead for std::borrow::Cow<'_, [TermCell]> {
    type Cell = TermCell;

    #[inline]
    fn cells(&self) -> &[TermCell] {
        self
    }

    #[inline]
    fn wrapped(&self) -> bool {
        self.cells()
            .last()
            .is_some_and(|cell| cell.flags.contains(CellFlags::WRAPLINE))
    }
}
