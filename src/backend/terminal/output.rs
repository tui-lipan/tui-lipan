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

// A true-color gradient can change both channels for every cell. Emit the same
// bytes as SetColors in a single write without running each number through fmt.
#[cfg(not(windows))]
fn append_rgb(dst: &mut [u8], rgb: [u8; 3]) -> usize {
    let mut len = 0;
    for value in rgb {
        dst[len] = b';';
        len += 1;
        if value >= 100 {
            dst[len] = b'0' + value / 100;
            len += 1;
        }
        if value >= 10 {
            dst[len] = b'0' + value / 10 % 10;
            len += 1;
        }
        dst[len] = b'0' + value % 10;
        len += 1;
    }
    len
}

fn set_colors(out: &mut impl Write, fg: Color, bg: Color) -> io::Result<()> {
    #[cfg(not(windows))]
    if let Color::Rgb(r, g, b) = fg
        && matches!(bg, Color::Rgb(..) | Color::Reset)
        && !crossterm::style::Colored::ansi_color_disabled_memoized()
    {
        let mut bytes = *b"\x1b[38;2;255;255;255;48;2;255;255;255m";
        let mut len = b"\x1b[38;2".len();
        len += append_rgb(&mut bytes[len..], [r, g, b]);
        if let Color::Rgb(r, g, b) = bg {
            bytes[len..len + 5].copy_from_slice(b";48;2");
            len += 5;
            len += append_rgb(&mut bytes[len..], [r, g, b]);
            bytes[len] = b'm';
            len += 1;
        } else {
            bytes[len..len + 4].copy_from_slice(b";49m");
            len += 4;
        }
        return out.write_all(&bytes[..len]);
    }
    queue!(out, SetColors(Colors::new(ink(fg), ink(bg))))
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
            set_colors(out, pair.0, pair.1)?;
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
