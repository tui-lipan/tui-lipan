//! The cell and color types custom visual effects read and write.

use ratatui::buffer::Cell;
use ratatui::style::{Color as RColor, Modifier};

use crate::capture::{CellModifiers, UnderlineStyle};

/// A color as a painted cell holds it.
///
/// Unlike [`Color`](crate::style::Color), it carries no painting instructions such as
/// [`Color::Backdrop`](crate::style::Color::Backdrop): `Reset` is the host's default color.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TerminalColor {
    /// The host's default foreground or background.
    #[default]
    Reset,
    /// Black.
    Black,
    /// Red.
    Red,
    /// Green.
    Green,
    /// Yellow.
    Yellow,
    /// Blue.
    Blue,
    /// Magenta.
    Magenta,
    /// Cyan.
    Cyan,
    /// Gray.
    Gray,
    /// Dark gray.
    DarkGray,
    /// Light red.
    LightRed,
    /// Light green.
    LightGreen,
    /// Light yellow.
    LightYellow,
    /// Light blue.
    LightBlue,
    /// Light magenta.
    LightMagenta,
    /// Light cyan.
    LightCyan,
    /// White.
    White,
    /// A 24-bit color.
    Rgb(u8, u8, u8),
    /// An entry of the host's 256-color palette.
    Indexed(u8),
}

impl From<TerminalColor> for crate::style::Color {
    fn from(color: TerminalColor) -> Self {
        use crate::style::Color;
        match color {
            TerminalColor::Reset => Color::Reset,
            TerminalColor::Black => Color::Black,
            TerminalColor::Red => Color::Red,
            TerminalColor::Green => Color::Green,
            TerminalColor::Yellow => Color::Yellow,
            TerminalColor::Blue => Color::Blue,
            TerminalColor::Magenta => Color::Magenta,
            TerminalColor::Cyan => Color::Cyan,
            TerminalColor::Gray => Color::Gray,
            TerminalColor::DarkGray => Color::DarkGray,
            TerminalColor::LightRed => Color::LightRed,
            TerminalColor::LightGreen => Color::LightGreen,
            TerminalColor::LightYellow => Color::LightYellow,
            TerminalColor::LightBlue => Color::LightBlue,
            TerminalColor::LightMagenta => Color::LightMagenta,
            TerminalColor::LightCyan => Color::LightCyan,
            TerminalColor::White => Color::White,
            TerminalColor::Rgb(r, g, b) => Color::Rgb(r, g, b),
            TerminalColor::Indexed(index) => Color::Indexed(index),
        }
    }
}

impl From<RColor> for TerminalColor {
    #[inline]
    fn from(color: RColor) -> Self {
        match color {
            RColor::Reset => Self::Reset,
            RColor::Black => Self::Black,
            RColor::Red => Self::Red,
            RColor::Green => Self::Green,
            RColor::Yellow => Self::Yellow,
            RColor::Blue => Self::Blue,
            RColor::Magenta => Self::Magenta,
            RColor::Cyan => Self::Cyan,
            RColor::Gray => Self::Gray,
            RColor::DarkGray => Self::DarkGray,
            RColor::LightRed => Self::LightRed,
            RColor::LightGreen => Self::LightGreen,
            RColor::LightYellow => Self::LightYellow,
            RColor::LightBlue => Self::LightBlue,
            RColor::LightMagenta => Self::LightMagenta,
            RColor::LightCyan => Self::LightCyan,
            RColor::White => Self::White,
            RColor::Rgb(r, g, b) => Self::Rgb(r, g, b),
            RColor::Indexed(index) => Self::Indexed(index),
        }
    }
}

impl From<TerminalColor> for RColor {
    #[inline]
    fn from(color: TerminalColor) -> Self {
        match color {
            TerminalColor::Reset => Self::Reset,
            TerminalColor::Black => Self::Black,
            TerminalColor::Red => Self::Red,
            TerminalColor::Green => Self::Green,
            TerminalColor::Yellow => Self::Yellow,
            TerminalColor::Blue => Self::Blue,
            TerminalColor::Magenta => Self::Magenta,
            TerminalColor::Cyan => Self::Cyan,
            TerminalColor::Gray => Self::Gray,
            TerminalColor::DarkGray => Self::DarkGray,
            TerminalColor::LightRed => Self::LightRed,
            TerminalColor::LightGreen => Self::LightGreen,
            TerminalColor::LightYellow => Self::LightYellow,
            TerminalColor::LightBlue => Self::LightBlue,
            TerminalColor::LightMagenta => Self::LightMagenta,
            TerminalColor::LightCyan => Self::LightCyan,
            TerminalColor::White => Self::White,
            TerminalColor::Rgb(r, g, b) => Self::Rgb(r, g, b),
            TerminalColor::Indexed(index) => Self::Indexed(index),
        }
    }
}

