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

fn ink(color: Color) -> Ink {
    match color {
        Color::Reset => Ink::Reset,
        Color::Black => Ink::Black,
        Color::Red => Ink::DarkRed,
        Color::Green => Ink::DarkGreen,
        Color::Yellow => Ink::DarkYellow,
        Color::Blue => Ink::DarkBlue,
        Color::Magenta => Ink::DarkMagenta,
        Color::Cyan => Ink::DarkCyan,
        Color::Gray => Ink::Grey,
        Color::DarkGray => Ink::DarkGrey,
        Color::LightRed => Ink::Red,
        Color::LightGreen => Ink::Green,
        Color::LightYellow => Ink::Yellow,
        Color::LightBlue => Ink::Blue,
        Color::LightMagenta => Ink::Magenta,
        Color::LightCyan => Ink::Cyan,
        Color::White => Ink::White,
        Color::Indexed(index) => Ink::AnsiValue(index),
        Color::Rgb(r, g, b) => Ink::Rgb { r, g, b },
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
    for &(flag, on, _) in ATTRIBUTES {
        if added.contains(flag) {
            queue!(out, SetAttribute(on))?;
        }
    }
    Ok(())
}

pub(crate) fn draw_cells<'a>(
    out: &mut impl Write,
    cells: impl Iterator<Item = (u16, u16, &'a Cell)>,
    default_background: Option<Color>,
) -> io::Result<()> {
    let mut next = None;
    let mut modifiers = Modifier::empty();
    let mut colors = (Color::Reset, Color::Reset);
    let mut underline = Color::Reset;
    for (x, y, cell) in cells {
        if next != Some((x, y)) {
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
            queue!(out, SetColors(Colors::new(ink(pair.0), ink(pair.1))))?;
            colors = pair;
        }
        if cell.terminal_underline_color() != underline {
            underline = cell.terminal_underline_color();
            queue!(out, SetUnderlineColor(ink(underline)))?;
        }
        let bytes = cell.symbol().as_bytes();
        out.write_all(bytes)?;
        // Explicitly position the next cell after a wide cluster or a
        // graphics payload. The host can advance by a different width.
        next = (cell.width() == 1 && (bytes.len() == 1 || !bytes.contains(&0x1b)))
            .then_some((x.saturating_add(1), y));
    }
    reset_style(out)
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
