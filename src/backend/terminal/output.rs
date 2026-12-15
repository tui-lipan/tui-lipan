//! Encode changed cells as runs of text with cursor and SGR transitions.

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

// Compare the original channels conservatively. Equal backgrounds can
// resolve differently depending on which cell owns the paint.
#[inline(always)]
fn same_inks(first: &Cell, cell: &Cell, underline: Color) -> bool {
    cell.fg == first.fg
        && cell.bg == first.bg
        && cell.solid_background == first.solid_background
        && cell.terminal_underline_color() == underline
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
    draw_runs(out, cells, style, |_| None)
}

pub(crate) fn draw_changes(
    out: &mut impl Write,
    changes: super::Changes<'_>,
    style: &mut DrawStyle,
) -> io::Result<()> {
    draw_runs(out, changes, style, super::Changes::take_ascii_row)
}

fn draw_runs<'a, I: Iterator<Item = (u16, u16, &'a Cell)>>(
    out: &mut impl Write,
    mut cells: I,
    style: &mut DrawStyle,
    take_run: impl Fn(&mut I) -> Option<&'a [u8]>,
) -> io::Result<()> {
    let mut painted = false;
    let mut next = None;
    let mut after_wide = false;
    let mut modifiers = Modifier::empty();
    let mut colors = (style.foreground.unwrap_or(Color::Reset), Color::Reset);
    let mut escaped = false;
    let mut underline = Color::Reset;
    let mut current = cells.next();
    // Keep one lookahead so a gap, style change or forced width starts
    // the next run. Longer rows continue without an extra cursor move.
    let mut bytes = [0; 512];
    while let Some((x, y, cell)) = current {
        painted = true;
        let width = cell.width();
        if next != Some((x, y)) || (after_wide && width != 2) {
            #[cfg(not(unix))]
            move_to(out, x, y)?;
            #[cfg(unix)]
            move_to(out, x, y, if after_wide { None } else { next })?;
        }
        if modifiers != cell.modifier {
            set_modifiers(out, modifiers, cell.modifier)?;
            modifiers = cell.modifier;
        }
        let background = if !cell.solid_background && Some(cell.bg) == style.default_background {
            Color::Reset
        } else {
            cell.bg
        };
        let pair = (cell.fg, background);
        let ascii = cell.ascii().filter(|b| width == 1 && !b.is_ascii_control());
        #[cfg(unix)]
        let mut prefix = 0;
        #[cfg(not(unix))]
        let prefix = 0;
        if colors != pair {
            #[cfg(unix)]
            let join = ascii.is_some() && cell.terminal_underline_color() == underline;
            #[cfg(unix)]
            if join && let Some(n) = ansi::rgb_prefix(&mut bytes, colors, pair) {
                prefix = n;
            } else {
                set_colors(out, colors, pair)?;
            }
            #[cfg(not(unix))]
            set_colors(out, colors, pair)?;
            colors = pair;
        }
        if cell.terminal_underline_color() != underline {
            underline = cell.terminal_underline_color();
            set_underline(out, underline)?;
        }
        if ascii.is_some()
            && let Some(run) = take_run(&mut cells)
        {
            if prefix != 0 {
                out.write_all(&bytes[..prefix])?;
            }
            // Keep each repeat count within the encoder's three-digit limit.
            for part in run.chunks(bytes.len()) {
                write_ascii(out, part, 0)?;
            }
            next = Some((x.saturating_add(run.len() as u16), y));
            after_wide = false;
            current = cells.next();
            continue;
        }
        current = cells.next();
        if let Some(byte) = ascii {
            bytes[prefix] = byte;
            let mut n = 1;
            let plain =
                (cell.fg == Color::Reset) & (cell.bg == Color::Reset) & (underline == Color::Reset);
            while let Some((cx, cy, c)) = current
                && prefix + n < bytes.len()
                && let Some(b @ b' '..=b'~') = c.ascii()
                && (cx == x.saturating_add(n as u16))
                    & (cy == y)
                    & (c.width() == 1)
                    & (c.modifier == modifiers)
                && if plain {
                    (c.fg == Color::Reset)
                        & (c.bg == Color::Reset)
                        & (c.underline_color == Color::Reset)
                } else {
                    same_inks(cell, c, underline)
                }
            {
                bytes[prefix + n] = b;
                n += 1;
                current = cells.next();
            }
            write_ascii(out, &bytes[..prefix + n], prefix)?;
            next = Some((x.saturating_add(n as u16), y));
            after_wide = false;
            continue;
        }
        if let Some(byte) = cell.ascii() {
            escaped |= byte == 0x1b;
            out.write_all(&[byte])?;
            next = None;
            continue;
        }
        if width == 2
            && let Some(wide) = cell.cjk()
        {
            bytes[..3].copy_from_slice(wide);
            let mut n = 3;
            let mut end = x.saturating_add(2);
            while let Some((cx, cy, c)) = current
                && n + 3 <= bytes.len()
                && (cx == end) & (cy == y) & (c.width() == 2) & (c.modifier == modifiers)
                && let Some(w) = c.cjk()
                && same_inks(cell, c, underline)
            {
                bytes[n..n + 3].copy_from_slice(w);
                n += 3;
                end = end.saturating_add(2);
                current = cells.next();
            }
            out.write_all(&bytes[..n])?;
            next = Some((end, y));
            after_wide = true;
            continue;
        }
        let mut utf8 = [0; 4];
        let symbol = terminal_symbol(cell, &mut utf8);
        let has_escape = symbol.contains('\x1b');
        escaped |= has_escape;
        out.write_all(symbol.as_bytes())?;
        // Keep ordinary CJK runs together. Reanchor on returning to
        // narrow text, after emoji and graphics, and after forced widths.
        after_wide = width == 2;
        next = match width {
            1 if (!cfg!(windows) || symbol.chars().nth(1).is_none())
                && !has_escape
                && crate::render::buffer::glyph_width(symbol) == 1 =>
            {
                Some((x.saturating_add(1), y))
            }
            _ => None,
        };
    }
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