/// The text attributes [`CellModifiers`] names, as the renderer stores them.
const VISIBLE_MODIFIERS: Modifier = Modifier::BOLD
    .union(Modifier::DIM)
    .union(Modifier::ITALIC)
    .union(Modifier::UNDERLINED)
    .union(Modifier::REVERSED)
    .union(Modifier::CROSSED_OUT)
    .union(Modifier::HIDDEN);

/// One painted cell, as a [`CellEffect`](crate::style::CellEffect) reads and changes it.
///
/// `*cell = backdrop.clone()` replaces a cell with its backdrop whole.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EffectCell(pub(crate) Cell);

impl EffectCell {
    /// The grapheme drawn in this cell.
    #[inline]
    pub fn symbol(&self) -> &str {
        self.0.symbol()
    }

    /// Draw `symbol` in this cell.
    #[inline]
    pub fn set_symbol(&mut self, symbol: &str) -> &mut Self {
        self.0.set_symbol(symbol);
        self
    }

    /// Draw `ch` in this cell.
    #[inline]
    pub fn set_char(&mut self, ch: char) -> &mut Self {
        self.0.set_char(ch);
        self
    }

    /// Foreground color.
    #[inline]
    pub fn fg(&self) -> TerminalColor {
        self.0.fg.into()
    }

    /// Set the foreground color.
    #[inline]
    pub fn set_fg(&mut self, color: TerminalColor) -> &mut Self {
        self.0.fg = color.into();
        self
    }

    /// Background color.
    #[inline]
    pub fn bg(&self) -> TerminalColor {
        self.0.bg.into()
    }

    /// Set the background color.
    #[inline]
    pub fn set_bg(&mut self, color: TerminalColor) -> &mut Self {
        self.0.bg = color.into();
        self
    }

    /// Underline color. [`TerminalColor::Reset`] is the color of the text.
    #[inline]
    pub fn underline_color(&self) -> TerminalColor {
        self.0.underline_color.into()
    }

    /// Set the underline color.
    #[inline]
    pub fn set_underline_color(&mut self, color: TerminalColor) -> &mut Self {
        self.0.underline_color = color.into();
        self
    }

    /// Bold, italic and so on. An effect sees whether text is underlined, not the underline's
    /// shape, and reports it as [`UnderlineStyle::Single`].
    #[inline]
    pub fn modifiers(&self) -> CellModifiers {
        let modifier = self.0.modifier;
        CellModifiers {
            bold: modifier.contains(Modifier::BOLD),
            dim: modifier.contains(Modifier::DIM),
            italic: modifier.contains(Modifier::ITALIC),
            underline: modifier
                .contains(Modifier::UNDERLINED)
                .then_some(UnderlineStyle::Single),
            reverse: modifier.contains(Modifier::REVERSED),
            strikethrough: modifier.contains(Modifier::CROSSED_OUT),
            hidden: modifier.contains(Modifier::HIDDEN),
        }
    }

    /// Set bold, italic and so on. A cell that stays underlined keeps its underline's shape.
    pub fn set_modifiers(&mut self, modifiers: CellModifiers) -> &mut Self {
        let mut modifier = self.0.modifier - VISIBLE_MODIFIERS;
        for (enabled, flag) in [
            (modifiers.bold, Modifier::BOLD),
            (modifiers.dim, Modifier::DIM),
            (modifiers.italic, Modifier::ITALIC),
            (modifiers.underline.is_some(), Modifier::UNDERLINED),
            (modifiers.reverse, Modifier::REVERSED),
            (modifiers.strikethrough, Modifier::CROSSED_OUT),
            (modifiers.hidden, Modifier::HIDDEN),
        ] {
            modifier.set(flag, enabled);
        }
        self.0.modifier = modifier;
        self
    }

    /// Run `apply` on a buffer cell seen as an effect cell.
    #[inline]
    pub(crate) fn edit<R>(cell: &mut Cell, apply: impl FnOnce(&mut Self) -> R) -> R {
        let mut wrapped = Self(std::mem::take(cell));
        let result = apply(&mut wrapped);
        *cell = wrapped.0;
        result
    }
}

impl From<Cell> for EffectCell {
    #[inline]
    fn from(cell: Cell) -> Self {
        Self(cell)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers_round_trip_one_at_a_time_and_keep_other_flags() {
        let none = CellModifiers::default();
        for modifiers in [
            CellModifiers { bold: true, ..none },
            CellModifiers { dim: true, ..none },
            CellModifiers {
                italic: true,
                ..none
            },
            CellModifiers {
                underline: Some(UnderlineStyle::Single),
                ..none
            },
            CellModifiers {
                reverse: true,
                ..none
            },
            CellModifiers {
                strikethrough: true,
                ..none
            },
            CellModifiers {
                hidden: true,
                ..none
            },
        ] {
            let mut cell = EffectCell::default();
            cell.0.modifier = Modifier::SLOW_BLINK | Modifier::BOLD;
            cell.set_modifiers(modifiers);
            assert_eq!(cell.modifiers(), modifiers);
            assert!(cell.0.modifier.contains(Modifier::SLOW_BLINK));
        }
    }
}
