//! Borrow Alacritty cells in place, including the dense part of history.
use super::super::{CellAttrs, CellColor, CellRead, LinkRead, NamedColor, RowRead};
use alacritty_terminal::term::cell::{
    Cell as TermCell, Flags as CellFlags, Hyperlink as TermHyperlink,
};
use alacritty_terminal::vte::ansi::{
    Color as TermColor, NamedColor as TermNamedColor, Rgb as TermRgb,
};
use bytemuck::TransparentWrapper;
use std::borrow::Cow;

#[derive(Clone, PartialEq)]
pub(in super::super::super) struct Link(TermHyperlink);

impl LinkRead for Link {
    #[inline]
    fn uri(&self) -> &str {
        self.0.uri()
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

// The derived conversion checks the transparent layout. Only shared
// references cross the adapter, with the original grid borrow lifetime.
#[derive(TransparentWrapper)]
#[repr(transparent)]
pub(in super::super::super) struct CellView(TermCell);

impl CellRead for CellView {
    type Link = Link;

    #[inline]
    fn ch(&self) -> char {
        self.0.c
    }

    #[inline]
    fn zerowidth(&self) -> &[char] {
        self.0.zerowidth().unwrap_or(&[])
    }

    #[inline]
    fn fg(&self) -> CellColor {
        cell_color(self.0.fg)
    }

    #[inline]
    fn bg(&self) -> CellColor {
        cell_color(self.0.bg)
    }

    #[inline]
    fn underline_color(&self) -> Option<CellColor> {
        self.0.underline_color().map(cell_color)
    }

    #[inline]
    fn attrs(&self) -> CellAttrs {
        CellAttrs::from_bits_truncate(self.0.flags.bits() & !CellAttrs::PROTECTED.bits())
    }

    #[inline]
    fn hyperlink(&self) -> Option<Link> {
        self.0.hyperlink().map(Link)
    }

    #[inline]
    fn continues_run(&self, first: &Self) -> bool {
        // Compare native colors before mapping. Cell extras hold both
        // links and combining marks, and are absent from ordinary text.
        self.0.flags == first.0.flags
            && self.0.fg == first.0.fg
            && self.0.bg == first.0.bg
            && (self.0.extra.is_none()
                || (CellRead::zerowidth(self).is_empty() && self.hyperlink().is_none()))
    }

    #[inline]
    fn is_empty(&self) -> bool {
        alacritty_terminal::grid::GridCell::is_empty(&self.0)
    }
}

pub(in super::super::super) struct RowView<'a>(pub(super) Cow<'a, [TermCell]>);

impl RowRead for RowView<'_> {
    type Cell = CellView;

    #[inline]
    fn cells(&self) -> &[CellView] {
        CellView::wrap_slice(&self.0)
    }

    #[inline]
    fn wrapped(&self) -> bool {
        self.0
            .last()
            .is_some_and(|cell| cell.flags.contains(CellFlags::WRAPLINE))
    }
}
