//! Encode changed cells as runs of text with cursor and SGR transitions.

use lipan_render::output::{self as runs, Presenter};
use std::io::{self, Write};

#[cfg(not(unix))]
use super::control::move_to;
use crate::render::buffer::Cell;
use crate::render::style::{Color, Modifier};
#[cfg(unix)]
use ansi::move_to;

#[cfg(unix)]
mod ansi;
#[cfg(unix)]
use ansi as platform;
#[cfg(any(not(unix), test))]
mod console;
#[cfg(not(unix))]
use console as platform;
pub(crate) use platform::{reset_style, write_exit_cell};
use platform::{set_colors, set_modifiers, set_underline};

/// ConPTY can count a combining mark as a second column and wrap the rest
/// of the frame early. Prefer a single equivalent scalar on the wire only.
#[inline]
fn terminal_symbol<'a>(cell: &'a Cell, _utf8: &'a mut [u8; 4]) -> &'a str {
    let symbol = cell.symbol();
    #[cfg(windows)]
    if cell.width() == 1 && symbol.chars().nth(1).is_some() && !symbol.contains('\x1b') {
        use unicode_normalization::UnicodeNormalization;
        let mut composed = symbol.nfc();
        if let Some(ch) = composed.next()
            && composed.next().is_none()
            && unicode_width::UnicodeWidthChar::width(ch) == Some(1)
        {
            return ch.encode_utf8(_utf8);
        }
    }
    symbol
}

#[inline]
fn write_ascii(out: &mut impl Write, run: &[u8], prefix: usize) -> io::Result<()> {
    #[cfg(unix)]
    if run.len() >= prefix + 8 && run[prefix] == run[prefix + 1] {
        return ansi::repeat(out, run, prefix);
    }
    #[cfg(not(unix))]
    let _ = prefix;
    out.write_all(run)
}

#[derive(Default)]
pub(crate) struct DrawStyle {
    pub(crate) default_background: Option<Color>,
    /// Only managed fullscreen draws can carry a foreground into the next draw.
    pub(crate) foreground: Option<Color>,
}

pub(crate) fn draw_cells<'a>(
    out: &mut impl Write,
    cells: impl Iterator<Item = (u16, u16, &'a Cell)>,
    style: &mut DrawStyle,
) -> io::Result<()> {
    let mut sink = TerminalWriter::new(out, style);
    let painted = runs::draw_cells(&mut sink, cells)?;
    sink.finish(painted)
}

pub(crate) fn draw_changes(
    out: &mut impl Write,
    changes: super::Changes<'_>,
    style: &mut DrawStyle,
) -> io::Result<()> {
    let mut sink = TerminalWriter::new(out, style);
    let painted = runs::draw_changes(&mut sink, changes)?;
    sink.finish(painted)
}

/// The run scanner is shared with headless output. Only the terminal
/// backend decides when to carry foreground color or send trusted graphics.
struct TerminalWriter<'a, W> {
    out: &'a mut W,
    style: &'a mut DrawStyle,
    colors: (Color, Color),
    modifiers: Modifier,
    escaped: bool,
    underline: Color,
}
impl<'a, W: Write> TerminalWriter<'a, W> {
    fn new(out: &'a mut W, style: &'a mut DrawStyle) -> Self {
        Self {
            colors: (style.foreground.unwrap_or(Color::Reset), Color::Reset),
            style,
            out,
            modifiers: Modifier::empty(),
            escaped: false,
            underline: Color::Reset,
        }
    }
    fn finish(self, painted: bool) -> io::Result<()> {
        let Self {
            out,
            style,
            colors,
            modifiers,
            escaped,
            underline,
        } = self;
        if painted {
            // A nondefault background can leak into erased or scrolled cells.
            // Never carry those, text attributes or opaque escapes over a boundary.
            if let Some(fg) = &mut style.foreground {
                let retain = cfg_select! {
                    unix => !*ansi::NO_COLOR,
                    _ => false,
                };
                if retain
                    && !escaped
                    && modifiers.is_empty()
                    && colors.1 == Color::Reset
                    && underline == Color::Reset
                {
                    *fg = colors.0;
                    return Ok(());
                }
                *fg = Color::Reset;
            }
            #[cfg(unix)]
            out.write_all(b"\x1b[0m")?;
            #[cfg(not(unix))]
            reset_style(out)?;
        }
        Ok(())
    }
}

