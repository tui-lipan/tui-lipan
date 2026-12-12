//! Encode changed cells as runs of text with cursor and SGR transitions.

use std::io::{self, Write};

use crossterm::cursor::MoveTo;
use crossterm::queue;
use crossterm::style::{
    Attribute, Color as Ink, Colors, ContentStyle, SetAttribute, SetBackgroundColor, SetColors,
    SetForegroundColor, SetUnderlineColor,
};

use crate::render::buffer::Cell;
use crate::render::style::{Color, Modifier};
#[cfg(not(windows))]
use crate::style::ansi::append_rgb;

fn ink(color: Color) -> Ink {
    // Keep named colors distinct from indexed colors for the Windows console.
    const NAMED: [Ink; 16] = [
        Ink::Black,
        Ink::DarkRed,
        Ink::DarkGreen,
        Ink::DarkYellow,
        Ink::DarkBlue,
        Ink::DarkMagenta,
        Ink::DarkCyan,
        Ink::Grey,
        Ink::DarkGrey,
        Ink::Red,
        Ink::Green,
        Ink::Yellow,
        Ink::Blue,
        Ink::Magenta,
        Ink::Cyan,
        Ink::White,
    ];
    match color {
        Color::Indexed(index) => Ink::AnsiValue(index),
        Color::Rgb(r, g, b) => Ink::Rgb { r, g, b },
        _ => crate::style::Color::from(color)
            .ansi_slot()
            .map_or(Ink::Reset, |slot| NAMED[slot]),
    }
}

const ATTRIBUTES: &[(Modifier, Attribute, Attribute)] = &[
    (Modifier::BOLD, Attribute::Bold, Attribute::NormalIntensity),
    (Modifier::DIM, Attribute::Dim, Attribute::NormalIntensity),
    (Modifier::ITALIC, Attribute::Italic, Attribute::NoItalic),
    (
        Modifier::UNDERLINED,
        Attribute::Underlined,
        Attribute::NoUnderline,
    ),
    (
        Modifier::SLOW_BLINK,
        Attribute::SlowBlink,
        Attribute::NoBlink,
    ),
    (
        Modifier::RAPID_BLINK,
        Attribute::RapidBlink,
        Attribute::NoBlink,
    ),
    (Modifier::REVERSED, Attribute::Reverse, Attribute::NoReverse),
    (Modifier::HIDDEN, Attribute::Hidden, Attribute::NoHidden),
    (
        Modifier::CROSSED_OUT,
        Attribute::CrossedOut,
        Attribute::NotCrossedOut,
    ),
];

fn set_modifiers(out: &mut impl Write, old: Modifier, new: Modifier) -> io::Result<()> {
    let removed = old - new;
    let mut added = new - old;
    // SGR 22 cancels both bold and dim. Restore whichever still applies.
    // SGR 25 likewise cancels both blinking speeds.
    let mut cleared = Modifier::empty();
    for &(flag, _, off) in ATTRIBUTES {
        if removed.contains(flag) && !cleared.contains(flag) {
            queue!(out, SetAttribute(off))?;
            let group = match off {
                Attribute::NormalIntensity => Modifier::BOLD | Modifier::DIM,
                Attribute::NoBlink => Modifier::SLOW_BLINK | Modifier::RAPID_BLINK,
                _ => flag,
            };
            cleared |= group;
            added |= new & group;
        }
    }
    #[cfg(not(windows))]
    for sequence in crate::style::ansi::modifier_sequences(added) {
        out.write_all(sequence.as_bytes())?;
    }
    #[cfg(windows)]
    for &(flag, on, _) in ATTRIBUTES {
        if added.contains(flag) {
            queue!(out, SetAttribute(on))?;
        }
    }
    Ok(())
}

// Keep the formatter outside the per-cell loop for plain runs.
#[inline(never)]
fn set_colors(out: &mut impl Write, old: (Color, Color), new: (Color, Color)) -> io::Result<()> {
    let fg = (old.0 != new.0).then_some(new.0);
    let bg = (old.1 != new.1).then_some(new.1);
    #[cfg(not(windows))]
    if !crossterm::style::Colored::ansi_color_disabled_memoized() {
        let mut bytes = *b"\x1b[38;2;255;255;255;48;2;255;255;255m";
        let mut len = b"\x1b[38;2".len();
        let rgb = match (fg, bg) {
            (Some(Color::Rgb(r, g, b)), None) => Some([r, g, b]),
            (None, Some(Color::Rgb(r, g, b))) => {
                bytes[2] = b'4';
                Some([r, g, b])
            }
            (Some(Color::Rgb(r, g, b)), Some(Color::Rgb(br, bg, bb))) => {
                len += append_rgb(&mut bytes[len..], [r, g, b]);
                bytes[len..len + 5].copy_from_slice(b";48;2");
                len += 5;
                Some([br, bg, bb])
            }
            (Some(Color::Rgb(r, g, b)), Some(Color::Reset)) => {
                len += append_rgb(&mut bytes[len..], [r, g, b]);
                bytes[len..len + 4].copy_from_slice(b";49m");
                return out.write_all(&bytes[..len + 4]);
            }
            _ => None,
        };
        if let Some(rgb) = rgb {
            len += append_rgb(&mut bytes[len..], rgb);
            bytes[len] = b'm';
            return out.write_all(&bytes[..=len]);
        }
    }
    queue!(
        out,
        SetColors(Colors {
            foreground: fg.map(ink),
            background: bg.map(ink)
        })
    )
}

/// ConPTY can count a combining mark as a second column and wrap the rest
/// of the frame early. Prefer a single equivalent scalar on the wire only.
#[inline]
pub(crate) fn terminal_symbol<'a>(cell: &'a Cell, _utf8: &'a mut [u8; 4]) -> &'a str {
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
            queue!(out, MoveTo(x, y))?;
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
            queue!(out, SetUnderlineColor(ink(underline)))?;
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
        reset_style(out)?;
    }
    Ok(())
}

pub(crate) fn exit_style(cell: &Cell) -> ContentStyle {
    let mut style = ContentStyle {
        foreground_color: Some(ink(cell.fg)),
        background_color: Some(ink(cell.bg)),
        underline_color: Some(ink(cell.terminal_underline_color())),
        ..ContentStyle::default()
    };
    for &(flag, on, _) in ATTRIBUTES {
        if cell.modifier.contains(flag) {
            style.attributes.set(on);
        }
    }
    style
}

pub(crate) fn reset_style(writer: &mut impl Write) -> io::Result<()> {
    queue!(
        writer,
        SetForegroundColor(Ink::Reset),
        SetBackgroundColor(Ink::Reset),
        SetUnderlineColor(Ink::Reset),
        SetAttribute(Attribute::Reset),
    )
}
