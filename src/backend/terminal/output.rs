//! Encode changed cells as runs of text with cursor and SGR transitions.

use std::io::{self, Write};

#[cfg(not(unix))]
use super::control::move_to;
#[cfg(unix)]
use ansi::move_to;
use crate::render::buffer::Cell;
use crate::render::style::{Color, Modifier};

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

pub(crate) fn draw_cells<'a>(
    out: &mut impl Write,
    cells: impl Iterator<Item = (u16, u16, &'a Cell)>,
    default_background: Option<Color>,
) -> io::Result<()> {
    let mut painted = false;
    let mut next = None;
    let mut after_wide = false;
    let mut modifiers = Modifier::empty();
    let mut colors = (Color::Reset, Color::Reset);
    let mut underline = Color::Reset;
    for (x, y, cell) in cells {
        painted = true;
        let width = cell.width();
        if next != Some((x, y)) || (after_wide && width != 2) {
            move_to(out, x, y)?;
        }
        if modifiers != cell.modifier {
            set_modifiers(out, modifiers, cell.modifier)?;
            modifiers = cell.modifier;
        }
        let background = if !cell.solid_background && Some(cell.bg) == default_background {
            Color::Reset
        } else {
            cell.bg
        };
        let pair = (cell.fg, background);
        if colors != pair {
            set_colors(out, colors, pair)?;
            colors = pair;
        }
        if cell.terminal_underline_color() != underline {
            underline = cell.terminal_underline_color();
            set_underline(out, underline)?;
        }
        if let Some(byte) = cell.ascii() {
            out.write_all(&[byte])?;
            next = (width == 1 && !byte.is_ascii_control()).then_some((x.saturating_add(1), y));
            after_wide = false;
            continue;
        }
        if width == 2
            && let Some(bytes) = cell.cjk()
        {
            out.write_all(bytes)?;
            next = Some((x.saturating_add(2), y));
            after_wide = true;
            continue;
        }
        let mut utf8 = [0; 4];
        let symbol = terminal_symbol(cell, &mut utf8);
        out.write_all(symbol.as_bytes())?;
        // Keep ordinary CJK runs together. Reanchor on returning to
        // narrow text, after emoji and graphics, and after forced widths.
        after_wide = width == 2;
        next = match width {
            1 if (!cfg!(windows) || symbol.chars().nth(1).is_none())
                && !symbol.contains('\x1b')
                && crate::render::buffer::glyph_width(symbol) == 1 =>
            {
                Some((x.saturating_add(1), y))
            }
            _ => None,
        };
    }
    if painted {
        // SGR 0 resets foreground, background and underline together.
        #[cfg(unix)]
        out.write_all(b"\x1b[0m")?;
        #[cfg(not(unix))]
        reset_style(out)?;
    }
    Ok(())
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