impl<W: Write> Presenter for TerminalWriter<'_, W> {
    #[inline]
    fn move_to(&mut self, x: u16, y: u16, _from: Option<(u16, u16)>) -> io::Result<()> {
        #[cfg(not(unix))]
        return move_to(self.out, x, y);
        #[cfg(unix)]
        move_to(self.out, x, y, _from)
    }
    #[inline]
    fn style(&mut self, cell: &Cell, _ascii: bool, _bytes: &mut [u8; 512]) -> io::Result<usize> {
        if self.modifiers != cell.modifier {
            set_modifiers(self.out, self.modifiers, cell.modifier)?;
            self.modifiers = cell.modifier;
        }
        let background = if !cell.solid_background && Some(cell.bg) == self.style.default_background
        {
            Color::Reset
        } else {
            cell.bg
        };
        let pair = (cell.fg, background);
        if self.colors != pair {
            let old = std::mem::replace(&mut self.colors, pair);
            #[cfg(unix)]
            if _ascii
                && cell.terminal_underline_color() == self.underline
                && !*ansi::NO_COLOR
                && let Some(n) = ansi::rgb_prefix(_bytes, old, pair)
            {
                return Ok(n);
            }
            set_colors(self.out, old, pair)?;
        }
        if cell.terminal_underline_color() != self.underline {
            self.underline = cell.terminal_underline_color();
            set_underline(self.out, self.underline)?;
        }
        Ok(0)
    }
    #[inline]
    fn ascii(&mut self, bytes: &[u8], prefix: usize) -> io::Result<()> {
        write_ascii(self.out, bytes, prefix)
    }
    fn wide(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.out.write_all(bytes)
    }
    fn glyph(&mut self, cell: &Cell) -> io::Result<bool> {
        if let Some(byte) = cell.ascii() {
            self.escaped |= byte == 0x1b;
            self.out.write_all(&[byte])?;
            return Ok(false);
        }
        let mut utf8 = [0; 4];
        let symbol = terminal_symbol(cell, &mut utf8);
        let has_escape = symbol.contains('\x1b');
        self.escaped |= has_escape;
        self.out.write_all(symbol.as_bytes())?;
        Ok(cell.width() == 1
            && (!cfg!(windows) || symbol.chars().nth(1).is_none())
            && !has_escape
            && crate::render::buffer::glyph_width(symbol) == 1)
    }
}
#[cfg(all(test, unix))]
#[test]
fn ansi_matches_console_for_mixed_color_and_attribute_changes() {
    let palette = [
        Color::Reset,
        Color::Black,
        Color::LightRed,
        Color::White,
        Color::Indexed(0),
        Color::Indexed(10),
        Color::Indexed(255),
        Color::Rgb(255, 0, 100),
    ];
    let mut ansi = Vec::new();
    let mut reference = Vec::new();
    let mut previous = Cell::default();
    for bits in 0..=Modifier::all().bits() {
        let i = usize::from(bits);
        let mut cell = Cell::default();
        cell.set_char('é');
        cell.modifier = Modifier::from_bits_retain(bits);
        cell.fg = palette[i % palette.len()];
        cell.bg = palette[i / palette.len() % palette.len()];
        cell.underline_color = palette[i / palette.len().pow(2)];
        let old = (previous.fg, previous.bg);
        let new = (cell.fg, cell.bg);
        set_colors(&mut ansi, old, new).unwrap();
        console::set_colors(&mut reference, old, new).unwrap();
        set_underline(&mut ansi, cell.underline_color).unwrap();
        console::set_underline(&mut reference, cell.underline_color).unwrap();
        set_modifiers(&mut ansi, previous.modifier, cell.modifier).unwrap();
        console::set_modifiers(&mut reference, previous.modifier, cell.modifier).unwrap();
        write_exit_cell(&mut ansi, &cell).unwrap();
        console::write_exit_cell(&mut reference, &cell).unwrap();
        reset_style(&mut ansi).unwrap();
        console::reset_style(&mut reference).unwrap();
        assert_eq!(ansi, reference, "cell {i}");
        ansi.clear();
        reference.clear();
        previous = cell;
    }
}
